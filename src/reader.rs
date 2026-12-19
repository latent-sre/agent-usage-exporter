//! Append-only JSONL. Commit the cursor and request identities before publishing.
mod recovery;
use crate::{
    Result,
    metrics::{Activity, Metrics},
    provider::{Agent, Context, Exclusion, Failure, Key, Record, Usage, key},
    quota,
    state::State,
};
pub(crate) use recovery::Credit;
use rustix::fs::{CWD, Mode, OFlags, openat};
use serde::{Deserialize, Serialize};
use sqlx::Connection;
use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom},
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const LIMIT: usize = 1024 * 1024;
const BATCH: usize = 512;
// A short-row batch can end far before the byte limit. Bound read-ahead to
// one 16 KiB trial record, and discard the buffer at the end of each pass.
const READ_AHEAD: usize = 16 * 1024;

pub fn open(path: &Path) -> io::Result<File> {
    let file = walk(path, OFlags::RDONLY)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}
pub fn directory(path: &Path) -> io::Result<File> {
    walk(path, OFlags::RDONLY | OFlags::DIRECTORY)
}
// Do not open and close a second data descriptor for a database while
// SQLite holds process-wide POSIX locks. O_PATH only references the name.
pub(crate) fn metadata(path: &Path) -> io::Result<std::fs::Metadata> {
    let meta = walk(path, OFlags::PATH)?.metadata()?;
    if !meta.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(meta)
}
fn walk(path: &Path, access: OFlags) -> io::Result<File> {
    let mut parts = path.components().peekable();
    let mut dir = None;
    while let Some(part) = parts.next() {
        if part == Component::ParentDir {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let flags = if parts.peek().is_some() {
            // Traverse a search-only parent without listing it. DIRECTORY
            // rejects a symlink descriptor even with PATH and NOFOLLOW.
            OFlags::PATH | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY
        } else {
            access | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK
        };
        let fd = match dir {
            None => openat(CWD, part.as_os_str(), flags, Mode::empty())?,
            Some(parent) => openat(parent, part.as_os_str(), flags, Mode::empty())?,
        };
        dir = Some(fd);
    }
    Ok(File::from(dir.ok_or(io::ErrorKind::InvalidInput)?))
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct Cursor {
    device: u64,
    inode: u64,
    offset: u64,
    guard: Key,
    skip: bool,
    // Older cursors that stopped mid-row conservatively report an oversize error.
    #[serde(default)]
    skip_content: bool,
    // No recovery before the original baseline is drained. Legacy and
    // offline cursors intentionally have no such evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recover_after: Option<(i64, u32)>,
    pub(crate) context: Context,
}

impl Cursor {
    /// Database snapshots have no durable file position. For JSONL, include
    /// lifetime row counts so that a matching tail cannot hide a rotation.
    pub(crate) fn history_boundary(&self, scanned: i64) -> Option<(u64, &Key, i64)> {
        (self.device != 0 || self.inode != 0).then_some((self.offset, &self.guard, scanned))
    }
}

/// Native OTLP can own live token credit while file diagnostics stay active.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileRole {
    Writer,
    Diagnostics,
}

#[derive(Clone, Copy)]
pub(crate) enum ReadMode {
    History,
    Live { quota: bool },
}

// A watched file's existing prefix has different eligibility for live
// tokens and quota health. Reopened files may have an older checkpoint.
#[derive(Clone, Copy, PartialEq)]
enum Watch {
    Initial,
    New,
    Reopened,
}

struct ReadWindow {
    boundary: u64,
    live_cutoff: Option<i64>,
    quota_enabled: bool,
}

pub struct Source {
    agent: Agent,
    path: PathBuf,
    id: Key,
    scope: Option<Key>,
    cursor: Cursor,
    baseline: Option<u64>,
    pending: Option<recovery::Boundary>,
    started: time::OffsetDateTime,
    watched: Option<Watch>,
    quota_order: quota::FileOrder,
    next_poll: Option<std::time::Instant>,
    token_valid: bool,
    partial: Option<(u64, u64, u64, i64, i64)>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Prefix {
    pub session: Key,
    pub at: Option<i64>,
    pub total: Option<u64>,
    // A copy may prove a non-additive baseline using the same endpoint
    // identity and explicit zero starts for both input and output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint: Option<Key>,
}

// Keep one status per source row. A rejected slot fails its row, while
// a newer eligible observation can restore health in the very same read.
struct QuotaRow {
    readings: std::result::Result<Vec<quota::Reading>, &'static str>,
    historical: bool,
}

#[derive(Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Generation, session, token observation and partial-tail flags are independent"
)]
pub(crate) struct Batch {
    pub(crate) inherited: u64,
    pub(crate) unfinished: u64,
    // Exact OpenCode step creation times in milliseconds. Whole-second
    // event dates alone cannot identify an assistant ID reused in a retry.
    pub(crate) pending_messages: Vec<(Key, i64)>,
    pub(crate) rows: u64,
    pub(crate) invalid: u64,
    pub(crate) huge: u64,
    pub(crate) exclusions: std::collections::BTreeMap<Exclusion, u64>,
    pub(crate) duplicates: u64,
    pub(crate) usage: Vec<(Usage, Credit)>,
    // A reused OpenCode message ID can refer to a different step.
    pub(crate) completed_steps: std::collections::BTreeMap<Key, i64>,
    pub(crate) new_session: bool,
    pub(crate) activity: Vec<(Activity, Key, bool)>,
    pub(crate) version: Option<String>,
    quotas: Vec<QuotaRow>,
    pub(crate) new_generation: bool,
    pub(crate) unread: bool,
    pub(crate) token_seen: bool,
    pub(crate) baselines: u64,
    pub(crate) prefixes: Vec<Prefix>,
}

