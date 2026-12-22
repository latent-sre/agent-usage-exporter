//! One observation per logical turn. This report is deliberately independent of
//! the usage ledger and live telemetry. Latencies are never inferred from file order.
use crate::{Result, access, cli, provider, reader, sessions::Workload};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

const MAX_RUNS: usize = 20_000;
const MAX_GROUPS: usize = 256;
const MAX_LINE: u64 = 1024 * 1024;

#[derive(clap::Args)]
#[group(required = true, multiple = false)]
pub struct Report {
    /// Owner-only JSON Lines execution samples.
    #[arg(long)]
    samples: Option<PathBuf>,
    /// One selected Codex rollout. Reads only completed lines.
    #[arg(long)]
    codex: Option<PathBuf>,
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Success,
    Failed,
    Cancelled,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Run {
    id: String,
    agent: String,
    model: Option<String>,
    version: Option<String>,
    workload: Option<Workload>,
    outcome: Outcome,
    duration_ms: Option<u32>,
    first_token_ms: Option<u32>,
    first_chunk_ms: Option<u32>,
    retries: Option<u32>,
    tool_calls: Option<u32>,
    repeated_tools: Option<u32>,
    subagents: Option<u32>,
    peak_parallel: Option<u32>,
    approval_ms: Option<u32>,
    compactions: Option<u32>,
    input_tokens: Option<u32>,
    cached_input_tokens: Option<u32>,
    output_tokens: Option<u32>,
    context_tokens: Option<u32>,
    context_limit: Option<u32>,
}

impl Run {
    fn validate(&self) -> Result<()> {
        let exceeds = |a: Option<u32>, b: Option<u32>| a.zip(b).is_some_and(|(x, y)| x > y);
        if !(1..=256).contains(&self.id.len())
            || !self.id.bytes().all(|b| b.is_ascii_graphic())
            || !matches!(
                self.agent.as_str(),
                "claude" | "codex" | "agy" | "opencode" | "gemini" | "local"
            )
            || self
                .model
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 256)
            || self
                .version
                .as_ref()
                .is_some_and(|s| !provider::valid_version(s))
            || exceeds(self.first_token_ms, self.duration_ms)
            || exceeds(self.first_chunk_ms, self.duration_ms)
            || exceeds(self.approval_ms, self.duration_ms)
            || exceeds(self.repeated_tools, self.tool_calls)
            || exceeds(self.cached_input_tokens, self.input_tokens)
            || self.context_limit == Some(0)
            || exceeds(self.context_tokens, self.context_limit)
        {
            return Err("invalid execution".into());
        }
        Ok(())
    }
}

#[derive(Default)]
struct Observations {
    runs: BTreeMap<(String, String), Option<Run>>,
    duplicates: usize,
    unidentified: usize,
    partial_tail: bool,
}

impl Observations {
    fn observe(&mut self, run: Run) -> Result<()> {
        run.validate()?;
        match self.runs.entry((run.agent.clone(), run.id.clone())) {
            Entry::Vacant(e) => {
                e.insert(Some(run));
            }
            Entry::Occupied(mut e) => match e.get() {
                Some(old) if old == &run => self.duplicates += 1,
                Some(_) => {
                    e.insert(None);
                }
                None => {}
            },
        }
        if self.runs.len() > MAX_RUNS {
            return Err("too many turns".into());
        }
        Ok(())
    }

    fn codex(&mut self, path: &Path) -> Result<()> {
        let mut file = BufReader::new(reader::open(path)?);
        // Read only the original extent. An active writer cannot prolong the scan.
        let size = file.get_ref().metadata()?.len();
        if size > 256 * 1024 * 1024 {
            return Err("rollout too large".into());
        }
        let mut input = file.by_ref().take(size);
        let mut buf = Vec::new();
        while input.limit() > 0 {
            buf.clear();
            let n = input
                .by_ref()
                .take(MAX_LINE + 1)
                .read_until(b'\n', &mut buf)?;
            if n == 0 || n as u64 > MAX_LINE {
                return Err("short or oversized input".into());
            }
            if !buf.ends_with(b"\n") {
                self.partial_tail = true;
                break;
            }
            let row: Value = serde_json::from_slice(&buf)?;
            if row["type"] != "event_msg" {
                continue;
            }
            let p = &row["payload"];
            let outcome = match p["type"].as_str() {
                Some("turn_aborted") => Outcome::Cancelled,
                Some("task_complete" | "turn_complete") if p["error"].is_null() => Outcome::Success,
                Some("task_complete" | "turn_complete") => Outcome::Failed,
                _ => continue,
            };
            let Some(id) = p["turn_id"].as_str().filter(|s| !s.is_empty()) else {
                self.unidentified += 1;
                continue;
            };
            self.observe(Run {
                id: id.into(),
                agent: "codex".into(),
                model: None,
                version: None,
                workload: None,
                outcome,
                duration_ms: serde_json::from_value(p["duration_ms"].clone())?,
                first_token_ms: serde_json::from_value(p["time_to_first_token_ms"].clone())?,
                first_chunk_ms: None,
                retries: None,
                tool_calls: None,
                repeated_tools: None,
                subagents: None,
                peak_parallel: None,
                approval_ms: None,
                compactions: None,
                input_tokens: None,
                cached_input_tokens: None,
                output_tokens: None,
                context_tokens: None,
                context_limit: None,
            })?;
        }
        Ok(())
    }

