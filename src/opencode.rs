//! Read only the settled token counts of `OpenCode` `session_message` rows.
//! SQLite rowids locate new work, never establish identity or ownership.
use crate::{
    Result,
    metrics::Metrics,
    provider::{Agent, Exclusion, Key, Model, Service, Usage, key},
    reader::{self, Batch, Credit, Reservation},
    state::State,
    tokens::Tokens,
};
use sqlx::{
    Connection, Row, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteRow},
};
use std::{
    collections::BTreeSet,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    time::Duration,
};

const AGENT: Agent = Agent::Opencode;
const PAGE: usize = 128;
const LIMIT: usize = 512;

// Keep the token projection in SQLite. No session name, path, message contents,
// tools, or credentials pass into a Rust row. Never use SELECT * on this source.
const PAGE_SQL: &str = r"
WITH fresh AS (
  SELECT rowid AS rid FROM session_message
  WHERE rowid > ? AND rowid <= ? AND type='assistant'
  ORDER BY rowid LIMIT ?
)
SELECT m.rowid AS rid, m.time_created AS created,
       CASE WHEN typeof(m.id)='text' AND length(CAST(m.id AS blob)) BETWEEN 1 AND 512 THEN m.id END AS id,
       CASE
         WHEN s.id IS NULL OR typeof(m.time_created)!='integer' OR typeof(s.time_created)!='integer' THEN NULL
         WHEN s.fork_session_id IS NOT NULL AND m.time_created < s.time_created THEN 'inherited'
         WHEN typeof(m.data)!='text' THEN NULL
         WHEN length(CAST(m.data AS blob)) > 1048576 THEN 'large'
         WHEN NOT json_valid(m.data) THEN NULL
         WHEN COALESCE(json_type(m.data,'$.time.completed'),'null')='null' THEN 'pending'
         -- A restarted step can retain its previous completion. Compare
         -- milliseconds before either reader reserves the message ID.
         WHEN json_type(m.data,'$.time.completed')='integer'
           AND (m.data ->> '$.time.completed') > 0
           AND (m.data ->> '$.time.completed') < m.time_created THEN 'stale'
         WHEN length(m.data -> '$.model.id') > 256 OR length(m.data -> '$.model.providerID') > 128 THEN NULL
         WHEN json_type(m.data,'$.time.completed') IS NOT 'integer'
           OR json_type(m.data,'$.tokens.input') IS NOT 'integer'
           OR json_type(m.data,'$.tokens.output') IS NOT 'integer'
           OR json_type(m.data,'$.tokens.reasoning') IS NOT 'integer'
           OR json_type(m.data,'$.tokens.cache.read') IS NOT 'integer'
           OR json_type(m.data,'$.tokens.cache.write') IS NOT 'integer' THEN NULL
         ELSE json_array(m.data -> '$.time.completed',m.data -> '$.model.providerID',m.data -> '$.model.id',
             m.data -> '$.tokens.input',m.data -> '$.tokens.output',m.data -> '$.tokens.reasoning',
             m.data -> '$.tokens.cache.read',m.data -> '$.tokens.cache.write')
       END AS usage
FROM session_message m LEFT JOIN session_v2 s ON s.id=m.session_id
WHERE m.type='assistant' AND m.rowid IN (SELECT rid FROM fresh UNION ALL SELECT value FROM json_each(?))
ORDER BY m.rowid
";

fn millis() -> i64 {
    let now = time::OffsetDateTime::now_utc();
    now.unix_timestamp() * 1_000 + i64::from(now.millisecond())
}

type FileId = (u64, u64);
#[derive(Clone, Copy, PartialEq)]
struct Identity {
    file: FileId,
    // A cleanly closed database has no sidecars. Any change to the main file
    // or the arrival of a writer invalidates this read-only snapshot.
    closed: Option<(i64, i64, u64)>,
}

