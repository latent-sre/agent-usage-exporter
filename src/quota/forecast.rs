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
    time::Duration,
};

const HISTORY_FILE: &str = "observations.jsonl";
const PROFILE_FILE: &str = "profile.keyed";
const MAX_HISTORY_BYTES: u64 = 4 * 1024 * 1024;
const HOUR: u64 = 3600;
const NANOS_PER_SECOND: u128 = 1_000_000_000;
const HOUR_NS: u128 = HOUR as u128 * NANOS_PER_SECOND;
const MIN_SPAN_NS: u128 = 600 * NANOS_PER_SECOND;

#[derive(clap::Args)]
pub struct Forecast {
    /// Dedicated observations for one local profile.
    #[arg(long)]
    directory: PathBuf,
    /// Replay at a Unix second, ignoring later readings.
    #[arg(long)]
    as_of: Option<u64>,
    /// Indent JSON for interactive inspection.
    #[arg(long)]
    pretty: bool,
    #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=86400))]
    quota_ttl: u64,
}

#[derive(Clone, Copy)]
enum Dispute {
    Balance,
    // Latest advertised deadline, or no upper bound if any receipt omitted it.
    Reset(Option<u64>),
}

#[derive(Deserialize, Serialize, Clone)]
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
    // Computed while reading. A file cannot declare or clear a dispute.
    #[serde(skip)]
    dispute: Option<Dispute>,
}
impl Sample {
    fn boundary(&self) -> Option<u64> {
        match self.dispute {
            Some(Dispute::Reset(bound)) => bound,
            _ => self.reset,
        }
    }

    // Called only for the same meter and instant. Compare the two observed
    // fields, never derived state. A later copy cannot undo an earlier tie.
    fn reconcile(&mut self, next: &Self) {
        if self.reset != next.reset || matches!(self.dispute, Some(Dispute::Reset(_))) {
            let bound = self.boundary().zip(next.reset).map(|(a, b)| a.max(b));
            self.dispute = Some(Dispute::Reset(bound));
            self.reset = None;
            self.remaining = None;
        } else if self.remaining != next.remaining {
            self.dispute = Some(Dispute::Balance);
            self.remaining = None;
        }
    }

    fn instant(&self) -> u128 {
        u128::from(self.at) * NANOS_PER_SECOND + u128::from(self.subsec_ns)
    }

    fn valid(&self) -> bool {
        let Some(max) = reset_limit(self.agent, &self.bucket, &self.window) else {
            return false;
        };
        u128::from(self.subsec_ns) < NANOS_PER_SECOND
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
    heartbeat: u64,
}
impl Recorder {
    pub fn preview(
        dir: &Path,
        profile: Option<&str>,
        secret: Option<&crate::provider::Key>,
    ) -> Result<()> {
        if state::State::existing_private_dir(dir)? {
            Self::inspect(dir, profile, secret)?;
        }
        Ok(())
    }

    // Check existing evidence without a writer lock or creating a key. A
    // missing state key is valid for a fresh profile, never for a bound one.
    fn inspect(
        dir: &Path,
        profile: Option<&str>,
        secret: Option<&crate::provider::Key>,
    ) -> Result<(String, Option<String>)> {
        let mut bound = false;
        let mut history = false;
        for entry in std::fs::read_dir(dir)? {
            let name = entry?.file_name();
            if name == PROFILE_FILE {
                bound = true;
            } else if name == HISTORY_FILE {
                history = true;
            } else {
                return Err("dedicated directory required".into());
            }
        }
        let path = dir.join(HISTORY_FILE);
        let existing = if history {
            access::private_text(&path, MAX_HISTORY_BYTES)?
        } else {
            String::new()
        };
        let (_, tail) = committed(&existing);
        let marker = "{\"agent\":";
        if !(marker.starts_with(tail) || tail.starts_with(marker)) {
            return Err("unrecognized history tail".into());
        }
        // The alias stays private. A different live profile key, changing
        // aliases or silently dropping the binding must never mix histories.
        let encoded = profile.zip(secret).map(|(alias, key)| {
            let tag = crate::provider::key(key, &[b"forecast-profile", alias.as_bytes()]);
            blake3::Hash::from_bytes(tag).to_hex().to_string()
        });
        if bound {
            let expected = encoded.ok_or("forecast profile required")?;
            if access::private_text(&dir.join(PROFILE_FILE), 64)? != expected {
                return Err("different forecast profile".into());
            }
            return Ok((existing, None));
        }
        if profile.is_some() && !existing.is_empty() {
            return Err("cannot bind existing observations".into());
        }
        Ok((existing, encoded))
    }