    fn finish(self) -> Result<Value> {
        let conflicts = self.runs.values().filter(|v| v.is_none()).count();
        let mut groups = BTreeMap::<_, Vec<&Run>>::new();
        for row in self.runs.values().flatten() {
            let model = provider::Model::parse(row.model.as_deref()).name();
            let key = (
                row.agent.as_str(),
                model,
                row.version.as_deref(),
                row.workload,
            );
            groups.entry(key).or_default().push(row);
            if groups.len() > MAX_GROUPS {
                return Err("too many comparisons".into());
            }
        }
        let summaries: Vec<_> = groups
            .into_iter()
            .map(|((agent, model, version, workload), runs)| {
                let mut group = summary(&runs);
                group["agent"] = agent.into();
                group["model"] = model.into();
                group["version"] = json!(version);
                group["workload"] = json!(workload);
                group
            })
            .collect();
        Ok(
            json!({"groups":summaries,"duplicates":self.duplicates,"conflicts":conflicts,
            "unidentified":self.unidentified,"partial_tail":self.partial_tail}),
        )
    }
}

#[derive(Serialize)]
struct Distribution {
    samples: usize,
    sum: Option<u64>,
    p50: Option<u32>,
    p95: Option<u32>,
}

fn distribution(rows: &[&Run], get: fn(&Run) -> Option<u32>) -> Distribution {
    let mut values: Vec<_> = rows.iter().filter_map(|r| get(r)).collect();
    values.sort_unstable();
    let samples = values.len();
    let rank = |p: usize| {
        values
            .get((p * samples).div_ceil(100).saturating_sub(1))
            .copied()
    };
    Distribution {
        samples,
        sum: (samples != 0).then(|| values.iter().copied().map(u64::from).sum()),
        p50: rank(50),
        p95: rank(95),
    }
}

// Weight by measured time or capacity, never by the number of rows.
fn ratio(rows: &[&Run], scale: f64, pair: fn(&Run) -> Option<(u32, u32)>) -> Value {
    let mut samples = 0;
    let (mut numerator, mut denominator) = (0u64, 0u64);
    for (a, b) in rows.iter().filter_map(|r| pair(r)).filter(|(_, n)| *n > 0) {
        numerator += u64::from(a);
        denominator += u64::from(b);
        samples += 1;
    }
    let value = (denominator > 0).then(|| scale * numerator as f64 / denominator as f64);
    json!({"samples":samples,"value":value})
}

fn summary(rows: &[&Run]) -> Value {
    let count = |outcome| rows.iter().filter(|r| r.outcome == outcome).count();
    json!({
        "runs":rows.len(),"successful":count(Outcome::Success),
        "failed":count(Outcome::Failed),"cancelled":count(Outcome::Cancelled),
        "duration_ms":distribution(rows,|m|m.duration_ms),
        "first_token_ms":distribution(rows,|m|m.first_token_ms),
        "first_chunk_ms":distribution(rows,|m|m.first_chunk_ms),
        "approval_ms":distribution(rows,|m|m.approval_ms),
        "retries":distribution(rows,|m|m.retries),
        "tool_calls":distribution(rows,|m|m.tool_calls),
        "repeated_tools":distribution(rows,|m|m.repeated_tools),
        "subagents":distribution(rows,|m|m.subagents),
        "peak_parallel":distribution(rows,|m|m.peak_parallel),
        "compactions":distribution(rows,|m|m.compactions),
        "output_tokens_per_second":ratio(rows,1000.,|r|{
            (r.outcome==Outcome::Success).then_some(())?;
            r.output_tokens.zip(r.duration_ms)
        }),
        "cache_fraction":ratio(rows,1.,|r|r.cached_input_tokens.zip(r.input_tokens)),
        "context_fraction":ratio(rows,1.,|r|r.context_tokens.zip(r.context_limit)),
    })
}

impl Report {
    pub fn run(self) -> Result<()> {
        let mut data = Observations::default();
        if let Some(path) = self.samples {
            let text = access::private_text(&path, 4 * 1024 * 1024)?;
            for line in text.lines() {
                data.observe(serde_json::from_str(line)?)?;
            }
        } else if let Some(path) = self.codex {
            data.codex(&path)?;
        }
        cli::line(data.finish()?)?;
        Ok(())
    }
}