fn identity(path: &Path) -> Result<Identity> {
    let meta = reader::metadata(path)?;
    let exists = |suffix: &str| -> Result<bool> {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match reader::metadata(Path::new(&name)) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    };
    let wal = exists("-wal")?;
    let shm = exists("-shm")?;
    let journal = exists("-journal")?;
    if wal != shm || (wal && journal) {
        return Err("incomplete SQLite sidecars".into());
    }
    Ok(Identity {
        file: (meta.dev(), meta.ino()),
        closed: (!wal && !journal).then(|| (meta.ctime(), meta.ctime_nsec(), meta.size())),
    })
}

async fn connect(path: &Path, observed: Identity) -> Result<SqliteConnection> {
    // Absolute filenames cannot be interpreted as file: URIs with user options.
    let opts = SqliteConnectOptions::new()
        .filename(std::path::absolute(path)?)
        .read_only(true)
        // Without this, even a read-only WAL open can create -shm and -wal.
        // Never ignore an active WAL. Check identity before and after each page.
        .immutable(observed.closed.is_some())
        .busy_timeout(Duration::from_millis(100))
        .pragma("trusted_schema", "OFF")
        .pragma("query_only", "ON");
    Ok(SqliteConnection::connect_with(&opts).await?)
}
async fn supported(db: &mut SqliteConnection) -> Result<bool> {
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pragma_table_list
         WHERE schema='main' AND type='table' AND name IN ('session_v2','session_message')",
    )
    .fetch_one(&mut *db)
    .await?;
    if count != 2 {
        return Ok(false);
    }
    let fields = sqlx::query(
        "SELECT m.rowid, m.id, m.session_id, m.type, m.time_created, m.data,
                s.id, s.fork_session_id, s.time_created FROM session_message m, session_v2 s LIMIT 0",
    ).execute(db).await;
    Ok(fields.is_ok())
}
pub async fn inspect(path: &Path) -> &'static str {
    let Ok(observed) = identity(path) else {
        return "unavailable";
    };
    let Ok(mut db) = connect(path, observed).await else {
        return "unavailable";
    };
    match supported(&mut db).await {
        Ok(true) if identity(path).ok() == Some(observed) => "supported",
        Ok(false) => "unsupported-schema",
        Ok(true) | Err(_) => "unavailable",
    }
}

#[derive(Default)]
pub struct Status {
    pub ready: bool,
    pub more: bool,
}

struct Scan {
    version: i64,
    end: i64,
    anchor: Option<String>,
    started: i64,
    first_page: bool,
}
#[derive(Default)]
struct Position {
    version: Option<i64>,
    last: i64,
    anchor: Option<String>,
    pending: BTreeSet<i64>,
    rescan: bool,
    scan: Option<Scan>,
}
struct Database {
    db: SqliteConnection,
    observed: Identity,
    pos: Position,
    after: Option<i64>,
}

impl Database {
    // A data_version comparison is valid only on the same connection. The
    // tail snapshot limits a pass even if a writer keeps appending messages.
    async fn next_page(&mut self, metrics: &Metrics) -> Result<Option<Vec<SqliteRow>>> {
        let db = &mut self.db;
        let pos = &mut self.pos;
        if pos.scan.is_none() {
            let started = millis();
            let version: i64 = sqlx::query_scalar("PRAGMA data_version")
                .fetch_one(&mut *db)
                .await?;
            if pos.version == Some(version) {
                return Ok(None);
            }
            let schema = supported(db).await?;
            metrics.feature(AGENT, "schema", schema);
            if !schema {
                return Err("unsupported schema".into());
            }
            if pos.last > 0 {
                let anchor: Option<String> = sqlx::query_scalar(
                    "SELECT substr(id,1,512) FROM session_message WHERE rowid=?",
                )
                .bind(pos.last)
                .fetch_optional(&mut *db)
                .await?;
                // SQLite can reuse rowids when tail rows are deleted.
                if pos.rescan || anchor.is_none() || pos.anchor != anchor {
                    pos.last = 0;
                    pos.pending.clear();
                    pos.rescan = false;
                }
            }
            let tail: Option<(i64, String)> = sqlx::query_as(
                "SELECT rowid,substr(id,1,512) FROM session_message ORDER BY rowid DESC LIMIT 1",
            )
            .fetch_optional(&mut *db)
            .await?;
            let (end, anchor) = tail.map_or((0, None), |(id, name)| (id, Some(name)));
            pos.scan = Some(Scan {
                version,
                end,
                anchor,
                started,
                first_page: true,
            });
        }
        let scan = pos.scan.as_mut().ok_or("no scan")?;
        let pending = if scan.first_page {
            serde_json::to_string(&pos.pending)?
        } else {
            "[]".into()
        };
        let rows = sqlx::query(PAGE_SQL)
            .bind(pos.last)
            .bind(scan.end)
            .bind(i64::try_from(PAGE)?)
            .bind(pending)
            .fetch_all(&mut *db)
            .await?;
        Ok(Some(rows))
    }
}

