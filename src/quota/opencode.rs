//! OpenCode Go usage response supplied on stdin. No API key or provider call.
use super::{Balance, Reading, status};
use crate::{Result, provider::Agent};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Deserialize)]
struct Response {
    usage: Meters,
}
#[derive(Deserialize)]
pub struct Meters {
    #[serde(default)]
    rolling: serde_json::Value,
    #[serde(default)]
    weekly: serde_json::Value,
    #[serde(default)]
    monthly: serde_json::Value,
}
#[derive(Deserialize)]
struct Meter {
    percent: u8,
    status: String,
    #[serde(rename = "resetsAt")]
    reset: String,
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
    #[serde(skip)]
    partial: bool,
}

// Monthly follows the billing cycle. A reset alone cannot give the duration.
const WINDOWS: [(&str, &str, Option<u64>); 3] = [
    ("go_rolling", "five_hour", Some(18_000)),
    ("go_weekly", "weekly", Some(604_800)),
    ("go_monthly", "monthly", None),
];

impl status::Snapshot for Snapshot {
    const AGENT: Agent = Agent::Opencode;
    const NAME: &'static str = "opencode-quota.json";
    type Input = Meters;

    fn parse(data: &[u8]) -> Result<Option<Meters>> {
        Ok(Some(serde_json::from_slice::<Response>(data)?.usage))
    }

    fn merge(&mut self, input: Meters, observed_ns: i64, confirmed: bool) -> Result<bool> {
        let mut changed = false;
        let at = u64::try_from(observed_ns / 1_000_000_000)?;
        for ((slot, raw), (_, _, duration)) in self
            .slots
            .iter_mut()
            .zip([input.rolling, input.weekly, input.monthly])
            .zip(WINDOWS)
        {
            let parse = || -> Result<Saved> {
                let meter: Meter = serde_json::from_value(raw)?;
                let reset =
                    u64::try_from(OffsetDateTime::parse(&meter.reset, &Rfc3339)?.unix_timestamp())?;
                if !matches!(
                    (meter.status.as_str(), meter.percent),
                    ("ok", 0..=99) | ("rate-limited", 100)
                ) || reset <= at
                    || reset - at > duration.unwrap_or(31 * 86400) + 60
                {
                    return Err("invalid meter".into());
                }
                Ok(Saved {
                    used: meter.percent,
                    reset,
                    observed_ns,
                })
            };
            let Ok(next) = parse() else {
                self.partial = true;
                continue;
            };
            if let Some(old) = slot {
                let same = old.used == next.used && old.reset == next.reset;
                if old.observed_ns > observed_ns || old.observed_ns == observed_ns && !same {
                    self.partial = true;
                    continue;
                }
                if same && (!confirmed || old.observed_ns == observed_ns) {
                    continue;
                }
            }
            *slot = Some(next);
            changed = true;
        }
        Ok(changed)
    }
    fn partial(&self) -> bool {
        self.partial
    }
    fn readings(&self) -> Result<Vec<Reading>> {
        let mut result = Vec::new();
        for ((bucket, window, duration), slot) in WINDOWS.into_iter().zip(self.slots) {
            let Some(s) = slot else { continue };
            let observed = OffsetDateTime::from_unix_timestamp_nanos(s.observed_ns.into())?;
            let at = u64::try_from(observed.unix_timestamp())?;
            if observed > OffsetDateTime::now_utc()
                || s.used > 100
                || s.reset <= at
                || s.reset - at > duration.unwrap_or(31 * 86400) + 60
            {
                return Err("invalid Go meter".into());
            }
            result.push(Reading {
                agent: Self::AGENT,
                bucket,
                window,
                duration,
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
