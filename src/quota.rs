//! Opt-in local quota snapshots. Windows are identified by provider slot and
//! pool, never inferred from their duration or from a session's creator ID.
pub mod agy;
pub mod claude;
pub mod opencode;
pub mod status;

pub mod forecast;
use crate::{now, provider::Agent};
use opentelemetry::{KeyValue, metrics::Meter};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

const CODEX_WINDOWS: [(u32, &str); 4] = [
    (60, "hourly"),
    (300, "five_hour"),
    (1440, "daily"),
    (10080, "weekly"),
];
const CODEX_BUCKETS: [&str; 2] = ["primary", "secondary"];
const SPARK_BUCKETS: [&str; 2] = ["spark_primary", "spark_secondary"];

#[derive(Deserialize)]
struct CodexLimit {
    used_percent: f64,
    window_minutes: u32,
    resets_at: u64,
}
#[derive(Deserialize)]
struct Limits {
    limit_id: Option<String>,
    primary: Option<CodexLimit>,
    secondary: Option<CodexLimit>,
}
#[derive(Deserialize)]
struct Envelope {
    timestamp: Option<String>,
    payload: Payload,
}
#[derive(Deserialize)]
struct Payload {
    rate_limits: Limits,
}

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
enum Balance {
    Ratio(f64),
    Amount(f64),
    Disabled,
    Unknown,
}