pub struct Source {
    path: PathBuf,
    current: Option<Database>,
    indexed: Option<FileId>,
    boot: i64,
    valid: bool,
    next: std::time::Instant,
    ready: bool,
}

impl Source {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            current: None,
            indexed: None,
            boot: millis(),
            valid: true,
            next: std::time::Instant::now(),
            ready: false,
        }
    }
    pub async fn poll(&mut self, state: &mut State, metrics: &Metrics) -> Status {
        if std::time::Instant::now() < self.next {
            return Status {
                ready: self.ready,
                more: false,
            };
        }
        let status = if let Ok(status) = self.step(state, metrics).await {
            status
        } else {
            self.current = None;
            Status::default()
        };
        self.ready = status.ready;
        if !status.more {
            self.next = std::time::Instant::now() + Duration::from_millis(500);
        }
        metrics.health(
            AGENT,
            status.ready,
            self.valid,
            1,
            u64::from(self.current.is_some()),
            false,
        );
        status
    }

    async fn reconnect(
        &mut self,
        state: &mut State,
        observed: Identity,
        source: &Key,
    ) -> Result<()> {
        let file = observed.file;
        if self.current.as_ref().is_none_or(|c| c.observed != observed) {
            // A writer may open or close between polls. Carry over the
            // tail only for a finished scan of the same file. Recheck its anchor.
            let mut pos = self
                .current
                .take()
                .filter(|d| d.observed.file == file && d.pos.scan.is_none())
                .map_or_default(|d| d.pos);
            pos.version = None;
            let db = connect(&self.path, observed).await?;
            let saved: Option<String> =
                sqlx::query_scalar("SELECT cursor FROM cursors WHERE source=?")
                    .bind(source.to_vec())
                    .fetch_optional(&mut state.db)
                    .await?;
            let checkpoint: Option<(FileId, i64)> =
                saved.as_deref().map(serde_json::from_str).transpose()?;
            let after = checkpoint
                .filter(|(prev, _)| *prev == file)
                .map(|(_, at)| at);
            self.current = Some(Database {
                db,
                observed,
                pos,
                after,
            });
            self.valid = true;
        }
        Ok(())
    }

    async fn step(&mut self, state: &mut State, metrics: &Metrics) -> Result<Status> {
        let observed = identity(&self.path)?;
        let file = observed.file;
        let secret = state.secret;
        let source = key(
            &secret,
            &[b"opencode-db", self.path.as_os_str().as_encoded_bytes()],
        );
        self.reconnect(state, observed, &source).await?;
        let current = self.current.as_mut().ok_or("unavailable")?;
        let Some(rows) = current.next_page(metrics).await? else {
            return Ok(Status {
                ready: true,
                more: false,
            });
        };
        let pos = &mut current.pos;
        let scan = pos.scan.as_mut().ok_or("no scan")?;
        if identity(&self.path)? != observed {
            return Err("database replaced".into());
        }
        if scan.first_page {
            pos.pending.clear();
        }
        let mut batch = Batch::default();
        let mut new = 0;
        let mut accepted = Vec::new();
        let mut tx = state.db.begin().await?;
        for row in rows {
            let rid: i64 = row.try_get("rid")?;
            if rid > pos.last {
                pos.last = rid;
                new += 1;
            }
            let payload: Option<&str> = row.try_get("usage")?;
            if matches!(payload, Some("pending" | "stale")) {
                if payload == Some("stale") {
                    batch.rows += 1;
                    batch.invalid += 1;
                }
                if pos.pending.len() < LIMIT {
                    pos.pending.insert(rid);
                } else {
                    pos.rescan = true;
                }
                continue;
            }
            batch.rows += 1;
            let Some(event) = decode(&row, &secret, &mut batch)? else {
                continue;
            };
            match batch
                .reserve(&mut tx, event.usage.id, event.evidence)
                .await?
            {
                Reservation::Conflict => continue,
                Reservation::Duplicate => {
                    // A fresh meter needs zero-valued series even if every
                    // existing message already has a durable reservation.
                    if pos.version.is_none() {
                        accepted.push((event, Credit::Baseline));
                    }
                    continue;
                }
                Reservation::New => {}
            }
            let credit = if self.indexed != Some(file) {
                if current
                    .after
                    .is_some_and(|after| event.done >= after && event.done < self.boot)
                {
                    Credit::Recovered
                } else {
                    Credit::Baseline
                }
            } else if event.done >= self.boot {
                Credit::Live
            } else {
                Credit::OutsideWindow
            };
            accepted.push((event, credit));
        }
        let more = new == PAGE && pos.last < scan.end;
        if !more {
            sqlx::query("INSERT OR REPLACE INTO cursors VALUES (?,?)")
                .bind(source.to_vec())
                .bind(serde_json::to_string(&(file, scan.started))?)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        scan.first_page = false;
        if !more {
            self.indexed = Some(file);
            pos.last = scan.end;
            pos.anchor = scan.anchor.take();
            pos.version = Some(scan.version);
            pos.scan = None;
        }
        self.publish(metrics, &batch, accepted);
        Ok(Status { ready: !more, more })
    }

    fn publish(&mut self, metrics: &Metrics, batch: &Batch, accepted: Vec<(Event, Credit)>) {
        if batch.invalid + batch.huge > 0 {
            self.valid = false;
        } else if !accepted.is_empty() {
            self.valid = true;
        }
        metrics.scan(
            AGENT,
            batch.rows,
            batch.invalid,
            batch.huge,
            batch.duplicates,
            &batch.exclusions,
        );
        for (event, credit) in accepted {
            metrics.supported(AGENT, "tokens");
            metrics.usage(AGENT, &event.usage, credit);
        }
    }
}

