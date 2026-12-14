//! Claude Code invokes status lines repeatedly, including on cached data.
//! Retain only the last change per window in a private, atomic snapshot.
use super::{Reading, Update};
use crate::{Result, access, metrics::Metrics, provider::Agent, reader, state};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;

const NAME: &str = "claude-quota.json";
const FIVE_HOURS: u64 = 5 * 3600;
const WEEK: u64 = 7 * 86400;

#[derive(Deserialize)]
struct Status {
    rate_limits: Option<Limits>,
}
#[derive(Deserialize)]
struct Limits {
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
struct Snapshot {
    five_hour: Option<Saved>,
    seven_day: Option<Saved>,
}

impl Saved {
    fn reading(self, bucket: &'static str, window: &'static str, duration: u64) -> Result<Reading> {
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
            duration,
            observed,
            reset: self.resets_at,
            remaining: (100.0 - self.used_percentage) / 100.0,
        })
    }
}

impl Snapshot {
    fn readings(&self) -> Result<[Option<Reading>; 2]> {
        if self.five_hour.is_none() && self.seven_day.is_none() {
            return Err("missing window".into());
        }
        Ok([
            self.five_hour
                .map(|s| s.reading("five_hour", "five_hour", FIVE_HOURS))
                .transpose()?,
            self.seven_day
                .map(|s| s.reading("seven_day", "weekly", WEEK))
                .transpose()?,
        ])
    }
}

pub fn capture(dir: &Path) -> Result<()> {
    const LIMIT: u64 = 1024 * 1024;
    let mut data = Vec::new();
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err("oversize".into());
    }
    let Some(limits) = serde_json::from_slice::<Status>(&data)?.rate_limits else {
        return Ok(());
    };
    if limits.five_hour.is_none() && limits.seven_day.is_none() {
        return Ok(());
    }
    let _guard = state::private_directory(dir)?;
    // Never add a snapshot to an existing live or history database directory.
    for entry in std::fs::read_dir(dir)? {
        if entry?.file_name() != NAME {
            return Err("dedicated quota directory required".into());
        }
    }
    let path = dir.join(NAME);
    let mut snapshot = match std::fs::symlink_metadata(&path) {
        Ok(_) => serde_json::from_str::<Snapshot>(&access::private_text(&path, 1024)?)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Snapshot::default(),
        Err(e) => return Err(e.into()),
    };
    let observed_ns = OffsetDateTime::now_utc()
        .unix_timestamp_nanos()
        .try_into()?;
    let mut changed = false;
    for (slot, value) in [
        (&mut snapshot.five_hour, limits.five_hour),
        (&mut snapshot.seven_day, limits.seven_day),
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
    snapshot.readings()?;
    if changed {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, &snapshot)?;
        tmp.persist(path)?;
    }
    Ok(())
}

fn read(dir: &Path) -> Result<String> {
    let m = reader::directory(dir)?.metadata()?;
    if m.uid() != rustix::process::getuid().as_raw() || m.mode() & 0o077 != 0 {
        return Err("private directory required".into());
    }
    access::private_text(&dir.join(NAME), 1024)
}
pub fn check(dir: &Path) -> bool {
    read(dir)
        .and_then(|s| serde_json::from_str::<Snapshot>(&s)?.readings())
        .is_ok()
}

pub struct Source {
    dir: PathBuf,
    last: Option<blake3::Hash>,
}
impl Source {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, last: None }
    }
    pub fn poll(&mut self, metrics: &Metrics) {
        let Some(quota) = &metrics.quota else {
            return;
        };
        let Ok(text) = read(&self.dir) else {
            self.last = None;
            metrics.feature(Agent::Claude, "quota", false);
            return;
        };
        let hash = blake3::hash(text.as_bytes());
        if self.last == Some(hash) {
            return;
        }
        self.last = Some(hash);
        let readings = serde_json::from_str::<Snapshot>(&text)
            .map_err(|_| "schema")
            .and_then(|s| s.readings().map_err(|_| "invalid_value"));
        let mut valid = true;
        match readings {
            Ok(values) => {
                for r in values.into_iter().flatten() {
                    if matches!(quota.update(r, false), Update::Rejected) {
                        metrics.quota_rejected(Agent::Claude, "out_of_order");
                        valid = false;
                    } else {
                        metrics.supported(Agent::Claude, "quota");
                    }
                }
            }
            Err(reason) => {
                metrics.quota_rejected(Agent::Claude, reason);
                valid = false;
            }
        }
        metrics.feature(Agent::Claude, "quota", valid);
    }
}