fn guard(file: &mut File, offset: u64, secret: &Key) -> io::Result<Key> {
    let len = offset.min(256);
    let mut buf = [0; 256];
    file.seek(SeekFrom::Start(offset - len))?;
    file.read_exact(&mut buf[..len as usize])?;
    Ok(key(secret, &[&buf[..len as usize]]))
}
#[derive(PartialEq)]
pub(crate) enum Reservation {
    New,
    Duplicate,
    Conflict,
}

impl Batch {
    pub(crate) async fn reserve(
        &mut self,
        db: &mut sqlx::SqliteConnection,
        id: Key,
        evidence: Key,
    ) -> Result<Reservation> {
        let insert = sqlx::query("INSERT INTO seen VALUES(?,?) ON CONFLICT(id) DO NOTHING")
            .bind(id.to_vec())
            .bind(evidence.to_vec())
            .execute(&mut *db)
            .await?;
        if insert.rows_affected() != 0 {
            return Ok(Reservation::New);
        }
        let old: Vec<u8> = sqlx::query_scalar("SELECT evidence FROM seen WHERE id=?")
            .bind(id.to_vec())
            .fetch_one(db)
            .await?;
        if old == evidence {
            self.duplicates += 1;
            Ok(Reservation::Duplicate)
        } else {
            *self
                .exclusions
                .entry(Exclusion::ConflictingEvidence)
                .or_default() += 1;
            Ok(Reservation::Conflict)
        }
    }
}

pub(crate) fn source_keys(agent: Agent, path: &Path, scope: &str, secret: &Key) -> (Key, Key) {
    let scope = key(secret, &[agent.name().as_bytes(), scope.as_bytes()]);
    (
        scope,
        key(secret, &[&scope, path.as_os_str().as_encoded_bytes()]),
    )
}