struct Event {
    evidence: Key,
    usage: Usage,
    done: i64,
}

fn decode(row: &SqliteRow, secret: &Key, batch: &mut Batch) -> Result<Option<Event>> {
    type Fields = (
        i64,
        Option<serde_json::Value>,
        Option<String>,
        u32,
        u32,
        u32,
        u32,
        u32,
    );
    let data: Option<&str> = row.try_get("usage")?;
    let id: Option<&str> = row
        .try_get::<Option<&str>, _>("id")?
        .filter(|id| !id.trim().is_empty());
    match data {
        Some("inherited") => return Ok(None),
        Some("large") => {
            batch.huge += 1;
            return Ok(None);
        }
        _ => {}
    }
    let Some((id, (done, provider, model, input, output, reasoning, read, write))) =
        id.zip(data.and_then(|s| serde_json::from_str::<Fields>(s).ok()))
    else {
        batch.invalid += 1;
        return Ok(None);
    };
    if done > millis() + 60000 || done <= 0 {
        let reason = if done <= 0 {
            Exclusion::InvalidTotal
        } else {
            Exclusion::FutureTimestamp
        };
        *batch.exclusions.entry(reason).or_default() += 1;
        return Ok(None);
    }
    let evidence = key(secret, &[data.ok_or("missing usage")?.as_bytes()]);
    Ok(Some(Event {
        evidence,
        done,
        usage: Usage {
            provider: provider.map(|v| Service::parse(v.as_str())),
            id: key(secret, &[b"opencode-message", id.as_bytes()]),
            model: Model::parse(model.as_deref()),
            time: Some(done / 1000),
            interval_start: Some(row.try_get::<i64, _>("created")?.div_euclid(1000)),
            workload: None,
            span: None,
            tokens: Tokens {
                input: Some(input.into()),
                output: Some(output.into()),
                reasoning: Some(reasoning.into()),
                cache_read: Some(read.into()),
                cache_write: Some(write.into()),
                ..Tokens::default()
            },
        },
    }))
}