impl Balance {
    fn value(self) -> Option<f64> {
        match self {
            Self::Ratio(n) | Self::Amount(n) => Some(n),
            Self::Disabled | Self::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Reading {
    agent: Agent,
    bucket: &'static str,
    window: &'static str,
    observed: OffsetDateTime,
    duration: Option<u64>,
    reset: Option<u64>,
    balance: Balance,
}

impl Reading {
    // The reset is an estimate, not a sequence number. A newer observation
    // can move it earlier. Conflicting values at one timestamp stay invalid.
    fn compare(self, old: &Self, ignore_older: bool) -> Update {
        if self == *old || ignore_older && self.observed < old.observed {
            Update::Ignored
        } else if self.observed <= old.observed {
            Update::Rejected
        } else {
            Update::Accepted
        }
    }

    fn observed_seconds(&self) -> Option<u64> {
        u64::try_from(self.observed.unix_timestamp()).ok()
    }

    fn fresh(&self, age: u64) -> bool {
        let time = now();
        self.reset.is_none_or(|reset| time < reset)
            && self
                .observed_seconds()
                .is_some_and(|at| time.saturating_sub(at) < age)
    }
    fn labels(&self) -> [KeyValue; 4] {
        [
            KeyValue::new("agent", self.agent.name()),
            KeyValue::new("scope", "local"),
            KeyValue::new("bucket", self.bucket),
            KeyValue::new("window", self.window),
        ]
    }
}

pub fn decode(row: &[u8]) -> Result<Vec<Reading>, &'static str> {
    let event: Envelope = serde_json::from_slice(row).map_err(|_| "schema")?;
    let limits = event.payload.rate_limits;
    let buckets = match limits.limit_id.as_deref() {
        Some("codex") => CODEX_BUCKETS,
        Some("codex_spark" | "codex-spark") => SPARK_BUCKETS,
        _ => return Err("unknown_bucket"),
    };
    let timestamp = event.timestamp.ok_or("timestamp")?;
    // Keep the provider's precision for ordering. TTL, reset and exported
    // timestamps use whole seconds.
    let observed = OffsetDateTime::parse(&timestamp, &Rfc3339).map_err(|_| "timestamp")?;
    let seconds = u64::try_from(observed.unix_timestamp()).map_err(|_| "timestamp")?;
    if seconds > now() + 60 {
        return Err("timestamp");
    }
    let mut result = Vec::new();
    for (slot, window) in buckets.into_iter().zip([limits.primary, limits.secondary]) {
        let Some(w) = window else { continue };
        let (_, name) = CODEX_WINDOWS
            .into_iter()
            .find(|(minutes, _)| *minutes == w.window_minutes)
            .ok_or("unsupported_window")?;
        if !w.used_percent.is_finite()
            || w.used_percent < 0.0
            || w.resets_at <= seconds
            || w.resets_at - seconds > u64::from(w.window_minutes) * 60 + 60
        {
            return Err("invalid_value");
        }
        result.push(Reading {
            agent: Agent::Codex,
            bucket: slot,
            window: name,
            observed,
            duration: Some(u64::from(w.window_minutes) * 60),
            reset: Some(w.resets_at),
            balance: Balance::Ratio((100.0 - w.used_percent).max(0.0) / 100.0),
        });
    }
    (!result.is_empty())
        .then_some(result)
        .ok_or("missing_window")
}

// A watched file has its own append order. Keep only the newest observation
// per decoded Codex slot (at most four), even if another file is ahead.
#[derive(Default)]
pub struct FileOrder(Vec<Reading>);

impl FileOrder {
    pub fn update(&mut self, quota: &Quota, reading: Reading, historical: bool) -> Update {
        let previous = self.0.iter_mut().find(|r| r.bucket == reading.bucket);
        if let Some(old) = previous.as_deref() {
            match reading.compare(old, historical) {
                Update::Accepted => {}
                other => return other,
            }
        }
        // A valid advance here can be older than the account-wide value.
        // It cannot refresh that gauge or repair an earlier health failure.
        let result = quota.update(reading, true);
        if !matches!(result, Update::Rejected) {
            match previous {
                Some(old) => *old = reading,
                None => self.0.push(reading),
            }
        }
        result
    }
}

type Slot = (&'static str, &'static str);
pub struct Quota {
    values: Arc<Mutex<BTreeMap<Slot, Reading>>>,
    enabled: Vec<Agent>,
}

pub enum Update {
    Accepted,
    Ignored,
    Rejected,
}

impl Quota {
    pub fn enabled(&self, agent: Agent) -> bool {
        self.enabled.contains(&agent)
    }

    pub fn register(meter: &Meter, config: &crate::config::Serve) -> Option<Self> {
        let age = config.quota_ttl;
        let mut enabled: Vec<_> = status::sources(config).map(|source| source.agent).collect();
        if config.codex_quota {
            enabled.push(Agent::Codex);
        }
        if enabled.is_empty() {
            return None;
        }
        let store = Self {
            values: Arc::default(),
            enabled,
        };
        let agy = store.enabled(Agent::Agy);
        // Observable gauges let a stale value disappear on both SDK readers.
        let register = |name, unit, measure: fn(&Reading, bool) -> Option<u64>| {
            let state = store.values.clone();
            meter
                .u64_observable_gauge(name)
                .with_unit(unit)
                .with_callback(move |observer| {
                    if let Ok(values) = state.lock() {
                        for v in values.values() {
                            if let Some(value) = measure(v, v.fresh(age)) {
                                observer.observe(value, &v.labels());
                            }
                        }
                    }
                })
                .build();
        };
        register("ai_quota_available", "1", |r, fresh| {
            Some(u64::from(fresh && r.balance.value().is_some()))
        });
        register(
            "ai_quota_last_observation_timestamp_seconds",
            "s",
            |r, _| r.observed_seconds(),
        );
        register("ai_quota_reset_timestamp_seconds", "s", |r, f| {
            r.reset.filter(|_| f && r.balance.value().is_some())
        });
        register("ai_quota_window_duration_seconds", "s", |r, f| {
            r.duration.filter(|_| f && r.balance.value().is_some())
        });
        register("ai_quota_exhausted", "1", |r, f| {
            r.balance.value().filter(|_| f).map(|n| u64::from(n == 0.0))
        });
        if agy {
            // Last known applicability survives expiry so disabled pools do
            // not start firing stale quota alerts when the CLI goes idle.
            register("ai_quota_disabled", "1", |r, _| {
                (r.agent == Agent::Agy && r.balance != Balance::Unknown)
                    .then_some(u64::from(r.balance == Balance::Disabled))
            });
            let state = store.values.clone();
            meter
                .f64_observable_gauge("ai_quota_remaining_units")
                .with_unit("1")
                .with_callback(move |observer| {
                    if let Ok(values) = state.lock() {
                        for v in values.values().filter(|v| v.fresh(age)) {
                            if let Balance::Amount(n) = v.balance {
                                let [agent, scope, bucket, window] = v.labels();
                                observer.observe(
                                    n,
                                    &[
                                        agent,
                                        scope,
                                        bucket,
                                        window,
                                        KeyValue::new("unit", "unspecified"),
                                    ],
                                );
                            }
                        }
                    }
                })
                .build();
        }
        let state = store.values.clone();
        meter
            .f64_observable_gauge("ai_quota_remaining_ratio")
            .with_unit("1")
            .with_callback(move |observer| {
                if let Ok(values) = state.lock() {
                    for v in values.values().filter(|v| v.fresh(age)) {
                        if let Balance::Ratio(n) = v.balance {
                            observer.observe(n, &v.labels());
                        }
                    }
                }
            })
            .build();
        Some(store)
    }

    pub fn update(&self, reading: Reading, independent: bool) -> Update {
        let Ok(mut values) = self.values.lock() else {
            return Update::Rejected;
        };
        let key = (reading.agent.name(), reading.bucket);
        if let Some(previous) = values.get(&key) {
            match reading.compare(previous, independent) {
                Update::Accepted => {}
                other => return other,
            }
        }
        values.insert(key, reading);
        Update::Accepted
    }
}

// A malformed quota must not discard an otherwise valid token delta.
pub fn present(row: &[u8], context: &crate::provider::Context) -> bool {
    #[derive(Deserialize)]
    struct Entry {
        r#type: String,
        ordinal: Option<u64>,
        payload: Header,
    }
    #[derive(Deserialize)]
    struct Header {
        r#type: String,
        rate_limits: Option<serde::de::IgnoredAny>,
    }
    serde_json::from_slice::<Entry>(row).is_ok_and(|e| {
        e.r#type == "event_msg"
            && e.payload.r#type == "token_count"
            && e.payload.rate_limits.is_some()
            && context.owns_record(e.ordinal)
    })
}