impl Source {
    pub fn new(agent: Agent, path: PathBuf, scope: &str, secret: &Key) -> Self {
        let headless = agent == Agent::Agy && scope.is_empty();
        let (scope, id) = source_keys(agent, &path, scope, secret);
        Self {
            agent,
            path,
            id,
            scope: (!headless).then_some(scope),
            cursor: Cursor::default(),
            baseline: None,
            pending: None,
            started: time::OffsetDateTime::now_utc(),
            watched: None,
            quota_order: quota::FileOrder::default(),
            next_poll: None,
            partial: None,
            token_valid: true,
        }
    }
    pub fn watch(&mut self, started: Option<time::OffsetDateTime>) {
        self.watched = Some(if let Some(start) = started {
            self.started = start;
            if self.tracked() {
                Watch::Reopened
            } else {
                Watch::New
            }
        } else {
            Watch::Initial
        });
    }
    pub fn id(&self) -> Key {
        self.id
    }
    pub fn context(&mut self) -> &mut Context {
        &mut self.cursor.context
    }
    pub fn resume(&mut self, cursor: Cursor) {
        if let Some(boundary) = self.pending.take() {
            self.baseline = Some(boundary.end);
        }
        self.cursor = cursor;
    }
    pub async fn load(agent: Agent, path: PathBuf, scope: &str, state: &mut State) -> Result<Self> {
        let mut input = Self::new(agent, path, scope, &state.secret);
        let mut cursor: Cursor =
            sqlx::query_scalar::<_, String>("SELECT cursor FROM cursors WHERE source=?")
                .bind(input.id.to_vec())
                .fetch_optional(&mut state.db)
                .await?
                .map(|data| serde_json::from_str(&data))
                .transpose()?
                .unwrap_or_default();
        // Import an existing v1 cursor on the first start with session checkpoints.
        if let Some(session) = cursor.context.session {
            let saved: Option<String> = sqlx::query_scalar("SELECT totals FROM streams WHERE id=?")
                .bind(session.to_vec())
                .fetch_optional(&mut state.db)
                .await?;
            if let Some(data) = saved {
                cursor.context.previous = Some(serde_json::from_str(&data)?);
            } else if let Some(total) = cursor.context.previous {
                sqlx::query("INSERT INTO streams VALUES(?,?)")
                    .bind(session.to_vec())
                    .bind(serde_json::to_string(&total)?)
                    .execute(&mut state.db)
                    .await?;
            }
        }
        input.resume(cursor);
        Ok(input)
    }
    pub fn valid(&self) -> bool {
        self.token_valid
    }
    pub fn tracked(&self) -> bool {
        self.cursor.inode != 0
    }
    pub fn version(&self) -> Option<&str> {
        self.cursor
            .context
            .version
            .as_deref()
            .filter(|s| crate::provider::valid_version(s))
    }
    pub fn agent(&self) -> Agent {
        self.agent
    }
    fn start_generation(
        &mut self,
        file: &mut File,
        m: &std::fs::Metadata,
        secret: &Key,
        mode: ReadMode,
    ) -> Result<Cursor> {
        let cursor = Cursor {
            device: m.dev(),
            inode: m.ino(),
            guard: key(secret, &[b""]),
            ..Cursor::default()
        };
        if self.tracked() && self.watched.is_some() {
            self.watched = Some(Watch::Reopened);
        }
        if matches!(mode, ReadMode::Live { .. }) {
            self.stage_boundary(file, m, secret)?;
        } else {
            self.baseline = Some(m.len());
        }
        Ok(cursor)
    }