/// A one-shot, read-only view. A persistent rowid cursor would skip in-place
/// completions and corrections. Bound memory by paging the same WAL snapshot.
/// The destination commits independently and can safely replay earlier pages.
pub(crate) struct History {
    path: PathBuf,
    observed: Identity,
    db: SqliteConnection,
    last: i64,
}
impl History {
    pub async fn open(path: &Path) -> Result<Self> {
        let observed = identity(path)?;
        let mut db = connect(path, observed).await?;
        sqlx::query("BEGIN").execute(&mut db).await?;
        if !supported(&mut db).await? || identity(path)? != observed {
            return Err("unsupported or changed OpenCode database".into());
        }
        Ok(Self {
            path: path.to_owned(),
            observed,
            db,
            last: 0,
        })
    }

    pub async fn page(&mut self, secret: &Key) -> Result<(Batch, bool)> {
        let rows = sqlx::query(PAGE_SQL)
            .bind(self.last)
            .bind(i64::MAX)
            .bind(i64::try_from(PAGE)?)
            .bind("[]")
            .fetch_all(&mut self.db)
            .await?;
        if identity(&self.path)? != self.observed {
            return Err("database replaced".into());
        }
        let done = rows.len() < PAGE;
        if done {
            sqlx::query("ROLLBACK").execute(&mut self.db).await?;
        }
        let mut batch = Batch::default();
        for row in rows {
            self.last = row.try_get("rid")?;
            batch.rows += 1;
            match row.try_get::<Option<&str>, _>("usage")? {
                Some("inherited") => batch.inherited += 1,
                Some("stale") => batch.invalid += 1,
                Some("pending") => {
                    if let Some(id) = row
                        .try_get::<Option<&str>, _>("id")?
                        .filter(|id| !id.trim().is_empty())
                    {
                        batch.unfinished += 1;
                        batch.pending_messages.push((
                            key(secret, &[b"opencode-message", id.as_bytes()]),
                            row.try_get::<i64, _>("created")?,
                        ));
                    } else {
                        batch.invalid += 1;
                    }
                }
                _ => {
                    if let Some(event) = decode(&row, secret, &mut batch)? {
                        let created: i64 = row.try_get("created")?;
                        batch.completed_steps.insert(event.usage.id, created);
                        batch.usage.push((event.usage, Credit::Baseline));
                    }
                }
            }
        }
        Ok((batch, done))
    }
}

#[cfg(test)]
#[path = "../tests/common/opencode.rs"]
mod fixture;

#[cfg(test)]
#[tokio::test]
async fn history_uses_one_wal_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("source.sqlite");
    let mut writer = fixture::database(&path).await;
    for i in 0..=PAGE {
        fixture::row_in(&mut writer, &i.to_string(), "other", 2000, "openai", None).await;
    }
    let secret = &[0; 32];
    let mut history = History::open(&path).await.unwrap();
    assert!(!history.page(secret).await.unwrap().1);
    sqlx::query(
        "UPDATE session_message SET data=json_set(data,'$.time.completed',3000) WHERE rowid=?",
    )
    .bind(i64::try_from(PAGE + 1).unwrap())
    .execute(&mut writer)
    .await
    .unwrap();
    fixture::row_in(&mut writer, "late", "other", 2000, "openai", Some(3000)).await;
    let (page, done) = history.page(secret).await.unwrap();
    assert!(done);
    assert_eq!((page.rows, page.unfinished, page.usage.len()), (1, 1, 0));
    let mut next = History::open(&path).await.unwrap();
    assert!(!next.page(secret).await.unwrap().1);
    let (page, done) = next.page(secret).await.unwrap();
    assert!(done);
    assert_eq!((page.rows, page.unfinished, page.usage.len()), (2, 0, 2));
}
