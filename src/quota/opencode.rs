//! `OpenCode` Go usage response supplied on stdin. No API key or provider call.
use super::{Balance, Reading, status};
use crate::{Result, provider::Agent};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Deserialize)]
struct Response {
    usage: Meters,
}
type Meters = serde_json::Map<String, serde_json::Value>;
#[derive(Deserialize)]
struct Meter {
    percent: u8,
    status: Status,
    #[serde(rename = "resetsAt")]
    reset: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Status {
    Ok,
    RateLimited,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    used: u8,
    reset: u64,
    observed_ns: i64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    slots: [Option<Saved>; 3],
}

// Monthly follows the billing cycle. A reset alone cannot give the duration.
#[derive(Clone, Copy)]
struct Window {
    bucket: &'static str,
    name: &'static str,
    duration: Option<u64>,
}
const WINDOWS: [Window; 3] = [
    Window {
        bucket: "go_rolling",
        name: "five_hour",
        duration: Some(18000),
    },
    Window {
        bucket: "go_weekly",
        name: "weekly",
        duration: Some(604_800),
    },
    Window {
        bucket: "go_monthly",
        name: "monthly",
        duration: None,
    },
];
impl Window {
    fn validate(self, s: Saved) -> Result<OffsetDateTime> {
        let observed = OffsetDateTime::from_unix_timestamp_nanos(s.observed_ns.into())?;
        let at = u64::try_from(observed.unix_timestamp())?;
        if observed > OffsetDateTime::now_utc()
            || s.used > 100
            || s.reset <= at
            || s.reset - at > self.duration.unwrap_or(31 * 86400) + 60
        {
            return Err("invalid Go meter".into());
        }
        Ok(observed)
    }
    fn parse(self, raw: serde_json::Value, observed_ns: i64) -> Result<Saved> {
        let meter: Meter = serde_json::from_value(raw)?;
        if !matches!(
            (meter.status, meter.percent),
            (Status::Ok, 0..=99) | (Status::RateLimited, 100)
        ) {
            return Err("inconsistent status".into());
        }
        let next = Saved {
            used: meter.percent,
            reset: OffsetDateTime::parse(&meter.reset, &Rfc3339)?
                .unix_timestamp()
                .try_into()?,
            observed_ns,
        };
        self.validate(next)?;
        Ok(next)
    }
}

impl status::Snapshot for Snapshot {
    const AGENT: Agent = Agent::Opencode;
    const NAME: &'static str = "opencode-quota.json";
    type Input = Meters;

    fn parse(data: &[u8]) -> Result<Option<Meters>> {
        Ok(Some(serde_json::from_slice::<Response>(data)?.usage))
    }

    fn merge(&mut self, mut input: Meters, observed_ns: i64) -> Result<status::Merge> {
        let mut result = status::Merge::default();
        for (window, slot) in WINDOWS.into_iter().zip(&mut self.slots) {
            let raw = input
                .remove(window.bucket.trim_start_matches("go_"))
                .unwrap_or_default();
            let Ok(next) = window.parse(raw, observed_ns) else {
                result.partial = true;
                continue;
            };
            if let Some(old) = slot
                && old.observed_ns >= observed_ns
            {
                result.partial |= old.observed_ns > observed_ns
                    || old.used != next.used
                    || old.reset != next.reset;
                continue;
            }
            *slot = Some(next);
            result.changed = true;
        }
        Ok(result)
    }
    fn readings(&self) -> Result<Vec<Reading>> {
        let mut result = Vec::new();
        for (spec, slot) in WINDOWS.into_iter().zip(self.slots) {
            let Some(s) = slot else { continue };
            let observed = spec.validate(s)?;
            result.push(Reading {
                agent: Self::AGENT,
                bucket: spec.bucket,
                window: spec.name,
                duration: spec.duration,
                observed,
                reset: Some(s.reset),
                balance: Balance::Ratio(f64::from(100 - s.used) / 100.0),
            });
        }
        if result.is_empty() {
            return Err("missing Go meters".into());
        }
        Ok(result)
    }
}