    // A new file generation is a coverage boundary. Never assume a replacement
    // contains only fresh records, even if its length exceeds the previous one.
    pub(crate) fn read(&mut self, secret: &Key, mode: ReadMode) -> Result<(Cursor, Batch, bool)> {
        let (live_cutoff, quota_enabled) = match mode {
            ReadMode::History => (None, false),
            ReadMode::Live { quota } => {
                (Some(i64::try_from(crate::now())?.saturating_add(60)), quota)
            }
        };
        let mut file = open(&self.path)?;
        let m = file.metadata()?;
        let mut c = self.cursor.clone();
        // An unfinished row may be large. Revisit only when the file changes.
        let stamp = (m.dev(), m.ino(), m.len(), m.mtime(), m.mtime_nsec());
        if self.partial == Some(stamp) {
            return Ok((
                c,
                Batch {
                    unread: true,
                    ..Batch::default()
                },
                true,
            ));
        }
        self.partial = None;
        let mut batch = Batch::default();
        if c.device != m.dev()
            || c.inode != m.ino()
            || c.offset > m.len()
            || guard(&mut file, c.offset, secret)? != c.guard
        {
            batch.new_generation = true;
            c = self.start_generation(&mut file, &m, secret, mode)?;
            // A copy can appear between batches while another source is
            // resuming. Test only the previous committed boundary here.
            if self.resuming() {
                return Ok((c, batch, false));
            }
        } else {
            self.pending = None;
            self.baseline.get_or_insert(m.len());
        }
        let window = ReadWindow {
            boundary: self.boundary().ok_or("missing file boundary")?,
            live_cutoff,
            quota_enabled,
        };
        let len = usize::try_from((m.len() - c.offset).min((LIMIT + 1) as u64))?;
        if len == 0 {
            batch.unread = c.skip;
            return Ok((c, batch, true));
        }
        file.seek(SeekFrom::Start(c.offset))?;
        let mut input = BufReader::with_capacity(len.min(READ_AHEAD), (&mut file).take(len as u64));
        let mut buffer = Vec::new();
        let mut consumed = 0;
        for _ in 0..BATCH {
            if consumed == len {
                break;
            }
            buffer.clear();
            input.read_until(b'\n', &mut buffer)?;
            let line = buffer.as_slice();
            let complete = line.ends_with(b"\n");
            if !complete && consumed + line.len() != len {
                // The file shrank during this pass. Retry from the committed cursor.
                return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
            }
            if !complete && !c.skip && line.len() <= LIMIT {
                if consumed == 0 && !batch.new_generation {
                    self.partial = Some(stamp);
                }
                break;
            }
            // A newly discovered file can contain a complete fresh turn.
            // Its existing quota prefix may also contain historical copies.
            let prefix = c.offset < window.boundary;
            c.offset += line.len() as u64;
            consumed += line.len();
            if !c.skip && line.len() > LIMIT {
                c.skip_content = c.context.oversized_content(self.agent, line);
            }
            if !complete {
                c.skip = true;
                break;
            }
            batch.rows += 1;
            if c.skip || line.len() > LIMIT {
                c.skip = false;
                if !std::mem::take(&mut c.skip_content) {
                    // A skipped envelope can hide an intervening session header.
                    c.context.cancel_pending_root();
                    batch.huge += 1;
                }
                continue;
            }
            self.decode_line(&mut c, &mut batch, secret, line, prefix, &window);
            if batch.new_session {
                break;
            }
        }
        if consumed > 0 {
            c.guard = guard(&mut file, c.offset, secret)?;
        }
        // A poll may be caught up while a final row is missing its newline.
        // History needs the stronger condition for financial comparisons.
        batch.unread = c.skip || c.offset < m.len();
        let caught_up = c.offset == m.len()
            || (!batch.new_session && len <= LIMIT && batch.rows < BATCH as u64);
        Ok((c, batch, caught_up))
    }

    fn decode_line(
        &self,
        c: &mut Cursor,
        batch: &mut Batch,
        secret: &Key,
        line: &[u8],
        prefix: bool,
        window: &ReadWindow,
    ) {
        let eligible = |time: Option<i64>| {
            if prefix && self.watched != Some(Watch::New) {
                return false;
            }
            let Some(t) = time else {
                return self.watched.is_none();
            };
            if window.live_cutoff.is_some_and(|limit| t > limit) {
                return false;
            }
            // Re-read fractional seconds only within the startup second.
            let start = self.started.unix_timestamp();
            t > start
                || t == start
                    && crate::provider::observed(line).is_some_and(|stamp| stamp > self.started)
        };
        if window.quota_enabled && self.agent == Agent::Codex && quota::present(line, &c.context) {
            batch.quotas.push(QuotaRow {
                readings: quota::decode(line),
                historical: self.watched.is_some() && prefix,
            });
        }
        match c.context.parse(
            self.agent,
            secret,
            self.scope.as_ref(),
            line,
            window.live_cutoff,
        ) {
            Ok(Record::Ignore) => {}
            Ok(Record::Turn { id, time }) => {
                batch.activity.push((Activity::Turn, id, eligible(time)));
            }
            Ok(Record::Baseline) => {
                batch.token_seen = true;
                batch.baselines += 1;
                if window.live_cutoff.is_none()
                    && let (Some(session), Some(base)) = (c.context.session, c.context.previous)
                {
                    batch.prefixes.push(Prefix {
                        session,
                        at: base.observed,
                        total: base.last.initial_total(),
                        endpoint: base
                            .last
                            .initial_total()
                            .is_none()
                            .then(|| base.last.identity(secret, &session)),
                    });
                }
            }
            Ok(Record::SessionStart {
                time,
                start,
                version,
            }) => {
                if let Some(id) = start {
                    batch.activity.push((Activity::Session, id, eligible(time)));
                }
                batch.version = version;
                // Resume the session before decoding any running totals.
                batch.new_session = true;
            }
            Err(Failure::Invalid) => batch.invalid += 1,
            Ok(Record::Repeat) => batch.duplicates += 1,
            Err(Failure::Excluded(reason)) => *batch.exclusions.entry(reason).or_default() += 1,
            Ok(Record::Usage(u)) => {
                batch.token_seen = true;
                let credit = if eligible(u.time) {
                    Credit::Live
                } else if c.offset <= window.boundary {
                    self.recovery_credit(c.recover_after, line)
                } else {
                    Credit::Baseline
                };
                batch.usage.push((u, credit));
            }
        }
    }

