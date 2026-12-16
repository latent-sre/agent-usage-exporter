//! One private directory per profile. Never pool levels or add percentages.
//! Forecasts are advisory and never write back to a quota observation.
use super::{Balance, Quota};
use crate::{Result, access, now, provider::Agent, state};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const FILE: &str = "observations.jsonl";
const MAX: u64 = 4 * 1024 * 1024;
const HOUR: u64 = 3600;

#[derive(clap::Args)]
pub struct Forecast {
    /// Dedicated observations for one local profile.
    #[arg(long)]
    directory: PathBuf,
    /// Replay at a Unix second, ignoring later readings.
    #[arg(long)]
    as_of: Option<u64>,
    #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=86400))]
    quota_ttl: u64,
}

#[derive(Deserialize, Serialize, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
struct Sample {
    agent: Agent,
    bucket: String,
    window: String,
    at: u64,
    #[serde(default)]
    subsec_ns: u32,
    reset: Option<u64>,
    remaining: Option<f64>,
}
impl Sample {
    fn instant(&self) -> u128 {
        u128::from(self.at) * 1_000_000_000 + u128::from(self.subsec_ns)
    }

    fn valid(&self) -> bool {
        let slot = (self.agent, self.bucket.as_str(), self.window.as_str());
        let known = matches!(
            slot,
            (
                Agent::Codex,
                "primary" | "secondary" | "spark_primary" | "spark_secondary",
                "hourly" | "five_hour" | "daily" | "weekly"
            ) | (Agent::Claude, "five_hour", "five_hour")
                | (Agent::Claude, "seven_day", "weekly")
                | (Agent::Agy, "gemini-weekly" | "3p-weekly", "weekly")
                | (Agent::Agy, "gemini-5h" | "3p-5h", "five_hour")
                | (Agent::Opencode, "go_rolling", "five_hour")
                | (Agent::Opencode, "go_weekly", "weekly")
                | (Agent::Opencode, "go_monthly", "monthly")
        );
        let max = match self.window.as_str() {
            "hourly" => HOUR,
            "five_hour" => 5 * HOUR,
            "daily" => 24 * HOUR,
            "weekly" => 168 * HOUR,
            _ => 31 * 24 * HOUR,
        };
        known
            && self.subsec_ns < 1_000_000_000
            && self.remaining.is_none_or(|n| (0.0..=1.0).contains(&n))
            && self.reset.is_none_or(|t| {
                (self.agent == Agent::Agy && t <= self.at)
                    || (t >= self.at && t - self.at <= max + 60)
            })
    }
}

pub struct Recorder {
    _lock: File,
    out: File,
    previous: Vec<Sample>,
}
impl Recorder {
    pub fn open(dir: &Path) -> Result<Self> {
        let lock = state::private_directory(dir)?;
        for entry in std::fs::read_dir(dir)? {
            if entry?.file_name() != FILE {
                return Err("dedicated directory required".into());
            }
        }
        let path = dir.join(FILE);
        if path.try_exists()? {
            access::private_text(&path, MAX)?;
        }
        let out = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32)
            .open(path)?;
        let m = out.metadata()?;
        if m.nlink() != 1
            || m.mode() & 0o077 != 0
            || !m.is_file()
            || m.uid() != rustix::process::getuid().as_raw()
        {
            return Err("private file required".into());
        }
        Ok(Self {
            _lock: lock,
            out,
            previous: Vec::new(),
        })
    }

    pub fn record(&mut self, quota: &Quota) -> Result<()> {
        let current: Vec<_> = quota
            .values
            .lock()
            .map_err(|_| "quota unavailable")?
            .values()
            .map(|r| Sample {
                agent: r.agent,
                bucket: r.bucket.into(),
                window: r.window.into(),
                at: r.observed.unix_timestamp() as u64,
                subsec_ns: r.observed.nanosecond(),
                reset: r.reset,
                remaining: match r.balance {
                    Balance::Ratio(n) => Some(n),
                    _ => None,
                },
            })
            .collect();
        let mut buf = Vec::new();
        for r in &current {
            if !self.previous.contains(r) {
                serde_json::to_writer(&mut buf, r)?;
                buf.push(b'\n');
            }
        }
        if !buf.is_empty() {
            if self.out.metadata()?.len().saturating_add(buf.len() as u64) > MAX {
                return Err("history full".into());
            }
            self.out.write_all(&buf)?;
            self.previous = current;
        }
        Ok(())
    }
}

