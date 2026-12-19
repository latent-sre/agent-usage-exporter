//! Offline history. No path from these transactions to the live SDK instruments.
mod attribution;
mod changes;
mod demo;
mod intervals;
pub use changes::{Correct, Sync};
pub use demo::demo;
mod recovery;
pub use recovery::{Backup, Migrate, Retention};
mod report;
mod retire;
mod statement;
pub use retire::RetireSource;
mod store;
use crate::{
    Result,
    config::Inputs,
    provider::{Agent, Key, Model, key},
    reader::{self, Source},
    tokens::Tokens,
};
pub use report::{Api, Report};
use serde::{Deserialize, Serialize};
use sqlx::{AnyConnection, Connection};
use std::path::PathBuf;
use store::Applied;
pub use store::{Storage, Upgrade};

fn hex(k: Key) -> String {
    blake3::Hash::from_bytes(k).to_hex().to_string()
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
struct Fact {
    agent: Agent,
    model: Model,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<crate::provider::Service>,
    at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    interval_start: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    opencode_created_ms: Option<i64>,
    tokens: Tokens,
    parser: u16,
    // Keyed reference to the selected revision-one evidence at correction.
    // Older ledgers without this link cannot authorize late route changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route_basis: Option<String>,
    project: Option<String>,
    task: Option<String>,
    deleted: bool,
    span: Option<crate::tokens::Span>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workload: Option<crate::provider::Workload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retained: Option<Vec<crate::tokens::Span>>,
}

impl Fact {
    fn accounted(&self) -> Result<u64> {
        let t = &self.tokens;
        if t.classified()
            .into_iter()
            .filter_map(|(_, n)| n)
            .chain(t.unclassified)
            .chain(t.reported)
            .any(|n| n > u32::MAX.into())
        {
            return Err("invalid quantity".into());
        }
        let counted = t.accounted();
        let outside_total = if self.agent == Agent::Agy {
            t.cache_read.unwrap_or(0)
        } else {
            0
        };
        if t.reported.is_some_and(|n| n + outside_total != counted) {
            return Err("unbalanced event".into());
        }
        Ok(counted)
    }

    fn suppress(&mut self) {
        self.deleted = true;
        self.tokens = Tokens::default();
        self.project = None;
        self.task = None;
        self.model = Model::Unknown;
        self.provider = None;
        self.route_basis = None;
        self.opencode_created_ms = None;
    }
}

#[derive(clap::Args)]
pub struct Import {
    #[command(flatten)]
    storage: Storage,
    #[command(flatten)]
    inputs: Inputs,
    /// Read a snapshot of the selected OpenCode session database.
    #[arg(long)]
    opencode_db: Option<PathBuf>,
    /// Attribute observations from this UTC date or whole-second RFC 3339 instant.
    #[arg(long)]
    since: Option<String>,
    /// Exclude observations from this UTC date or whole-second RFC 3339 instant.
    #[arg(long)]
    until: Option<String>,
    /// Explicit recursive Claude roots, including nested agents.
    #[arg(long)]
    claude_root: Vec<PathBuf>,
    /// Repeat for Codex sessions and archives.
    #[arg(long)]
    codex_root: Vec<PathBuf>,
    /// Operator-assigned alias, stored as a private keyed reference.
    #[arg(long)]
    project: Option<String>,
    #[arg(long)]
    task: Option<String>,
}

use crate::watch::{Paths, walk};

// Keep only bounded reason totals. Historic checkpoints without this field
// are still readable and previous rows are marked as lacking detail.
#[derive(Clone, Copy, Serialize, Deserialize, Default)]
struct Exclusions {
    #[serde(default)]
    inherited: u64,
    #[serde(default)]
    unfinished: u64,
    invalid_schema: u64,
    oversize: u64,
    ambiguous_identity_or_total: u64,
    outside_attribution_window: u64,
    initial_snapshot: u64,
    duplicate_or_superseded: u64,
    conflicting_evidence: u64,
    non_usage: u64,
    accepted: u64,
}
impl Exclusions {
    fn add(&mut self, other: &Self) {
        self.inherited += other.inherited;
        self.unfinished += other.unfinished;
        self.invalid_schema += other.invalid_schema;
        self.oversize += other.oversize;
        self.ambiguous_identity_or_total += other.ambiguous_identity_or_total;
        self.outside_attribution_window += other.outside_attribution_window;
        self.initial_snapshot += other.initial_snapshot;
        self.duplicate_or_superseded += other.duplicate_or_superseded;
        self.conflicting_evidence += other.conflicting_evidence;
        self.non_usage += other.non_usage;
        self.accepted += other.accepted;
    }
    fn rows(&self) -> u64 {
        self.inherited
            + self.unfinished
            + self.invalid_schema
            + self.oversize
            + self.ambiguous_identity_or_total
            + self.outside_attribution_window
            + self.initial_snapshot
            + self.duplicate_or_superseded
            + self.conflicting_evidence
            + self.non_usage
            + self.accepted
    }
}
#[derive(Default, Clone, Copy, PartialEq, Serialize, Deserialize)]
enum ScanState {
    #[default]
    Unknown,
    Unread,
    Lost,
    Complete,
}

#[derive(Serialize, Deserialize)]
struct Checkpoint {
    #[serde(default)]
    scan_started: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    retired_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scan_bounds: Option<(i64, i64)>,
    // Subset of excluded rows whose full known interval is outside
    // this source's fixed attribution bounds.
    #[serde(default)]
    bounded_exclusions: u64,
    #[serde(default)]
    scan: ScanState,
    #[serde(flatten)]
    cursor: reader::Cursor,
    #[serde(default)]
    counts: Exclusions,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    prefixes: Vec<reader::Prefix>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unsettled: Option<Unsettled>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Unsettled {
    // Older ledgers cannot distinguish two starts in the same second.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    ids: std::collections::BTreeSet<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    starts: std::collections::BTreeMap<String, i64>,
    #[serde(default)]
    steps: std::collections::BTreeSet<(String, i64)>,
    incomplete: bool,
}

#[derive(Serialize, Default)]
struct Summary {
    inherited: u64,
    unfinished: u64,
    files: u64,
    rows: u64,
    accepted: u64,
    repeats: u64,
    baselines: u64,
    conflicts: u64,
    invalid: u64,
    ambiguous: u64,
    ignored: u64,
    outside_window: u64,
}

enum InputReader {
    Messages(crate::opencode::History, Key),
    Lines(Box<Source>),
}
impl InputReader {
    fn id(&self) -> Key {
        match self {
            Self::Messages(_, id) => *id,
            Self::Lines(source) => source.id(),
        }
    }
    fn resume(&mut self, cursor: reader::Cursor) {
        if let Self::Lines(source) = self {
            source.resume(cursor);
        }
    }
    async fn page(&mut self, secret: &Key) -> Result<(reader::Cursor, reader::Batch, bool)> {
        match self {
            Self::Messages(database, _) => {
                let (batch, done) = database.page(secret).await?;
                // Keep the legacy flattened checkpoint shape. A snapshot
                // has no durable offset and always reopens from row one.
                Ok((reader::Cursor::default(), batch, done))
            }
            Self::Lines(source) => Ok(tokio::task::block_in_place(|| {
                source.read(secret, reader::ReadMode::History)
            })?),
        }
    }
}

impl Import {
    fn paths(&self) -> Result<Paths> {
        let mut paths = self.inputs.clone().paths();
        let mut remaining = 100_000;
        for (agent, roots) in [
            (Agent::Claude, &self.claude_root),
            (Agent::Codex, &self.codex_root),
        ] {
            for root in roots {
                walk(agent, root, 0, &mut paths, &mut remaining)?
            }
        }
        if let Some(path) = &self.opencode_db {
            paths.push((Agent::Opencode, path.clone(), String::new()));
        }
        if paths.is_empty() {
            return Err("no source".into());
        }
        paths.sort_by(|a, b| a.1.cmp(&b.1));
        Ok(paths)
    }
    pub async fn run(self, scan: bool) -> Result<()> {
        let summary = self.execute(scan).await?;
        crate::cli::receipt(!scan, serde_json::to_string(&summary)?)?;
        Ok(())
    }
    async fn execute(&self, scan: bool) -> Result<Summary> {
        let (start, end, bounded) =
            attribution_bounds(self.since.as_deref(), self.until.as_deref())?;
        let paths = self.paths()?;
        let mut store = if scan {
            None
        } else {
            Some(self.storage.open(false).await?)
        };
        let mut summary = Summary::default();
        let mut ephemeral = [0; 32];
        getrandom::fill(&mut ephemeral).map_err(|_| "random")?;
        let secret = store.as_ref().map_or(ephemeral, |s| s.secret);
        let alias = |label: &[u8], value: &Option<String>| {
            value
                .as_ref()
                .map(|s| hex(key(&secret, &[label, s.as_bytes()])))
        };
        let project = alias(b"project", &self.project);
        let task = alias(b"task", &self.task);
        // Capture before opening a snapshot, never at the end of a long pass.
        let scan_started = Some(i64::try_from(crate::now())?);
        for (agent, path, scope) in paths {
            let mut source = if agent == Agent::Opencode {
                let (_, id) = reader::source_keys(agent, &path, &scope, &secret);
                InputReader::Messages(crate::opencode::History::open(&path).await?, id)
            } else {
                InputReader::Lines(Box::new(Source::new(agent, path, &scope, &secret)))
            };
            let host = store.as_ref().map_or("", |s| s.installation.as_str());
            let within = |id| within_bounds(&secret, id, start, end, bounded);
            let id = within(input_key(
                &secret,
                host,
                &self.storage.profile,
                &source.id(),
            ));
            let mut scan_state = ScanState::Unknown;
            let mut bounded_exclusions = 0u64;
            let mut counts = Exclusions::default();
            let mut prefixes = Vec::new();
            let mut unsettled = None;
            if let Some(db) = &mut store {
                let cursor: Option<String> = sqlx::query_scalar(
                    "SELECT checkpoint FROM aue_sources WHERE scope=$1 AND source=$2",
                )
                .bind(&db.scope)
                .bind(&id)
                .fetch_optional(&mut db.db)
                .await?;
                if let Some(c) = cursor {
                    let saved: Checkpoint = serde_json::from_str(&c)?;
                    scan_state = saved.scan;
                    bounded_exclusions = saved.bounded_exclusions;
                    counts = saved.counts;
                    prefixes = saved.prefixes;
                    unsettled = saved.unsettled.or_else(|| {
                        (counts.unfinished != 0).then(|| Unsettled {
                            incomplete: true,
                            ..Default::default()
                        })
                    });
                    source.resume(saved.cursor)
                }
            }
            summary.files += 1;
            loop {
                // Read the session watermark and publish the next one under the
                // same account lock. File copies can omit intermediate totals.
                let mut writer = match store.as_mut() {
                    Some(db) => Some(db.writer().await?),
                    None => None,
                };
                if let Some(w) = &mut writer
                    && let InputReader::Lines(source) = &mut source
                    && let Some(session) = source.context().session
                {
                    let saved: Option<String> = sqlx::query_scalar(
                        "SELECT totals FROM aue_streams WHERE scope=$1 AND session_id=$2",
                    )
                    .bind(w.scope)
                    .bind(within(session))
                    .fetch_optional(&mut *w.tx)
                    .await?;
                    if let Some(saved) = saved {
                        source
                            .context()
                            .resume_history(serde_json::from_str(&saved)?);
                    }
                }
                let (cursor, mut batch, done) = source.page(&secret).await?;
                let invalid = batch.invalid + batch.huge;
                // A missing source row is not evidence of settlement. Only
                // an identified completion or a matching ledger credit can
                // resolve an earlier observation. Never retain raw IDs.
                if !batch.pending_messages.is_empty() {
                    let pending = unsettled.get_or_insert_with(Unsettled::default);
                    for (id, at) in &batch.pending_messages {
                        let step = (hex(*id), *at);
                        if pending.steps.len() + pending.ids.len() < 512 {
                            pending.steps.insert(step);
                        } else if !pending.steps.contains(&step) {
                            pending.incomplete = true;
                        }
                    }
                }
                if let Some(pending) = &mut unsettled {
                    for (id, created) in &batch.completed_steps {
                        pending.steps.remove(&(hex(*id), *created));
                    }
                }
                let mut ambiguous: u64 = batch.exclusions.values().sum();
                let baselines = batch.baselines;
                summary.rows += batch.rows;
                summary.ambiguous += ambiguous;
                summary.invalid += invalid;
                summary.baselines += baselines;
                summary.repeats += batch.duplicates;
                let ignored = batch.rows.saturating_sub(
                    batch.usage.len() as u64 + ambiguous + invalid + baselines + batch.duplicates,
                );
                let non_usage = ignored
                    .checked_sub(batch.inherited)
                    .and_then(|n| n.checked_sub(batch.unfinished))
                    .ok_or("inconsistent exclusion counts")?;
                summary.ignored += non_usage;
                summary.inherited += batch.inherited;
                summary.unfinished += batch.unfinished;
                counts.inherited += batch.inherited;
                counts.unfinished += batch.unfinished;
                counts.non_usage += non_usage;
                counts.invalid_schema += batch.invalid;
                counts.oversize += batch.huge;
                counts.ambiguous_identity_or_total += ambiguous;
                counts.initial_snapshot += batch.baselines;
                if bounded {
                    let before = batch.usage.len();
                    batch.usage.retain(|(u, _)| {
                        u.time.is_some_and(|t| {
                            let first = match agent {
                                Agent::Codex | Agent::Opencode => u.interval_start,
                                _ => Some(t),
                            };
                            if first.is_some_and(|a| a <= t && (t < start || a >= end)) {
                                bounded_exclusions += 1;
                            }
                            (start..end).contains(&t)
                                && (agent != Agent::Codex
                                    || u.interval_start.is_some_and(|a| a >= start && a <= t))
                        })
                    });
                    let held = (before - batch.usage.len()) as u64;
                    summary.outside_window += held;
                    counts.outside_attribution_window += held;
                    ambiguous += held;
                }
                // Persist a tail even if this pass saw no complete rows.
                // Replacement or truncation cannot prove that an earlier
                // pending JSONL observation was consumed by the new file.
                let next = if scan_state == ScanState::Lost
                    || (scan_state == ScanState::Unread
                        && agent != Agent::Opencode
                        && (batch.new_generation || (batch.rows == 0 && done && !batch.unread)))
                {
                    ScanState::Lost
                } else if !done || batch.unread {
                    ScanState::Unread
                } else {
                    ScanState::Complete
                };
                // A complete empty scan still proves how recently this
                // source was examined, including a genuinely empty file.
                if let Some(mut writer) = writer {
                    if let (Some(session), Some(totals)) =
                        (cursor.context.session, cursor.context.history_checkpoint())
                    {
                        sqlx::query("INSERT INTO aue_streams VALUES($1,$2,$3) ON CONFLICT(scope,session_id) DO UPDATE SET totals=excluded.totals")
                            .bind(writer.scope).bind(within(session)).bind(serde_json::to_string(&totals)?).execute(&mut *writer.tx).await?;
                    }
                    let mut repeats = batch.duplicates;
                    for (u, _) in batch.usage {
                        // Earlier files can split or combine intervals already
                        // credited from another copy. Keep the original intact.
                        if let Some(span) = u.span.as_deref().filter(|s| s.recovered) {
                            match intervals::coverage(&mut writer.tx, writer.scope, span, &u.tokens)
                                .await?
                            {
                                intervals::Coverage::Compare => {}
                                intervals::Coverage::Reserved => {
                                    repeats += 1;
                                    summary.repeats += 1;
                                    continue;
                                }
                                intervals::Coverage::Conflict => {
                                    summary.conflicts += 1;
                                    counts.conflicting_evidence += 1;
                                    ambiguous += 1;
                                    continue;
                                }
                            }
                        }
                        let fact = Fact {
                            agent,
                            model: u.model,
                            provider: u.provider,
                            at: u.time,
                            interval_start: u.interval_start,
                            opencode_created_ms: batch.completed_steps.get(&u.id).copied(),
                            tokens: u.tokens,
                            parser: 1,
                            route_basis: None,
                            project: project.clone(),
                            task: task.clone(),
                            deleted: false,
                            span: u.span.map(|s| *s),
                            workload: u.workload,
                            retained: None,
                        };
                        match writer.apply(&hex(u.id), 1, &fact).await? {
                            Applied::New => {
                                summary.accepted += 1;
                                counts.accepted += 1
                            }
                            Applied::Conflict => {
                                summary.conflicts += 1;
                                counts.conflicting_evidence += 1
                            }
                            _ => {
                                repeats += 1;
                                summary.repeats += 1;
                            }
                        }
                    }
                    counts.duplicate_or_superseded += repeats;
                    // Normal files have one session. Bound rotations and
                    // leave older or excess baselines explicitly unverified.
                    prefixes.extend(
                        batch
                            .prefixes
                            .into_iter()
                            .take(16usize.saturating_sub(prefixes.len())),
                    );
                    scan_state = next;
                    let checkpoint = Checkpoint {
                        scan_started,
                        // A resumed source is active again, even on an idle pass.
                        retired_at: None,
                        scan_bounds: bounded.then_some((start, end)),
                        bounded_exclusions,
                        scan: scan_state,
                        prefixes: prefixes.clone(),
                        unsettled: unsettled.clone(),
                        cursor: cursor.clone(),
                        counts,
                    };
                    let encoded = serde_json::to_string(&checkpoint)?;
                    sqlx::query("INSERT INTO aue_sources VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9)
                        ON CONFLICT(scope,source) DO UPDATE SET checkpoint=excluded.checkpoint,
                        scanned=aue_sources.scanned+excluded.scanned,invalid=aue_sources.invalid+excluded.invalid,
                        ambiguous=aue_sources.ambiguous+excluded.ambiguous,repeats=aue_sources.repeats+excluded.repeats,
                        baselines=aue_sources.baselines+excluded.baselines,updated=excluded.updated")
                        .bind(writer.scope).bind(&id).bind(encoded)
                        .bind(batch.rows as i64).bind(invalid as i64).bind(ambiguous as i64)
                        .bind(repeats as i64).bind(baselines as i64).bind(crate::now() as i64).execute(&mut *writer.tx).await?;
                    writer.commit().await?;
                } else {
                    summary.accepted += batch.usage.len() as u64;
                }
                source.resume(cursor);
                if done {
                    break;
                }
            }
        }
        if let Some(store) = store {
            // Keep the directory locked until the SQLite worker has exited.
            store.db.close().await?;
        }
        Ok(summary)
    }
}

fn attribution_bounds(since: Option<&str>, until: Option<&str>) -> Result<(i64, i64, bool)> {
    let bound = |s: &str| -> Result<i64> {
        if s.len() == 10 {
            return Ok(s
                .parse::<jiff::civil::Date>()?
                .at(0, 0, 0, 0)
                .in_tz("UTC")?
                .timestamp()
                .as_second());
        }
        let instant = s.parse::<jiff::Timestamp>()?;
        if instant.subsec_nanosecond() != 0 {
            return Err("attribution bounds require whole seconds".into());
        }
        Ok(instant.as_second())
    };
    let start = since.map(bound).transpose()?.unwrap_or(i64::MIN);
    let end = until.map(bound).transpose()?.unwrap_or(i64::MAX);
    if start >= end {
        return Err("invalid attribution period".into());
    }
    let bounded = since.is_some() || until.is_some();

    Ok((start, end, bounded))
}

fn within_bounds(secret: &Key, id: Key, start: i64, end: i64, bounded: bool) -> String {
    if bounded {
        hex(key(
            secret,
            &[
                b"attribution",
                &id,
                &start.to_le_bytes(),
                &end.to_le_bytes(),
            ],
        ))
    } else {
        hex(id)
    }
}

fn input_key(secret: &Key, host: &str, profile: &str, source: &Key) -> Key {
    key(
        secret,
        &[b"file", host.as_bytes(), profile.as_bytes(), source],
    )
}