    fn publish_quota(&mut self, metrics: &Metrics, rows: Vec<QuotaRow>) {
        let Some(quota) = &metrics.quota else { return };
        let mut check = None;
        let mut observed = false;
        for QuotaRow {
            readings,
            historical,
        } in rows
        {
            let mut valid = None;
            match readings {
                Err(reason) => {
                    metrics.quota_rejected(self.agent, reason);
                    valid = Some(false);
                }
                Ok(values) => {
                    for reading in values {
                        let update = if self.watched.is_some() {
                            self.quota_order.update(quota, reading, historical)
                        } else {
                            quota.update(reading, false)
                        };
                        match update {
                            quota::Update::Accepted => {
                                observed = true;
                                valid.get_or_insert(true);
                            }
                            quota::Update::Ignored => {}
                            quota::Update::Rejected => {
                                metrics.quota_rejected(self.agent, "out_of_order");
                                valid = Some(false);
                            }
                        }
                    }
                }
            }
            // Prefixes discovered after startup can refresh readings, but
            // they cannot break or repair the last live validation.
            if !historical || self.watched == Some(Watch::Initial) {
                check = valid.or(check);
            }
        }
        if let Some(valid) = check {
            metrics.quota_check(valid);
        }
        if observed {
            metrics.supported(self.agent, "quota");
        }
    }

