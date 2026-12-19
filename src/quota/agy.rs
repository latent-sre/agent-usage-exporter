//! Antigravity CLI status line buckets. The same quota may cover many models.
use super::{Balance, Reading, status};
use crate::{Result, provider::Agent};
use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[derive(Deserialize)]
struct Status {
    quota: Option<Buckets>,
}

// Never persist a provider-supplied key or turn it into a metric label.
#[derive(Deserialize)]
struct Buckets {
    #[serde(rename = "gemini-5h")]
    gemini_five: Option<Window>,
    #[serde(rename = "gemini-weekly")]
    gemini_week: Option<Window>,
    #[serde(rename = "3p-5h")]
    third_five: Option<Window>,
    #[serde(rename = "3p-weekly")]
    third_week: Option<Window>,
}

#[derive(Deserialize)]
pub struct Window {
    remaining_fraction: Option<f64>,
    remaining_amount: Option<f64>,
    reset_time: Option<String>,
    reset_in_seconds: Option<u64>,
    disabled: Option<bool>,
}

pub(super) const SLOTS: [(&str, &str, u64); 4] = [
    ("gemini-5h", "five_hour", 18000),
    ("gemini-weekly", "weekly", 604_800),
    ("3p-5h", "five_hour", 18000),
    ("3p-weekly", "weekly", 604_800),
];

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    slots: [Option<Saved>; 4],
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
struct Saved {
    observed_ns: i64,
    balance: Balance,
    reset: Option<u64>,
}

impl Window {
    fn normalize(self, observed_ns: i64, old: Option<Saved>) -> Result<Saved> {
        let now = u64::try_from(observed_ns)? / 1_000_000_000;
        let balance = match (
            self.disabled,
            self.remaining_fraction,
            self.remaining_amount,
        ) {
            (Some(true), _, _) => Balance::Disabled,
            (_, Some(n), None) => Balance::Ratio(n),
            (_, None, Some(n)) => Balance::Amount(n),
            (_, None, None) => Balance::Unknown,
            _ => return Err("ambiguous quota".into()),
        };
        let reset = if balance.value().is_none() {
            None
        } else if let Some(stamp) = self.reset_time {
            Some(u64::try_from(
                OffsetDateTime::parse(&stamp, &Rfc3339)?.unix_timestamp(),
            )?)
        } else if let Some(seconds) = self.reset_in_seconds {
            // A repaint may repeat a cached countdown. It must never extend a
            // known deadline or renew freshness without a changed balance.
            // Zero explicitly ends the window, even if the first estimate
            // was later. Repeated zeroes keep the original expiry.
            if let Some(previous) = old.filter(|s| {
                s.balance == balance && s.reset.is_some_and(|t| seconds != 0 || t <= now)
            }) {
                return Ok(previous);
            }
            Some(now.checked_add(seconds).ok_or("invalid reset")?)
        } else {
            // A reported balance with neither reset field uses TTL alone.
            None
        };
        let saved = Saved {
            observed_ns,
            balance,
            reset,
        };
        Ok(old
            .filter(|s| s.balance == balance && s.reset == reset)
            .unwrap_or(saved))
    }
}

impl status::Snapshot for Snapshot {
    const NAME: &'static str = "agy-quota.json";
    const AGENT: Agent = Agent::Agy;
    type Input = [Option<Window>; 4];

    fn parse(data: &[u8]) -> Result<Option<Self::Input>> {
        let Some(q) = serde_json::from_slice::<Status>(data)?.quota else {
            return Ok(None);
        };
        let windows = [q.gemini_five, q.gemini_week, q.third_five, q.third_week];
        Ok(windows.iter().any(Option::is_some).then_some(windows))
    }
    fn merge(&mut self, input: Self::Input, observed_ns: i64) -> Result<status::Merge> {
        let mut changed = false;
        for (slot, window) in self.slots.iter_mut().zip(input) {
            if let Some(w) = window {
                let next = w.normalize(observed_ns, *slot)?;
                changed |= *slot != Some(next);
                *slot = Some(next);
            }
        }
        Ok(status::Merge {
            changed,
            partial: false,
        })
    }
    fn readings(&self) -> Result<Vec<Reading>> {
        let mut readings = Vec::new();
        for ((bucket, window, duration), slot) in SLOTS.into_iter().zip(self.slots) {
            let Some(s) = slot else { continue };
            let observed = OffsetDateTime::from_unix_timestamp_nanos(s.observed_ns.into())?;
            let seconds = u64::try_from(observed.unix_timestamp())?;
            let valid = match s.balance {
                Balance::Ratio(n) => (0.0..=1.0).contains(&n),
                Balance::Amount(n) => (0.0..=9_007_199_254_740_991.0).contains(&n),
                Balance::Unknown | Balance::Disabled => s.reset.is_none(),
            };
            if !valid
                || observed > OffsetDateTime::now_utc()
                // A status line can still include a just-ended window.
                // Reading::fresh suppresses it independently of its peers.
                || s.reset.is_some_and(|t| t > seconds + duration + 60)
            {
                return Err("invalid quota".into());
            }
            readings.push(Reading {
                agent: Self::AGENT,
                bucket,
                window,
                duration: Some(duration),
                observed,
                reset: s.reset,
                balance: s.balance,
            });
        }
        if readings.is_empty() {
            return Err("missing window".into());
        }
        Ok(readings)
    }
}
