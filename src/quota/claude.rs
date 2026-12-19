//! Claude Code subscription windows. Keep the original on-disk schema.
use super::{Balance, Reading, status};
use crate::{Result, provider::Agent};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

pub(super) const SLOTS: [(&str, &str, u64); 2] = [
    ("five_hour", "five_hour", 5 * 3600),
    ("seven_day", "weekly", 7 * 86400),
];

#[derive(Deserialize)]
struct Status {
    rate_limits: Option<Limits>,
}
#[derive(Deserialize)]
pub struct Limits {
    five_hour: Option<Window>,
    seven_day: Option<Window>,
}
#[derive(Deserialize)]
struct Window {
    used_percentage: f64,
    resets_at: u64,
}

// Incoming status line fields cannot supply the observation time, the
// window duration, account labels or any serialized strings.
#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Saved {
    observed_ns: i64,
    used_percentage: f64,
    resets_at: u64,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    five_hour: Option<Saved>,
    seven_day: Option<Saved>,
}

impl Saved {
    fn reading(
        self,
        (bucket, window, duration): (&'static str, &'static str, u64),
    ) -> Result<Reading> {
        let observed = OffsetDateTime::from_unix_timestamp_nanos(self.observed_ns.into())?;
        let seconds = u64::try_from(observed.unix_timestamp())?;
        if observed > OffsetDateTime::now_utc()
            || !(0.0..=100.0).contains(&self.used_percentage)
            || self.resets_at <= seconds
            || self.resets_at - seconds > duration + 60
        {
            return Err("invalid quota".into());
        }
        Ok(Reading {
            agent: Agent::Claude,
            bucket,
            window,
            duration: Some(duration),
            observed,
            reset: Some(self.resets_at),
            balance: Balance::Ratio((100.0 - self.used_percentage) / 100.0),
        })
    }
}

impl status::Snapshot for Snapshot {
    const AGENT: Agent = Agent::Claude;
    const NAME: &'static str = "claude-quota.json";
    type Input = Limits;

    fn parse(data: &[u8]) -> Result<Option<Limits>> {
        Ok(serde_json::from_slice::<Status>(data)?
            .rate_limits
            .filter(|limits| limits.five_hour.is_some() || limits.seven_day.is_some()))
    }

    #[expect(
        clippy::float_cmp,
        reason = "Only an identical provider percentage and reset preserve the original observation time"
    )]
    fn merge(&mut self, limits: Limits, observed_ns: i64) -> Result<status::Merge> {
        let mut changed = false;
        for (slot, value) in [
            (&mut self.five_hour, limits.five_hour),
            (&mut self.seven_day, limits.seven_day),
        ] {
            if let Some(w) = value
                && !slot.is_some_and(|old| {
                    old.used_percentage == w.used_percentage && old.resets_at == w.resets_at
                })
            {
                *slot = Some(Saved {
                    observed_ns,
                    used_percentage: w.used_percentage,
                    resets_at: w.resets_at,
                });
                changed = true;
            }
        }
        Ok(status::Merge {
            changed,
            partial: false,
        })
    }

    fn readings(&self) -> Result<Vec<Reading>> {
        if self.five_hour.is_none() && self.seven_day.is_none() {
            return Err("missing window".into());
        }
        Ok([
            self.five_hour.map(|s| s.reading(SLOTS[0])).transpose()?,
            self.seven_day.map(|s| s.reading(SLOTS[1])).transpose()?,
        ]
        .into_iter()
        .flatten()
        .collect())
    }
}