    /// Return only the activity and token credits that survived commit.
    async fn commit_page(
        &self,
        state: &mut State,
        c: &mut Cursor,
        batch: &mut Batch,
        role: FileRole,
    ) -> Result<(Vec<Activity>, Vec<(Usage, Credit)>)> {
        let mut tx = state.db.begin().await?;
        if let Some(session) = c.context.session {
            if batch.new_session {
                let saved: Option<String> =
                    sqlx::query_scalar("SELECT totals FROM streams WHERE id=?")
                        .bind(session.to_vec())
                        .fetch_optional(&mut *tx)
                        .await?;
                c.context.previous = saved.map(|s| serde_json::from_str(&s)).transpose()?;
            } else if let Some(total) = c.context.previous {
                sqlx::query("INSERT OR REPLACE INTO streams VALUES(?,?)")
                    .bind(session.to_vec())
                    .bind(serde_json::to_string(&total)?)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        let mut accepted = Vec::new();
        let mut activity = Vec::new();
        for (kind, id, live) in std::mem::take(&mut batch.activity) {
            let result = sqlx::query("INSERT INTO seen VALUES(?,?) ON CONFLICT(id) DO NOTHING")
                .bind(id.to_vec())
                .bind(Vec::<u8>::new())
                .execute(&mut *tx)
                .await?;
            if result.rows_affected() == 0 {
                batch.duplicates += 1;
            } else if live {
                activity.push(kind);
            }
        }
        for (usage, live) in std::mem::take(&mut batch.usage) {
            let evidence = usage.tokens.evidence(&state.secret, usage.model.name());
            if batch.reserve(&mut tx, usage.id, evidence).await? == Reservation::New
                && role == FileRole::Writer
            {
                accepted.push((usage, live));
            }
        }
        sqlx::query("INSERT OR REPLACE INTO cursors VALUES(?,?)")
            .bind(self.id.to_vec())
            .bind(serde_json::to_string(c)?)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok((activity, accepted))
    }

    pub async fn poll(
        &mut self,
        state: &mut State,
        metrics: &Metrics,
        role: FileRole,
    ) -> Result<bool> {
        if self
            .next_poll
            .is_some_and(|t| std::time::Instant::now() < t)
        {
            return Ok(true);
        }
        self.next_poll = None;
        // Session copies can advance the same watermark. Only look it up
        // before decoding new bytes, never for an unchanged idle file.
        if self.watched.is_some()
            && self.baseline.is_some()
            && self.cursor.context.session.is_some()
        {
            let mut file = open(&self.path)?;
            let m = file.metadata()?;
            let c = &self.cursor;
            if m.dev() == c.device
                && m.ino() == c.inode
                && m.len() == c.offset
                && guard(&mut file, c.offset, &state.secret)? == c.guard
            {
                self.next_poll =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
                return Ok(true);
            }
        }
        if self.watched.is_some()
            && let Some(session) = self.cursor.context.session
        {
            let saved: Option<String> = sqlx::query_scalar("SELECT totals FROM streams WHERE id=?")
                .bind(session.to_vec())
                .fetch_optional(&mut state.db)
                .await?;
            if let Some(saved) = saved {
                self.cursor.context.previous = Some(serde_json::from_str(&saved)?);
            }
        }
        let read_at = recovery::instant(time::OffsetDateTime::now_utc());
        let (mut c, mut batch, ready) = tokio::task::block_in_place(|| {
            self.read(
                &state.secret,
                ReadMode::Live {
                    quota: metrics
                        .quota
                        .as_ref()
                        .is_some_and(|q| q.enabled(Agent::Codex)),
                },
            )
        })?;
        let unchanged = c.offset == self.cursor.offset
            && c.inode == self.cursor.inode
            && c.device == self.cursor.device
            && c.guard == self.cursor.guard;
        if role == FileRole::Diagnostics {
            c.recover_after = None;
        } else if ready
            && self.boundary().is_some_and(|end| c.offset >= end)
            && (!unchanged || c.recover_after.is_none())
        {
            c.recover_after = Some(read_at);
        }
        if unchanged && c.recover_after == self.cursor.recover_after {
            if self.watched.is_some() && ready {
                self.next_poll =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(500));
            }
            return Ok(ready);
        }
        let (activity, accepted) = self.commit_page(state, &mut c, &mut batch, role).await?;
        self.resume(c);
        if batch.new_generation {
            self.quota_order = quota::FileOrder::default();
        }
        if batch.invalid > 0 || batch.huge > 0 {
            self.token_valid = false;
        } else if batch.token_seen {
            self.token_valid = true;
        }
        if batch.token_seen {
            metrics.supported(self.agent, "tokens");
        }
        for kind in activity {
            metrics.activity(self.agent, kind);
        }
        if let Some(version) = batch.version {
            metrics.version(self.agent, &version);
        }
        self.publish_quota(metrics, batch.quotas);
        metrics.scan(
            self.agent,
            batch.rows,
            batch.invalid,
            batch.huge,
            batch.duplicates,
            &batch.exclusions,
        );
        for (u, credit) in accepted {
            metrics.usage(self.agent, &u, credit);
        }
        Ok(ready)
    }
}

#[test]
fn watched_and_explicit_sources_check_fractional_startup_boundary() {
    use std::fmt::Write;
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("log");
    let mut rows = String::new();
    for (id, suffix) in ["", ".100", ".500", ".900"].into_iter().enumerate() {
        writeln!(rows, r#"{{"type":"assistant","requestId":"{id}","timestamp":"2026-03-08T00:00:00{suffix}Z","message":{{"id":"m","usage":{{"output_tokens":80}}}}}}"#).unwrap();
    }
    let secret = [0; 32];
    let start = OffsetDateTime::parse("2026-03-08T00:00:00.500Z", &Rfc3339).unwrap();
    let mode = || ReadMode::Live { quota: false };
    for watched in [true, false] {
        let mut source = Source::new(Agent::Claude, path.clone(), "", &secret);
        if watched {
            source.watch(Some(start));
        } else {
            // An explicit file must be baselined before the append.
            std::fs::write(&path, "").unwrap();
            source.started = start;
            let (cursor, _, _) = source.read(&secret, mode()).unwrap();
            source.resume(cursor);
        }
        std::fs::write(&path, &rows).unwrap();
        let (_, batch, _) = source.read(&secret, mode()).unwrap();
        let credited: Vec<_> = batch
            .usage
            .iter()
            .map(|(_, credit)| *credit == Credit::Live)
            .collect();
        assert_eq!(credited, [false, false, false, true], "watched={watched}");
    }
}
