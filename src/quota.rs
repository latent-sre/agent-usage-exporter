//! Opt-in Codex quota snapshots. Windows are identified by provider slot and
//! pool, never inferred from their duration or from a session's creator ID.
use crate::now;
use opentelemetry::{KeyValue, metrics::Meter};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Deserialize)]
struct Window {
    used_percent: f64,
    window_minutes: u32,
    resets_at: u64,
}
#[derive(Deserialize)]
struct Limits {
    limit_id: Option<String>,
    primary: Option<Window>,
    secondary: Option<Window>,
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

#[derive(Clone, Copy, PartialEq)]
pub struct Reading {
    bucket: &'static str,
    window: &'static str,
    observed: OffsetDateTime,
    duration: u64,
    reset: u64,
    remaining: f64,
}

impl Reading {
    fn fresh(&self, age: u64) -> bool {
        let time = now();
        time < self.reset && time.saturating_sub(self.observed.unix_timestamp() as u64) < age
    }
    fn labels(&self) -> [KeyValue; 4] {
        [
            KeyValue::new("agent", "codex"),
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
        Some("codex") => ["primary", "secondary"],
        Some("codex_spark" | "codex-spark") => ["spark_primary", "spark_secondary"],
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
        let name = match w.window_minutes {
            60 => "hourly",
            300 => "five_hour",
            1440 => "daily",
            10080 => "weekly",
            _ => return Err("unsupported_window"),
        };
        if !w.used_percent.is_finite()
            || w.used_percent < 0.0
            || w.resets_at <= seconds
            || w.resets_at - seconds > u64::from(w.window_minutes) * 60 + 60
        {
            return Err("invalid_value");
        }
        result.push(Reading {
            bucket: slot,
            window: name,
            observed,
            duration: u64::from(w.window_minutes) * 60,
            reset: w.resets_at,
            remaining: (100.0 - w.used_percent).max(0.0) / 100.0,
        });
    }
    (!result.is_empty())
        .then_some(result)
        .ok_or("missing_window")
}

type Readings = Arc<Mutex<BTreeMap<&'static str, Reading>>>;
#[derive(Default)]
pub struct Quota(Readings);

pub enum Update {
    Accepted,
    Ignored,
    Rejected,
}

impl Quota {
    pub fn register(meter: &Meter, age: u64) -> Self {
        let store = Self::default();
        // Observable gauges let a stale value disappear on both SDK readers.
        let register = |name, unit, measure: fn(&Reading, bool) -> Option<u64>| {
            let state = store.0.clone();
            meter
                .u64_observable_gauge(name)
                .with_unit(unit)
                .with_callback(move |observer| {
                    if let Ok(values) = state.lock() {
                        for v in values.values() {
                            if let Some(value) = measure(v, v.fresh(age)) {
                                observer.observe(value, &v.labels())
                            }
                        }
                    }
                })
                .build();
        };
        register("ai_quota_available", "1", |_, fresh| Some(u64::from(fresh)));
        register(
            "ai_quota_last_observation_timestamp_seconds",
            "s",
            |r, _| Some(r.observed.unix_timestamp() as u64),
        );
        register("ai_quota_reset_timestamp_seconds", "s", |r, f| {
            f.then_some(r.reset)
        });
        register("ai_quota_window_duration_seconds", "s", |r, f| {
            f.then_some(r.duration)
        });
        register("ai_quota_exhausted", "1", |r, f| {
            f.then_some(u64::from(r.remaining == 0.0))
        });
        let state = store.0.clone();
        meter
            .f64_observable_gauge("ai_quota_remaining_ratio")
            .with_unit("1")
            .with_callback(move |observer| {
                if let Ok(values) = state.lock() {
                    for v in values.values().filter(|v| v.fresh(age)) {
                        observer.observe(v.remaining, &v.labels());
                    }
                }
            })
            .build();
        store
    }

    pub fn update(&self, reading: Reading, historical: bool) -> Update {
        let Ok(mut values) = self.0.lock() else {
            return Update::Rejected;
        };
        if let Some(previous) = values.get(reading.bucket) {
            // The reset is an estimate, not a sequence number. A newer
            // observation can legitimately move it earlier. History across
            // files has no chronological ordering and cannot heal a failure.
            if *previous == reading || historical && reading.observed < previous.observed {
                return Update::Ignored;
            }
            if reading.observed <= previous.observed {
                return Update::Rejected;
            }
        }
        values.insert(reading.bucket, reading);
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
            && context.allows_quota(e.ordinal)
    })
}