// Each prediction sees only its prefix. The last six hours require a
// continuous decreasing or flat series with a known, unchanged reset.
fn rate(rows: &[Sample]) -> std::result::Result<f64, &'static str> {
    let last = rows.last().ok_or("sparse")?;
    let hour_ns = u128::from(HOUR) * 1_000_000_000;
    let recent = &rows[rows.partition_point(|r| r.instant() + 6 * hour_ns < last.instant())..];
    let first = recent.first().ok_or("sparse")?;
    let elapsed = last.instant() - first.instant();
    if recent.len() < 3 || elapsed < 600_000_000_000 {
        return Err("sparse");
    }
    for pair in recent.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if b.instant() == a.instant()
            || b.instant() - a.instant() > hour_ns
            || a.reset != b.reset
            || a.remaining.is_none()
            || b.remaining.is_none()
            || b.remaining > a.remaining
        {
            return Err("discontinuous");
        }
    }
    Ok(
        (first.remaining.ok_or("missing")? - last.remaining.ok_or("missing")?)
            * 100.0
            * hour_ns as f64
            / elapsed as f64,
    )
}

fn exhaustion(at: u64, remaining: f64, rate: f64, reset: u64) -> Option<u64> {
    if remaining == 0.0 {
        return Some(at);
    }
    if rate <= 0.0 {
        return None;
    }
    let t = at.saturating_add((remaining * 100.0 * HOUR as f64 / rate).round() as u64);
    (t < reset).then_some(t)
}

#[derive(Default, Serialize)]
struct Score {
    windows: usize,
    withheld: usize,
    false_warnings: usize,
    missed_exhaustions: usize,
    timed: usize,
    absolute_error_seconds: u64,
}
impl Score {
    fn score(&mut self, predicted: Option<Option<u64>>, actual: Option<u64>) {
        self.windows += 1;
        match (predicted, actual) {
            (None, _) => self.withheld += 1,
            (Some(Some(_)), None) => self.false_warnings += 1,
            (Some(None), Some(_)) => self.missed_exhaustions += 1,
            (Some(Some(p)), Some(a)) => {
                self.timed += 1;
                self.absolute_error_seconds += p.abs_diff(a);
            }
            _ => {}
        }
    }
}

