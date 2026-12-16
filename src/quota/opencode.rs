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
    rolling: Meter,
    weekly: Meter,
    monthly: Meter,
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
}

impl status::Snapshot for Snapshot {
    const AGENT: Agent = Agent::Opencode;
    const NAME: &'static str = "opencode-quota.json";
    type Input = Meters;

    fn parse(data: &[u8]) -> Result<Option<Meters>> {
        Ok(Some(serde_json::from_slice::<Response>(data)?.usage))
    }

    fn merge(&mut self, input: Meters, observed_ns: i64) -> Result<bool> {
        let mut changed = false;
        for (slot, meter) in self
            .slots
            .iter_mut()
            .zip([input.rolling, input.weekly, input.monthly])
        {
            if !matches!(
                (meter.status.as_str(), meter.percent),
                ("ok", 0..=99) | ("rate-limited", 100)
            ) {
                return Err("inconsistent Go meter".into());
            }
            let reset =
                u64::try_from(OffsetDateTime::parse(&meter.reset, &Rfc3339)?.unix_timestamp())?;
            if slot.is_some_and(|s| s.used == meter.percent && s.reset == reset) {
                continue;
            }
            *slot = Some(Saved {
                used: meter.percent,
                reset,
                observed_ns,
            });
            changed = true;
        }
        Ok(changed)
    }

    fn readings(&self) -> Result<Vec<Reading>> {
        // Monthly follows the billing cycle. A reset alone cannot give the duration.
        let windows = [
            ("go_rolling", "five_hour", Some(18_000)),
            ("go_weekly", "weekly", Some(604_800)),
            ("go_monthly", "monthly", None),
        ];
        let mut result = Vec::new();
        for ((bucket, window, duration), slot) in windows.into_iter().zip(self.slots) {
            let s = slot.ok_or("missing Go meter")?;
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
        Ok(result)
    }
}
