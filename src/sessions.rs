//! Local Claude Code status samples. Never credit their token readings to usage.
use crate::{
    Result, access, cli, now,
    provider::{self, Key, Model},
    reader, state,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

mod gauges;
pub use gauges::{Gauges, Published};

const FILE: &str = "sessions.json";
const MAX_BYTES: u64 = 4 * 1024 * 1024;

#[derive(clap::Args)]
pub struct Capture {
    /// Dedicated owner-only directory for this profile.
    #[arg(long)]
    directory: PathBuf,
    /// Explicit comparison group for this run.
    #[arg(long, value_enum)]
    workload: Workload,
}

#[derive(clap::Args)]
pub struct Report {
    #[arg(long)]
    directory: PathBuf,
    #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=86400))]
    session_ttl: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Workload {
    Coding,
    Review,
    Tests,
    Research,
    Other,
}

#[derive(Deserialize)]
struct Status {
    session_id: String,
    version: String,
    model: Selected,
    cost: Times,
    context_window: Option<Window>,
}
#[derive(Deserialize)]
struct Selected {
    id: String,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct Times {
    total_duration_ms: u64,
    total_api_duration_ms: Option<u64>,
}
#[derive(Deserialize)]
struct Window {
    context_window_size: Option<u32>,
    total_input_tokens: Option<u32>,
    current_usage: Option<Components>,
}
#[derive(Deserialize)]
struct Components {
    #[serde(rename = "input_tokens")]
    input: u32,
    #[serde(rename = "cache_creation_input_tokens")]
    writes: u32,
    #[serde(rename = "cache_read_input_tokens")]
    reads: u32,
}
#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Context {
    used: u32,
    limit: u32,
}
impl Window {
    fn context(self) -> Result<Option<Context>> {
        let parts = self
            .current_usage
            .map(|usage| {
                usage
                    .input
                    .checked_add(usage.reads)
                    .and_then(|n| n.checked_add(usage.writes))
                    .ok_or("context overflow")
            })
            .transpose()?;
        if matches!((parts,self.total_input_tokens),(Some(a),Some(b)) if a!=b) {
            return Err("inconsistent context".into());
        }
        let Some(used) = self.total_input_tokens.or(parts) else {
            return Ok(None);
        };
        let Some(limit) = self.context_window_size else {
            return Ok(None);
        };
        if limit == 0 || used > limit {
            return Err("invalid context".into());
        }
        Ok(Some(Context { used, limit }))
    }
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Reading {
    version: String,
    model: Model,
    workload: Workload,
    cost: Times,
    context: Option<Context>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    at: u64,
    reading: Reading,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    secret: Key,
    samples: u64,
    latest: BTreeMap<String, Sample>,
    comparisons: Vec<Group>,
    excluded_intervals: u64,
}

impl History {
    fn private(dir: &Path) -> Result<()> {
        let meta = reader::directory(dir)?.metadata()?;
        if meta.uid() != rustix::process::getuid().as_raw() || meta.mode() & 0o077 != 0 {
            return Err("private directory".into());
        }
        Ok(())
    }
    fn load(dir: &Path) -> Result<Self> {
        Self::private(dir)?;
        let contents = access::private_text(&dir.join(FILE), MAX_BYTES)?;
        let history: Self = serde_json::from_str(&contents)?;
        let cutoff = now();
        for sample in history.latest.values() {
            let r = &sample.reading;
            if !provider::valid_version(&r.version)
                || sample.at > cutoff
                || r.context.is_some_and(|c| c.limit == 0 || c.used > c.limit)
            {
                return Err("inconsistent history".into());
            }
        }
        if history
            .comparisons
            .iter()
            .any(|group| !provider::valid_version(&group.version))
        {
            return Err("invalid comparison".into());
        }
        Ok(history)
    }

    fn append(&mut self, input: Status, workload: Workload) -> Result<bool> {
        if input.session_id.trim().is_empty()
            || input.session_id.len() > 512
            || !provider::valid_version(&input.version)
        {
            return Err("invalid identity or version".into());
        }
        let session = provider::key(
            &self.secret,
            &[b"claude-session", input.session_id.as_bytes()],
        );
        let reading = Reading {
            version: input.version,
            model: Model::parse(Some(&input.model.id)),
            workload,
            cost: input.cost,
            context: input
                .context_window
                .map(Window::context)
                .transpose()?
                .flatten(),
        };
        let id = blake3::Hash::from_bytes(session).to_hex().to_string();
        if let Some(last) = self.latest.get(&id) {
            let old = &last.reading;
            if *old == reading {
                return Ok(false);
            }
            let elapsed = reading
                .cost
                .total_duration_ms
                .checked_sub(old.cost.total_duration_ms)
                .ok_or("regressing duration")?;
            // Session clocks span resumes. Keep the baseline and time across
            // a version, workload or model switch out of both cohorts.
            if old.version != reading.version
                || old.workload != reading.workload
                || old.model != reading.model
                || reading.model == Model::Unknown
            {
                self.excluded_intervals =
                    self.excluded_intervals.checked_add(1).ok_or("overflow")?;
            } else {
                let wait = old
                    .cost
                    .total_api_duration_ms
                    .zip(reading.cost.total_api_duration_ms)
                    .and_then(|(a, b)| b.checked_sub(a));
                let totals = if let Some(group) =
                    self.comparisons.iter_mut().find(|g| g.matches(&reading))
                {
                    &mut group.totals
                } else {
                    self.comparisons.push(Group::new(&reading));
                    &mut self.comparisons.last_mut().ok_or("group")?.totals
                };
                totals.add(elapsed, wait, reading.context)?;
            }
        }
        self.samples = self.samples.checked_add(1).ok_or("overflow")?;
        self.latest.insert(id, Sample { at: now(), reading });
        Ok(true)
    }
}

impl Capture {
    pub fn run(self) -> Result<()> {
        let mut input = Vec::new();
        std::io::stdin()
            .lock()
            .take(1_048_577)
            .read_to_end(&mut input)?;
        if input.len() > 1_048_576 || !input.trim_ascii_start().starts_with(b"{") {
            return Err("invalid status".into());
        }
        let status: Status = serde_json::from_slice(&input)?;
        let dir = self.directory;
        let lock = state::private_directory(&dir)?;
        for entry in std::fs::read_dir(&dir)? {
            if entry?.file_name() != FILE {
                return Err("dedicated directory".into());
            }
        }
        let path = dir.join(FILE);
        let mut history = if path.try_exists()? {
            History::load(&dir)?
        } else {
            let mut secret = [0; 32];
            getrandom::fill(&mut secret).map_err(|_| "random")?;
            History {
                secret,
                samples: 0,
                latest: BTreeMap::new(),
                comparisons: Vec::new(),
                excluded_intervals: 0,
            }
        };
        if history.append(status, self.workload)? {
            let encoded = serde_json::to_vec(&history)?;
            if encoded.len() as u64 > MAX_BYTES {
                return Err("full history".into());
            }
            let mut tmp = tempfile::NamedTempFile::new_in(&dir)?;
            tmp.write_all(&encoded)?;
            tmp.as_file().sync_all()?;
            tmp.persist(path)?;
            lock.sync_all()?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
    version: String,
    model: Model,
    workload: Workload,
    totals: Totals,
}
impl Group {
    fn matches(&self, r: &Reading) -> bool {
        self.version == r.version && self.model == r.model && self.workload == r.workload
    }
    fn new(r: &Reading) -> Self {
        Self {
            version: r.version.clone(),
            model: r.model,
            workload: r.workload,
            totals: Totals::default(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Totals {
    context_intervals: u64,
    peak_context: Option<Context>,
    intervals: u64,
    elapsed_ms: u64,
    api_intervals: u64,
    api_ms: Option<u64>,
}

impl Totals {
    fn add(&mut self, elapsed: u64, wait: Option<u64>, context: Option<Context>) -> Result<()> {
        self.intervals = self.intervals.checked_add(1).ok_or("overflow")?;
        self.elapsed_ms = self.elapsed_ms.checked_add(elapsed).ok_or("overflow")?;
        if let Some(wait) = wait {
            self.api_ms = Some(
                self.api_ms
                    .unwrap_or(0)
                    .checked_add(wait)
                    .ok_or("overflow")?,
            );
            self.api_intervals = self.api_intervals.checked_add(1).ok_or("overflow")?;
        }
        if let Some(c) = context {
            self.context_intervals = self.context_intervals.checked_add(1).ok_or("overflow")?;
            if self.peak_context.is_none_or(|old| c.busier(old)) {
                self.peak_context = Some(c);
            }
        }
        Ok(())
    }
}

impl Context {
    fn busier(self, other: Self) -> bool {
        u64::from(self.used) * u64::from(other.limit)
            > u64::from(other.used) * u64::from(self.limit)
    }
}

impl Report {
    pub fn run(self) -> Result<()> {
        cli::line(report(&self.directory, self.session_ttl)?)?;
        Ok(())
    }
}

pub fn report(directory: &Path, session_ttl: u64) -> Result<serde_json::Value> {
    use serde_json::json;
    let history = History::load(directory)?;
    let as_of = now();
    let sessions: Vec<_> = history
        .latest
        .values()
        .enumerate()
        .map(|(i, s)| {
            let r = &s.reading;
            let fresh = as_of.saturating_sub(s.at) < session_ttl;
            json!({"session":i+1,"version":r.version,"model":r.model.name(),"workload":r.workload,
                "observed_at":s.at,"fresh":fresh,"context":r.context.filter(|_|fresh),
                "elapsed_ms":r.cost.total_duration_ms,"api_ms":r.cost.total_api_duration_ms})
        })
        .collect();
    let comparisons: Vec<_> = history.comparisons.iter().map(|g| {
            json!({"version":g.version,"model":g.model.name(),"workload":g.workload,"totals":g.totals})
        }).collect();
    Ok(
        json!({"agent":"claude","as_of":as_of,"sessions":sessions,"comparisons":comparisons,
        "excluded_intervals":history.excluded_intervals,"samples":history.samples}),
    )
}

pub fn readable(dir: &Path) -> bool {
    History::load(dir).is_ok()
}