fn meter(mut rows: Vec<Sample>, as_of: u64, ttl: u64) -> Result<Value> {
    rows.sort_by_key(Sample::instant);
    rows.dedup();
    let last = rows.last().ok_or("empty")?;
    let mut windows = Vec::<&[Sample]>::new();
    let mut start = 0;
    for i in 1..rows.len() {
        if rows[i - 1]
            .reset
            .is_some_and(|reset| rows[i].at >= reset && rows[i].reset != Some(reset))
        {
            windows.push(&rows[start..i]);
            start = i;
        }
    }
    let mut current = &rows[start..];
    if last.reset.is_some_and(|r| r <= as_of) {
        windows.push(current);
        current = &[];
    }
    let recent = (|| {
        let reset = last.reset.ok_or("missing_reset")?;
        let left = last.remaining.ok_or("missing_ratio")?;
        if as_of >= reset || as_of - last.at >= ttl {
            return Err("stale");
        }
        let speed = rate(current)?;
        let hours = (reset - last.at) as f64 / HOUR as f64;
        let deadline = exhaustion(last.at, left, speed, reset);
        if deadline.is_some_and(|t| t <= as_of && left > 0.0) {
            return Err("refresh_required");
        }
        Ok(json!({"points_per_hour":speed,"exhaustion_at":deadline,
            "unused_percent":(100.0*left-speed*hours).max(0.0),
            "sustainable_points_per_hour":100.0*left/hours,
            "above_sustainable_rate":speed>100.0*left/hours,
            "assumption":"constant_recent_rate","confidence":"single_window"}))
    })();
    let mut baseline = Score::default();
    let mut weekday = Score::default();
    let mut history = [(0.0, 0u64); 7];
    for w in &windows {
        // One prediction per window at observation three. Score only windows
        // with an observed exhaustion or an observation close to reset.
        let Some(end) = w.last() else { continue };
        let Some(reset) = end.reset else { continue };
        // An already expired status line is valid historical evidence,
        // but cannot establish balance or exhaustion before the reset.
        if end.at >= reset
            || w.iter()
                .any(|r| r.reset != Some(reset) || r.remaining.is_none())
        {
            continue;
        }
        let actual = w.iter().find(|r| r.remaining == Some(0.0)).map(|r| r.at);
        if actual.is_none() && reset - end.at > 300 {
            continue;
        }
        let mut predictions = [None, None];
        if let Some(p) = w.get(2)
            && let Some(left) = p.remaining
            && left > 0.0
            && let Ok(speed) = rate(&w[..3])
        {
            predictions[0] = Some(exhaustion(p.at, left, speed, reset));
            let (sum, n) = &mut history[((p.at / 86400) % 7) as usize];
            if *n >= 2 {
                predictions[1] = Some(exhaustion(p.at, left, *sum / *n as f64, reset));
            }
            *sum += speed;
            *n += 1;
        }
        baseline.score(predictions[0], actual);
        weekday.score(predictions[1], actual);
    }
    Ok(
        json!({"agent":last.agent,"bucket":last.bucket,"window":last.window,"observed_at":last.at,"observed_subsec_ns":last.subsec_ns,
        "reset":last.reset,"observed_remaining_percent":last.remaining.map(|n|n*100.0),
        "independent_windows":windows.len()+usize::from(!current.is_empty()),"projection":recent.as_ref().ok(),"withheld":recent.err(),
        "backtest":{"recent":baseline,"same_weekday_utc":weekday}}),
    )
}

impl Forecast {
    pub fn run(self) -> Result<()> {
        let report = report(
            &self.directory,
            self.as_of.unwrap_or_else(now),
            self.quota_ttl,
        )?;
        println!("{report}");
        Ok(())
    }
}
pub fn report(directory: &Path, as_of: u64, ttl: u64) -> Result<Value> {
    let text = access::private_text(&directory.join(FILE), MAX)?;
    let mut groups = BTreeMap::new();
    for line in text.lines() {
        let row: Sample = serde_json::from_str(line)?;
        if row.at > as_of {
            continue;
        }
        if !row.valid() || row.at > i64::MAX as u64 {
            return Err("invalid observation".into());
        }
        groups
            .entry((row.agent.name(), row.bucket.clone(), row.window.clone()))
            .or_insert_with(Vec::new)
            .push(row);
    }
    let mut meters = Vec::new();
    for rows in groups.into_values() {
        meters.push(meter(rows, as_of, ttl)?);
    }
    Ok(json!({"as_of":as_of,"scope":"local","meters":meters}))
}

/// Serve derived values only on the explicitly authenticated live listener.
pub fn route(app: axum::Router, dir: PathBuf, auth: access::Bearer, ttl: u64) -> axum::Router {
    use axum::{
        http::{HeaderMap, StatusCode, Uri},
        routing::get,
    };
    let slots = std::sync::Arc::new(tokio::sync::Semaphore::new(1));
    app.route(
        "/api/v1/forecast",
        get(move |headers: HeaderMap, uri: Uri| {
            let slots = slots.clone();
            let dir = dir.clone();
            async move {
                if !auth.accepts(headers.get("authorization").map(|h| h.as_bytes())) {
                    return Err(StatusCode::UNAUTHORIZED);
                }
                if uri.query().is_some() {
                    return Err(StatusCode::BAD_REQUEST);
                }
                let permit = slots
                    .try_acquire_owned()
                    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
                let data = tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    report(&dir, now(), ttl)
                })
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                Ok((
                    [
                        ("content-type", "application/json"),
                        ("cache-control", "no-store"),
                    ],
                    data.to_string(),
                ))
            }
        }),
    )
}