    pub fn open(
        dir: &Path,
        ttl: u64,
        profile: Option<&str>,
        secret: &crate::provider::Key,
    ) -> Result<Self> {
        let lock = state::private_directory(dir)?;
        let path = dir.join(HISTORY_FILE);
        let (existing, bind) = Self::inspect(dir, profile, Some(secret))?;
        if let Some(encoded) = bind {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(dir.join(PROFILE_FILE))?;
            file.write_all(encoded.as_bytes())?;
            file.sync_all()?;
        }
        let out = OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .custom_flags(i32::try_from(rustix::fs::OFlags::NOFOLLOW.bits())?)
            .open(path)?;
        let m = out.metadata()?;
        if m.nlink() != 1
            || m.mode() & 0o077 != 0
            || !m.is_file()
            || m.uid() != rustix::process::getuid().as_raw()
        {
            return Err("private file required".into());
        }
        let (prefix, tail) = committed(&existing);
        if !tail.is_empty() {
            // Serialized samples contain only ASCII. Never append a new
            // observation to an interrupted write or trim an unrelated file.
            if m.len() != existing.len() as u64 {
                return Err("history changed".into());
            }
            out.set_len(prefix.len() as u64)?;
        }
        Ok(Self {
            heartbeat: (ttl / 2).clamp(1, 900),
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
            .map(|r| {
                Some(Sample {
                    agent: r.agent,
                    bucket: r.bucket.into(),
                    window: r.window.into(),
                    at: r.observed_seconds()?,
                    subsec_ns: r.observed.nanosecond(),
                    reset: r.reset,
                    dispute: None,
                    remaining: match r.balance {
                        Balance::Ratio(n) => Some(n),
                        _ => None,
                    },
                })
            })
            .collect::<Option<_>>()
            .ok_or("invalid observation timestamp")?;
        let mut buf = Vec::new();
        for r in current {
            let prior = self
                .previous
                .iter_mut()
                .find(|s| s.agent == r.agent && s.bucket == r.bucket && s.window == r.window);
            if let Some(old) = prior {
                if r.instant() <= old.instant()
                    || (old.reset == r.reset
                        && old.remaining == r.remaining
                        && r.at - old.at < self.heartbeat)
                {
                    continue;
                }
                old.clone_from(&r);
            } else {
                self.previous.push(r.clone());
            }
            serde_json::to_writer(&mut buf, &r)?;
            buf.push(b'\n');
        }
        if !buf.is_empty() {
            if self.out.metadata()?.len().saturating_add(buf.len() as u64) > MAX_HISTORY_BYTES {
                return Err("history full".into());
            }
            self.out.write_all(&buf)?;
        }
        Ok(())
    }
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Withheld {
    Sparse,
    Discontinuous,
    MissingReset,
    MissingRatio,
    Stale,
    RefreshRequired,
    ConflictingObservations,
}

struct Pace {
    speed: f64,
    observations: usize,
    span_seconds: u64,
}

// Each prediction sees only its prefix. Use just the latest continuous,
// decreasing or flat series with an unchanged reset in the last six hours.
fn rate(rows: &[Sample]) -> std::result::Result<Pace, Withheld> {
    let last = rows.last().ok_or(Withheld::Sparse)?;
    let recent = &rows[rows.partition_point(|r| r.instant() + 6 * HOUR_NS < last.instant())..];
    let mut start = 0;
    for (i, pair) in recent.windows(2).enumerate().rev() {
        let (a, b) = (&pair[0], &pair[1]);
        if b.instant() - a.instant() > HOUR_NS
            || a.reset != b.reset
            || a.remaining.is_none()
            || b.remaining.is_none()
            || b.remaining > a.remaining
        {
            // A conflict has no balance. Start after it on the next clean reading.
            start = i + 1;
            break;
        }
    }
    let recent = &recent[start..];
    let first = recent.first().ok_or(Withheld::Discontinuous)?;
    let elapsed = last.instant() - first.instant();
    if recent.len() < 3 || elapsed < MIN_SPAN_NS {
        return Err(if start == 0 {
            Withheld::Sparse
        } else {
            Withheld::Discontinuous
        });
    }
    let consumed = first.remaining.ok_or(Withheld::MissingRatio)?
        - last.remaining.ok_or(Withheld::MissingRatio)?;
    // The continuous suffix is at most six hours, including fractional seconds.
    let duration =
        Duration::from_nanos(u64::try_from(elapsed).map_err(|_| Withheld::Discontinuous)?);
    Ok(Pace {
        speed: consumed * 100.0 * 3600.0 / duration.as_secs_f64(),
        observations: recent.len(),
        span_seconds: duration.as_secs(),
    })
}

fn rounded(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

fn exhaustion(at: u64, remaining: f64, rate: f64, reset: u64) -> Option<u64> {
    if remaining == 0.0 {
        return Some(at);
    }
    if rate <= 0.0 {
        return None;
    }
    let wait = Duration::try_from_secs_f64((remaining * 100.0 * 3600.0 / rate).round()).ok()?;
    let t = at.checked_add(wait.as_secs())?;
    (t < reset).then_some(t)
}

// Keep calibration separate for each meter, predictor and forecast class.
// A reset contributes once, only after its outcome has become observable.
#[derive(Default)]
struct Outcomes {
    windows: u32,
    exhausted: u32,
}

impl Outcomes {
    fn probability(&self) -> Option<f64> {
        // Add one outcome of each kind to avoid certainty from a short run.
        (self.windows > 0)
            .then(|| (f64::from(self.exhausted) + 1.0) / (f64::from(self.windows) + 2.0))
    }

    fn summary(&self) -> Value {
        if self.windows == 0 {
            return json!({"windows":0,"exhausted":0,"rate":null,"wilson_95":null,"next_probability":null});
        }
        let n = f64::from(self.windows);
        let p = f64::from(self.exhausted) / n;
        let z = 1.959_963_984_540_054;
        let scale = 1.0 + z * z / n;
        let center = (p + z * z / (2.0 * n)) / scale;
        let half = z * ((p * (1.0 - p) + z * z / (4.0 * n)) / n).sqrt() / scale;
        json!({"windows":self.windows, "exhausted":self.exhausted,
            "rate":rounded(p),"next_probability":self.probability().map(rounded),
            "wilson_95":[rounded((center-half).max(0.0)),rounded((center+half).min(1.0))]})
    }
}

#[derive(Default)]
struct Calibration {
    warning: Outcomes,
    no_warning: Outcomes,
    tested: u32,
    squared_error: f64,
    binary_errors: u32,
}
impl Calibration {
    fn record(&mut self, warned: bool, exhausted: bool) {
        let class = if warned {
            &mut self.warning
        } else {
            &mut self.no_warning
        };
        // Score the earlier estimate before admitting this observation.
        if let Some(probability) = class.probability() {
            self.tested += 1;
            self.squared_error += (probability - f64::from(exhausted)).powi(2);
            self.binary_errors += u32::from(warned != exhausted);
        }
        class.windows += 1;
        class.exhausted += u32::from(exhausted);
    }

    fn summary(&self) -> Value {
        let mean = |sum| (self.tested > 0).then(|| rounded(sum / f64::from(self.tested)));
        json!({"warning":self.warning.summary(),"no_warning":self.no_warning.summary(),
            "tested":self.tested,"brier":mean(self.squared_error),
            "binary_brier":mean(f64::from(self.binary_errors))})
    }
}

#[derive(Default, Serialize)]
struct Score {
    #[serde(skip)]
    calibration: Calibration,
    windows: usize,
    withheld: usize,
    false_warnings: usize,
    missed_exhaustions: usize,
    timed: usize,
    absolute_error_seconds: u64,
    // Distinct windows supporting the most recently issued prediction.
    support_windows: u32,
}

struct Prediction {
    at: Option<u64>,
    support_windows: u32,
}
impl Score {
    fn record(&mut self, prediction: Option<Prediction>, actual: Option<u64>) {
        self.windows += 1;
        let Some(prediction) = prediction else {
            self.withheld += 1;
            return;
        };
        self.calibration
            .record(prediction.at.is_some(), actual.is_some());
        self.support_windows = prediction.support_windows;
        match (prediction.at, actual) {
            (Some(_), None) => self.false_warnings += 1,
            (None, Some(_)) => self.missed_exhaustions += 1,
            (Some(p), Some(a)) => {
                self.timed += 1;
                self.absolute_error_seconds += p.abs_diff(a);
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Weekday {
    sum: f64,
    max: f64,
    // The complete history fits in four MiB, even with one row per window.
    count: u32,
}
impl Weekday {
    fn mean(&self) -> Option<f64> {
        (self.count >= 2).then(|| self.sum / f64::from(self.count))
    }
}

// Count at most one exclusion per window, before scoring either method.
#[derive(Default, Serialize)]
struct Excluded {
    conflicting_observations: usize,
    inconsistent_reset: usize,
    missing_ratio: usize,
    balance_increased: usize,
    outcome_unknown: usize,
}

#[derive(Default)]
struct Backtest {
    excluded: Excluded,
    baseline: Score,
    weekday: Score,
    history: [Weekday; 7],
}

fn weekday(at: u64) -> usize {
    ((at / 86400) % 7) as usize
}

impl Backtest {
    fn complete(&mut self, window: &[Sample]) {
        let Some(end) = window.last() else { return };
        if window.iter().any(|r| r.dispute.is_some()) {
            self.excluded.conflicting_observations += 1;
            return;
        }
        let Some(reset) = end.reset else { return };
        if end.at >= reset || window.iter().any(|r| r.reset != Some(reset)) {
            self.excluded.inconsistent_reset += 1;
            return;
        }
        if window.iter().any(|r| r.remaining.is_none()) {
            self.excluded.missing_ratio += 1;
            return;
        }
        // A refill or account change before the advertised reset breaks
        // the link between the prediction and the apparent outcome.
        if window.windows(2).any(|p| p[0].remaining < p[1].remaining) {
            self.excluded.balance_increased += 1;
            return;
        }
        let actual = window
            .iter()
            .find(|r| r.remaining == Some(0.0))
            .map(|r| r.at);
        if actual.is_none() && reset - end.at > 300 {
            self.excluded.outcome_unknown += 1;
            return;
        }
        let mut baseline = None;
        let mut historical = None;
        // One prediction per window. Add this observation to the weekday
        // reference only after predicting from earlier completed windows.
        if let Some(p) = window.get(2)
            && let Some(left) = p.remaining
            && left > 0.0
            && let Ok(pace) = rate(&window[..3])
        {
            let prior = &mut self.history[weekday(p.at)];
            let predict = |speed, support_windows| Prediction {
                at: exhaustion(p.at, left, speed, reset),
                support_windows,
            };
            baseline = Some(predict(pace.speed, 1));
            historical = prior.mean().map(|speed| predict(speed, prior.count));
            // A positive reading near reset cannot refute a later warning.
            // Require held-out evidence for both methods on the same windows
            // before training the weekday reference.
            if actual.is_none()
                && (end.instant() == p.instant()
                    || [&baseline, &historical]
                        .into_iter()
                        .flatten()
                        .any(|prediction| prediction.at.is_some_and(|at| at > end.at)))
            {
                self.excluded.outcome_unknown += 1;
                return;
            }
            prior.sum += pace.speed;
            prior.max = prior.max.max(pace.speed);
            prior.count += 1;
        }
        self.baseline.record(baseline, actual);
        self.weekday.record(historical, actual);
    }
}

fn projection(
    last: &Sample,
    current: &[Sample],
    prior: &Weekday,
    as_of: u64,
    ttl: u64,
) -> std::result::Result<Value, Withheld> {
    if last.dispute.is_some() {
        return Err(Withheld::ConflictingObservations);
    }
    let reset = last.reset.ok_or(Withheld::MissingReset)?;
    let left = last.remaining.ok_or(Withheld::MissingRatio)?;
    if as_of >= reset || as_of - last.at >= ttl {
        return Err(Withheld::Stale);
    }
    let pace = rate(current)?;
    let hours = Duration::from_secs(reset - last.at).as_secs_f64() / 3600.0;
    let sustainable = 100.0 * left / hours;
    let deadline = exhaustion(last.at, left, pace.speed, reset);
    if deadline.is_some_and(|t| t <= as_of && left > 0.0) {
        return Err(Withheld::RefreshRequired);
    }
    let unused = |speed: f64| rounded((100.0 * left - speed * hours).max(0.0));
    let scenarios = [0.5, 1.0, 1.5].map(|multiplier| {
        let speed = pace.speed * multiplier;
        json!({"multiplier":multiplier,"points_per_hour":rounded(speed),
            "exhaustion_at":exhaustion(last.at,left,speed,reset),"unused_percent":unused(speed)})
    });
    let mean = prior.mean();
    Ok(json!({
        "points_per_hour":rounded(pace.speed),"exhaustion_at":deadline,
        "unused_percent":unused(pace.speed),"sustainable_points_per_hour":rounded(sustainable),
        "above_sustainable_rate":rounded(pace.speed)>rounded(sustainable),
        "assumption":"constant_recent_rate","confidence":"single_window",
        "support_windows":1,"observations":pace.observations,"span_seconds":pace.span_seconds,
        "scenarios":scenarios,
        "same_weekday_utc":{"support_windows":prior.count,
            "points_per_hour":mean.map(rounded),
            "above_historical_range":mean.map(|_|rounded(pace.speed)>rounded(prior.max))}
    }))
}

fn meter(mut rows: Vec<Sample>, as_of: u64, ttl: u64) -> Result<Value> {
    rows.sort_by_key(Sample::instant);
    // Collapse an instant before detecting reset boundaries. Preserve the
    // reset only when all copies agree. A later duplicate cannot clear a tie.
    rows.dedup_by(|next, kept| {
        if next.instant() != kept.instant() {
            return false;
        }
        kept.reconcile(next);
        true
    });
    let last = rows.last().ok_or("empty")?;
    let mut backtest = Backtest::default();
    let mut windows = 1;
    let mut start = 0;
    for i in 1..rows.len() {
        if rows[i - 1]
            .boundary()
            .is_some_and(|reset| rows[i].at >= reset && rows[i].reset != Some(reset))
        {
            backtest.complete(&rows[start..i]);
            windows += 1;
            start = i;
        }
    }
    let current = &rows[start..];
    if last.boundary().is_some_and(|r| r <= as_of) {
        backtest.complete(current);
    }
    let estimate = projection(
        last,
        current,
        &backtest.history[weekday(last.at)],
        as_of,
        ttl,
    );
    Ok(json!({
        "agent":last.agent,"bucket":last.bucket,"window":last.window,
        "observed_at":last.at,"observed_subsec_ns":last.subsec_ns,
        "reset":last.reset,"observed_remaining_percent":last.remaining.map(|n|rounded(n*100.0)),
        "independent_windows":windows,"projection":estimate.as_ref().ok(),"withheld":estimate.err(),
        "backtest":{"prediction_at":"third_observation","excluded":backtest.excluded,
            "recent":backtest.baseline,"same_weekday_utc":backtest.weekday,
            "calibration":{"recent":backtest.baseline.calibration.summary(),
                "same_weekday_utc":backtest.weekday.calibration.summary()}}
    }))
}

impl Forecast {
    pub fn run(self) -> Result<()> {
        let report = report(
            &self.directory,
            self.as_of.unwrap_or_else(now),
            self.quota_ttl,
        )?;
        if self.pretty {
            crate::cli::line(serde_json::to_string_pretty(&report)?)?;
        } else {
            crate::cli::line(report)?;
        }
        Ok(())
    }
}
fn committed(text: &str) -> (&str, &str) {
    text.split_at(text.rfind('\n').map_or(0, |i| i + 1))
}
fn reset_limit(agent: Agent, bucket: &str, window: &str) -> Option<u64> {
    let matches = |(slot, period, duration): (&str, &str, u64)| {
        (slot == bucket && period == window).then_some(duration)
    };
    match agent {
        Agent::Gemini => None,
        Agent::Agy => super::agy::SLOTS.into_iter().find_map(matches),
        Agent::Claude => super::claude::SLOTS.into_iter().find_map(matches),
        Agent::Codex => {
            if !super::CODEX_BUCKETS.contains(&bucket) && !super::SPARK_BUCKETS.contains(&bucket) {
                return None;
            }
            super::CODEX_WINDOWS
                .into_iter()
                .find_map(|(minutes, name)| (window == name).then_some(u64::from(minutes) * 60))
        }
        // Permit replay of normalized Go recordings even in builds
        // without the Go adapter. Monthly has a ceiling, no fixed length.
        Agent::Opencode => [
            ("go_rolling", "five_hour", 5 * HOUR),
            ("go_weekly", "weekly", 168 * HOUR),
            ("go_monthly", "monthly", 31 * 24 * HOUR),
        ]
        .into_iter()
        .find_map(matches),
    }
}

// On a malformed row accept only an unambiguous top-level timestamp
// for replay filtering. An unreadable or repeated field cannot prove
// the damage happened after the cutoff.
#[derive(Deserialize)]
struct Timestamp {
    at: u64,
}

// Recover only a unique, supported meter from a malformed observation.
// Deserializing into a map would silently choose the last duplicate key.
#[derive(Deserialize)]
struct MeterId {
    agent: Agent,
    bucket: String,
    window: String,
}

pub fn report(directory: &Path, as_of: u64, ttl: u64) -> Result<Value> {
    let text = access::private_text(&directory.join(HISTORY_FILE), MAX_HISTORY_BYTES)?;
    let mut groups = BTreeMap::new();
    let (prefix, tail) = committed(&text);
    let mut invalid = 0u64;
    for line in prefix.lines() {
        // Serde can decode structs from positional arrays. Only a JSON
        // object can establish a named timestamp or meter for recovery.
        if !line.trim_start().starts_with('{') {
            invalid += 1;
            groups.clear();
            continue;
        }
        let row = match serde_json::from_str::<Sample>(line) {
            Ok(row) if row.at > as_of => continue,
            Ok(row) if row.valid() && i64::try_from(row.at).is_ok() => row,
            Err(_) if serde_json::from_str::<Timestamp>(line).is_ok_and(|r| r.at > as_of) => {
                continue;
            }
            _ => {
                invalid += 1;
                // Do not bridge a damaged record. Preserve other meters
                // when the affected slot is identifiable.
                if let Ok(id) = serde_json::from_str::<MeterId>(line)
                    && reset_limit(id.agent, &id.bucket, &id.window).is_some()
                {
                    groups.remove(&(id.agent.name(), id.bucket, id.window));
                } else {
                    groups.clear();
                }
                continue;
            }
        };
        groups
            .entry((row.agent.name(), row.bucket.clone(), row.window.clone()))
            .or_insert_with(Vec::new)
            .push(row);
    }
    let mut meters = Vec::new();
    for rows in groups.into_values() {
        meters.push(meter(rows, as_of, ttl)?);
    }
    Ok(
        json!({"as_of":as_of,"scope":"local","meters":meters,"invalid_rows":invalid,"incomplete_tail":!tail.is_empty()}),
    )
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
                if !auth.accepts(
                    headers
                        .get("authorization")
                        .map(axum::http::HeaderValue::as_bytes),
                ) {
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
