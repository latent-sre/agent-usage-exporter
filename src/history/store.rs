//! The same transaction and revision rules apply to local and shared stores.
use super::{
    Agent, AnyConnection, Fact, Key, PathBuf, Result, changes, hex, intervals, key, recovery,
};
use crate::tokens::Span;
use intervals::{Appends, Check};
use sqlx::{
    Connection,
    any::AnyConnectOptions,
    postgres::{PgConnectOptions, PgSslMode},
};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

#[derive(clap::Args, Clone)]
pub struct Storage {
    /// Dedicated directory for local history. Never use the live checkpoint directory.
    #[arg(long, default_value = "history")]
    pub history_dir: PathBuf,
    /// Explicit opaque account alias. Omit to keep a profile local and unattributed.
    #[arg(long)]
    pub account: Option<String>,
    #[arg(long, default_value = "default")]
    pub profile: String,
    /// Private 64-hex-digit correlation key. Use the same key across replicas of an account.
    #[arg(long)]
    pub key_file: Option<PathBuf>,
    /// Protected file with a PostgreSQL URL using verify-full or an explicit Unix socket.
    #[arg(long,requires_all=["account","key_file","installation"])]
    pub postgres_file: Option<PathBuf>,
    /// Local durability with explicit delivery via sync.
    #[arg(long, requires = "postgres_file")]
    pub hybrid: bool,
    /// Maximum unacknowledged revisions in this local account.
    #[arg(long,default_value_t=100000,value_parser=clap::value_parser!(i64).range(1..=10000000))]
    pub max_pending: i64,
    /// Unique per installation. Must survive a restart.
    #[arg(long)]
    pub installation: Option<String>,
}

#[derive(clap::Args)]
pub struct Upgrade {
    #[command(flatten)]
    storage: Storage,
    /// Require a stopped, backed up store. Without this flag only preview the change.
    #[arg(long)]
    apply: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Versions {
    schema: i64,
    protocol: i64,
}
const LEGACY: Versions = Versions {
    schema: 1,
    protocol: 1,
};
const CURRENT: Versions = Versions {
    schema: 2,
    protocol: changes::DELIVERY_PROTOCOL,
};
async fn versions(db: &mut AnyConnection) -> Result<Versions> {
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT s.version,p.version FROM aue_schema s CROSS JOIN aue_protocol p LIMIT 2",
    )
    .fetch_all(db)
    .await?;
    match rows.as_slice() {
        [(schema, protocol)] => Ok(Versions {
            schema: *schema,
            protocol: *protocol,
        }),
        _ => Err("invalid store markers".into()),
    }
}
impl Upgrade {
    pub async fn run(self) -> Result<()> {
        sqlx::any::install_default_drivers();
        let store = self.storage;
        let (mut db, _lock) = match store.postgres_file.as_deref() {
            Some(file) if !store.hybrid => (remote(file).await?, None),
            _ => {
                if !store.history_dir.join("ledger.sqlite").is_file() {
                    return Err("history not initialized".into());
                }
                let (db, lock) = local(&store.history_dir, self.apply).await?;
                (db, Some(lock))
            }
        };
        let mut tx = db.begin().await?;
        let current = versions(&mut tx).await?;
        if current != CURRENT && current != LEGACY {
            return Err("incompatible store".into());
        }
        let changed = self.apply && current != CURRENT;
        if changed {
            // Existing payloads, digests and receipts remain byte-identical.
            for (sql, old, new) in [
                (
                    "UPDATE aue_schema SET version=$1 WHERE version=$2",
                    LEGACY.schema,
                    CURRENT.schema,
                ),
                (
                    "UPDATE aue_protocol SET version=$1 WHERE version=$2",
                    LEGACY.protocol,
                    CURRENT.protocol,
                ),
            ] {
                if sqlx::query(sql)
                    .bind(new)
                    .bind(old)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected()
                    != 1
                {
                    return Err("store changed during upgrade".into());
                }
            }
            if versions(&mut tx).await? != CURRENT {
                return Err("unexpected versions".into());
            }
        }
        tx.commit().await?;
        crate::cli::receipt(
            changed,
            serde_json::json!({"current":current.schema, "target":CURRENT.schema, "changed":changed}),
        )?;
        Ok(())
    }
}

pub struct Store {
    pub db: AnyConnection,
    pub scope: String,
    pub secret: Key,
    pub installation: String,
    pub(super) delivery: String,
    pub enqueue: bool,
    max_pending: i64,
    pub(super) available: Option<i64>,
    local_lock: Option<File>,
}

async fn local(path: &Path, write: bool) -> Result<(AnyConnection, File)> {
    let lock = crate::state::private_directory(path)?;
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if !meta.is_file()
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.uid() != rustix::process::getuid().as_raw()
            || !matches!(
                entry.file_name().to_str(),
                Some("ledger.sqlite" | "ledger.sqlite-journal" | "local.key")
            )
        {
            return Err("dedicated history directory required".into());
        }
    }
    let path = path.canonicalize()?.join("ledger.sqlite");
    if !path.try_exists()? {
        if !write {
            return Err("missing store".into());
        }
        File::options()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(&path)?;
    }
    let mut options: AnyConnectOptions = "sqlite:///ledger.sqlite".parse()?;
    let name = path.to_str().ok_or("invalid path")?.replace('%', "%25");
    options.database_url.set_path(&name);
    if !write {
        options.database_url.set_query(Some("mode=ro"));
    }
    Ok((AnyConnection::connect_with(&options).await?, lock))
}
fn read_key(path: &Path) -> Result<Key> {
    let data = crate::access::private_text(path, 65)?;
    Ok(*blake3::Hash::from_hex(data.trim_end())?.as_bytes())
}
async fn remote(path: &Path) -> Result<AnyConnection> {
    let uri = crate::access::private_text(path, 4096)?;
    let options: AnyConnectOptions = uri.trim().parse()?;
    if !matches!(options.database_url.scheme(), "postgres" | "postgresql") {
        return Err("PostgreSQL required".into());
    }
    let pg: PgConnectOptions = options.database_url.as_str().parse()?;
    let explicit_socket = pg.get_socket().is_some_and(|p| p.is_absolute())
        && options
            .database_url
            .query_pairs()
            .any(|(k, v)| k == "host" && v.starts_with('/'));
    if !explicit_socket && !matches!(pg.get_ssl_mode(), PgSslMode::VerifyFull) {
        return Err("verified TLS required".into());
    }
    Ok(tokio::time::timeout(
        std::time::Duration::from_secs(5),
        AnyConnection::connect_with(&options),
    )
    .await??)
}
async fn initialize_schema(db: &mut AnyConnection, direct: bool) -> Result<()> {
    let mut initialize = true;
    if direct {
        // PostgreSQL IF NOT EXISTS cannot arbitrate two concurrent
        // catalog inserts. Release this database-local lock at commit,
        // before any source reads or per-account transactions.
        sqlx::query("SELECT 1::bigint FROM pg_advisory_xact_lock(1096107313, 1)")
            .execute(&mut *db)
            .await?;
        // Reissuing CREATE INDEX on an existing database can deadlock
        // with a writer holding the scope row while adding its events.
        let exists: i64 = sqlx::query_scalar(
            "SELECT CASE WHEN to_regclass('aue_schema') IS NULL THEN 0 ELSE 1 END::bigint",
        )
        .fetch_one(&mut *db)
        .await?;
        initialize = exists == 0;
    } else if sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name LIKE 'aue_%'",
    )
    .fetch_one(&mut *db)
    .await?
        > 0
        && versions(db).await? != CURRENT
    {
        return Err("incompatible store".into());
    }
    if initialize {
        sqlx::raw_sql(include_str!("schema.sql"))
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

impl Storage {
    pub async fn open(&self, fleet: bool) -> Result<Store> {
        self.connect(fleet, true).await
    }
    pub async fn connect(&self, fleet: bool, write: bool) -> Result<Store> {
        sqlx::any::install_default_drivers();
        let direct = fleet || self.postgres_file.is_some() && !self.hybrid;
        let (mut db, lock) = if direct {
            (
                remote(self.postgres_file.as_deref().ok_or("postgres required")?).await?,
                None,
            )
        } else {
            if !write && !self.history_dir.join("ledger.sqlite").is_file() {
                return Err("history not initialized".into());
            }
            let (db, lock) = local(&self.history_dir, write).await?;
            (db, Some(lock))
        };
        let master = match &self.key_file {
            Some(file) => read_key(file)?,
            None if self.postgres_file.is_none() => {
                let path = self.history_dir.join("local.key");
                if !path.try_exists()? {
                    if !write || fs::metadata(self.history_dir.join("ledger.sqlite"))?.len() > 0 {
                        return Err("missing key".into());
                    }
                    let mut k = [0; 32];
                    getrandom::fill(&mut k).map_err(|_| "random")?;
                    let mut f = File::options()
                        .write(true)
                        .mode(0o600)
                        .create_new(true)
                        .open(&path)?;
                    f.write_all(blake3::Hash::from_bytes(k).to_hex().as_bytes())?;
                    f.sync_all()?;
                }
                read_key(&path)?
            }
            _ => return Err("shared key required".into()),
        };
        let (basis, alias) = match &self.account {
            Some(account) => ("account", account),
            None if !direct => ("unknown", &self.profile),
            None => return Err("account required".into()),
        };
        let machine = self.installation.as_deref().unwrap_or("local");
        if [alias, &self.profile, machine]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 128)
        {
            return Err("invalid scope".into());
        }
        let secret = key(&master, &[basis.as_bytes(), alias.as_bytes()]);
        let scope = hex(key(&secret, &[b"scope"]));
        let installation = hex(key(&secret, &[b"host", machine.as_bytes()]));
        let mut tx = db.begin().await?;
        if write {
            initialize_schema(&mut tx, direct).await?;
        }
        if versions(&mut tx).await? != CURRENT {
            return Err("incompatible store".into());
        }
        if write {
            if !direct {
                sqlx::raw_sql(include_str!("intervals/cache.sql"))
                    .execute(&mut *tx)
                    .await?;
            }
            sqlx::query("INSERT INTO aue_scopes(scope) VALUES($1) ON CONFLICT DO NOTHING")
                .bind(&scope)
                .execute(&mut *tx)
                .await?;
        }
        // An older writer may still have unsent deliveries, invisible to
        // PostgreSQL at restore time. Only receipts use the fresh identity.
        let delivery = if write && self.hybrid && !direct {
            sqlx::query_scalar(
                "SELECT delivery FROM aue_delivery_epochs WHERE scope=$1 AND installation=$2",
            )
            .bind(&scope)
            .bind(&installation)
            .fetch_optional(&mut *tx)
            .await?
        } else {
            None
        }
        .unwrap_or_else(|| installation.clone());
        tx.commit().await?;
        Ok(Store {
            db,
            scope,
            secret,
            installation,
            delivery,
            enqueue: self.hybrid && !direct,
            max_pending: self.max_pending,
            available: None,
            local_lock: lock,
        })
    }
}

pub enum Applied {
    New,
    Repeat,
    Conflict,
    Revised,
    Older,
}
pub struct Writer<'a> {
    pub tx: sqlx::Transaction<'a, sqlx::Any>,
    pub scope: &'a str,
    installation: &'a str,
    remaining: Option<i64>,
    available: &'a mut Option<i64>,
    secret: &'a Key,
    local: bool,
    // None means the transaction has not loaded a usable working set yet.
    appends: Option<Appends>,
}
impl Store {
    pub async fn writer(&mut self) -> Result<Writer<'_>> {
        let mut tx = self.db.begin().await?;
        // Serialize changes to a single scope even on concurrent PostgreSQL installations.
        sqlx::query("UPDATE aue_scopes SET generation=generation WHERE scope=$1")
            .bind(&self.scope)
            .execute(&mut *tx)
            .await?;
        // The local directory lock excludes other writers for the Store's
        // lifetime. Count once on restart, then publish only committed changes.
        if self.enqueue && self.available.is_none() {
            let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM aue_outbox WHERE scope=$1")
                .bind(&self.scope)
                .fetch_one(&mut *tx)
                .await?;
            self.available = Some(self.max_pending - pending);
        }
        Ok(Writer {
            tx,
            scope: &self.scope,
            installation: &self.delivery,
            remaining: self.available,
            available: &mut self.available,
            secret: &self.secret,
            local: self.local_lock.is_some(),
            appends: None,
        })
    }
}

fn contains(guard: &Span, span: &Span) -> bool {
    guard.session == span.session
        && guard.basis == span.basis
        && guard.start <= span.start
        && guard.end >= span.end
}

pub(super) async fn next_guard(
    db: &mut AnyConnection,
    scope: &str,
    span: &Span,
) -> Result<Option<(i64, i64, String)>> {
    let next: Option<(i64, i64, String)> = sqlx::query_as(
        "SELECT begin_at,finish,event_id FROM aue_spans WHERE scope=$1 AND session_id=$2
         AND basis=$3 AND finish>$4 ORDER BY finish LIMIT 1",
    )
    .bind(scope)
    .bind(hex(span.session))
    .bind(span.basis)
    .bind(span.start)
    .fetch_optional(&mut *db)
    .await?;
    Ok(next)
}

fn bind_guards(fact: &mut Fact, guards: Vec<Span>) -> Result<()> {
    for guard in guards {
        let prior = fact
            .span
            .iter_mut()
            .chain(fact.retained.iter_mut().flatten())
            .find(|s| contains(s, &guard));
        if let Some(prior) = prior {
            // An identical historical guard adds no evidence. It must still
            // be suppressible after validation rules become stricter.
            if (prior.start, prior.end) == (guard.start, guard.end)
                && prior.comparable != guard.comparable
            {
                *prior = intervals::merge_span(prior, &guard)
                    .ok_or("contradictory retained interval")?;
            }
        } else {
            fact.retained.get_or_insert_default().push(guard);
        }
    }
    Ok(())
}

// An event may acquire reservations on more than one cumulative basis.
// A later revision can extend an existing guard but cannot shrink it or
// take another event's interval. The scope lock covers both operations.
async fn reserve(
    db: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
    appends: &mut Appends,
) -> Result<bool> {
    // The scope lock keeps same-basis and cross-basis evidence stable.
    let appends = appends.session(span.session);
    if !appends.extend(span) {
        let next = next_guard(db, scope, span).await?;
        let check = if next.is_none() {
            Check::Append
        } else {
            Check::Admission
        };
        let Some(proof) = intervals::compare(db, scope, id, span, check).await? else {
            return Ok(false);
        };
        match next {
            Some((start, end, owner)) if start < span.end => {
                if owner != id {
                    return Ok(false);
                }
                if start <= span.start && end >= span.end {
                    return Ok(true);
                }
                // Extending the left edge at a shared endpoint cannot hit
                // a later guard. Other overlaps need reconciliation.
                if end != span.end {
                    return Ok(false);
                }
            }
            None => appends.remember(proof),
            _ => {}
        }
    }
    let guard = sqlx::query(
        "INSERT INTO aue_spans VALUES($1,$2,$3,$4,$5,$6)
         ON CONFLICT(scope,session_id,basis,finish) DO UPDATE SET begin_at=excluded.begin_at
         WHERE aue_spans.event_id=excluded.event_id",
    )
    .bind(scope)
    .bind(hex(span.session))
    .bind(span.basis)
    .bind(span.start)
    .bind(span.end)
    .bind(id)
    .execute(&mut *db)
    .await?;
    if guard.rows_affected() != 1 {
        return Err("guard owner mismatch".into());
    }
    appends.inserted(span);
    Ok(true)
}

// An authenticated older revision is not necessarily the accepted one.
// A correction pins exactly the selected original. Never use a later,
// rejected quantity to supply a service for that correction.
async fn matches_original(
    db: &mut AnyConnection,
    scope: &str,
    secret: &Key,
    id: &str,
    current: &Fact,
    incoming: &Fact,
) -> Result<bool> {
    let Some(digest) = current.route_basis.as_deref() else {
        return Ok(false);
    };
    let payload:Option<String>=sqlx::query_scalar(
        "SELECT payload FROM aue_revisions WHERE scope=$1 AND event_id=$2 AND revision=1 AND digest=$3",
    ).bind(scope).bind(id).bind(digest).fetch_optional(db).await?;
    let Some(payload) = payload else {
        return Ok(false);
    };
    if fingerprint(secret, id, 1, &payload) != digest {
        return Err("invalid original fingerprint".into());
    }
    let original: Fact = serde_json::from_str(&payload)?;
    Ok(intervals::merge_replay(&original, incoming, 1).is_some())
}

enum Enrichment {
    Metadata,
    Interval(Box<Span>),
}

struct Revision {
    number: i64,
    payload: String,
    digest: String,
    happened: Option<i64>,
    enrichment: Option<Enrichment>,
}

impl Revision {
    fn encode(secret: &Key, id: &str, number: i64, fact: &Fact) -> Result<Self> {
        let payload = serde_json::to_string(fact)?;
        let digest = fingerprint(secret, id, number, &payload);
        Ok(Self {
            number,
            payload,
            digest,
            happened: fact.at,
            enrichment: None,
        })
    }
}

struct Previous {
    number: i64,
    digest: String,
    fact: Fact,
    deleted: bool,
    conflicted: bool,
}

impl Writer<'_> {
    pub(super) async fn commit(mut self) -> Result<()> {
        if self.local
            && let Some(appends) = self.appends
        {
            appends.save(&mut self.tx, self.scope, self.secret).await?;
        }
        self.tx.commit().await?;
        *self.available = self.remaining;
        Ok(())
    }

    pub(super) async fn apply(&mut self, id: &str, revision: i64, fact: &Fact) -> Result<Applied> {
        // Legacy outboxes could contain an increment with no representable
        // interval. Never acknowledge it as safe to credit on another peer.
        if fact.agent == Agent::Codex && !fact.deleted && fact.span.is_none() {
            return Err("missing Codex interval".into());
        }
        let Some(prepared) = self.prepare(id, revision, fact).await? else {
            return Ok(Applied::Older);
        };
        let now = i64::try_from(crate::now())?;
        let db = &mut *self.tx;
        // Even a losing or retried suppression binds its retained evidence.
        // A conflicting owner must leave the entire delivery unacknowledged.
        if fact.retained.is_some() {
            self.appends = None;
        }
        for span in fact.retained.iter().flatten() {
            if !recovery::covered(db, self.scope, id, span).await?
                && !reserve(db, self.scope, id, span, &mut Appends::default()).await?
            {
                return Err("cannot preserve retained interval".into());
            }
        }
        let insert = sqlx::query(
            "INSERT INTO aue_revisions VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
        )
        .bind(self.scope)
        .bind(id)
        .bind(prepared.number)
        .bind(&prepared.digest)
        .bind(&prepared.payload)
        .bind(now)
        .execute(&mut *db)
        .await?;
        if insert.rows_affected() == 0 {
            return Ok(Applied::Repeat);
        }
        // The SQLite triggers invalidate the whole scope on any projection
        // change, even from an older writer. Under this transaction's lock
        // we can carry unrelated sessions through a known new event.
        let candidate = revision == 1 && !fact.deleted && fact.retained.is_none();
        if self.local && candidate && self.appends.is_none() {
            self.appends = Some(Appends::load(db, self.scope, self.secret).await?);
        }
        let mut result = self.project(id, &prepared, fact.deleted).await?;
        let fresh = candidate && matches!(result, Applied::New);
        let mut appends = if fresh {
            self.appends.take().unwrap_or_default()
        } else {
            Appends::default()
        };
        // Different machines can observe different intermediate totals. Keep
        // prior credits and quarantine overlapping or contradictory usage.
        if let Some(span) = &fact.span
            && matches!(result, Applied::New | Applied::Revised)
            && !fact.deleted
            && !reserve(&mut self.tx, self.scope, id, span, &mut appends).await?
        {
            sqlx::query("UPDATE aue_events SET conflicted=1 WHERE scope=$1 AND event_id=$2")
                .bind(self.scope)
                .bind(id)
                .execute(&mut *self.tx)
                .await?;
            result = Applied::Conflict;
        }
        self.appends = (fresh && matches!(result, Applied::New)).then_some(appends);
        self.enqueue(id, &prepared, now).await?;
        Ok(result)
    }

    /// Suppressed original deliveries can be discarded without a new revision.
    async fn prepare(&mut self, id: &str, revision: i64, fact: &Fact) -> Result<Option<Revision>> {
        let db = &mut *self.tx;
        if fact.deleted && fact.agent == Agent::Codex {
            // A peer can suppress an interval using a narrower baseline.
            // Bind our established guards before dropping the live projection.
            let mut canonical = fact.clone();
            let history = recovery::evidence(db, self.scope, self.secret, id).await?;
            bind_guards(&mut canonical, history.spans)?;
            // A suppression clears the event's conflict flag. Even an
            // already reserved range can now carry stronger endpoints.
            for span in canonical
                .span
                .iter()
                .chain(canonical.retained.iter().flatten())
            {
                if intervals::conflicts(db, self.scope, id, span, Check::Verification).await? {
                    return Err("incompatible suppression boundary".into());
                }
            }
            return Revision::encode(self.secret, id, revision, &canonical).map(Some);
        }
        let incoming = Revision::encode(self.secret, id, revision, fact)?;
        if fact.deleted {
            return Ok(Some(incoming));
        }
        let current: Option<(i64, i64, String, String, i64)> = sqlx::query_as(
                "SELECT deleted,revision,digest,payload,conflicted FROM aue_events WHERE scope=$1 AND event_id=$2",
            )
            .bind(self.scope)
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
        let Some((deleted, mut rev, mut prior_digest, mut prior_payload, conflicted)) = current
        else {
            return Ok(Some(incoming));
        };
        if deleted != 0 {
            // A logical deletion keeps earlier normalized history.
            // A replica's delayed correction belongs to that history,
            // but must never recreate data after retention or win.
            if revision == 1 {
                return Ok(None);
            }
            let original = sqlx::query_as(
                "SELECT revision,digest,payload FROM aue_revisions
                         WHERE scope=$1 AND event_id=$2 AND revision=1 ORDER BY digest LIMIT 1",
            )
            .bind(self.scope)
            .bind(id)
            .fetch_optional(&mut *db)
            .await?;
            let Some(original) = original else {
                for span in fact.retained.iter().flatten() {
                    if !recovery::covered(db, self.scope, id, span).await? {
                        return Err("unprotected stale correction".into());
                    }
                }
                return Ok(None);
            };
            (rev, prior_digest, prior_payload) = original;
        }
        if prior_digest == incoming.digest {
            return Ok(Some(incoming));
        }
        // Receipts bind the incoming payload. The ledger binds the
        // first attribution, including on corrections from a replica.
        if fingerprint(self.secret, id, rev, &prior_payload) != prior_digest {
            return Err("invalid prior fingerprint".into());
        }
        let prior: Fact = serde_json::from_str(&prior_payload)?;
        let previous = Previous {
            number: rev,
            digest: prior_digest,
            fact: prior,
            deleted: deleted != 0,
            conflicted: conflicted != 0,
        };
        self.reconcile(id, revision, fact, &previous)
            .await
            .map(Some)
    }

    async fn reconcile(
        &mut self,
        id: &str,
        mut revision: i64,
        fact: &Fact,
        previous: &Previous,
    ) -> Result<Revision> {
        let prior = &previous.fact;
        let rev = previous.number;
        let deleted = previous.deleted;
        let conflicted = previous.conflicted;
        let db = &mut *self.tx;
        let mut canonical = fact.clone();
        canonical.project.clone_from(&prior.project);
        canonical.task.clone_from(&prior.task);
        // A quantity correction changes only output. A compatible
        // fragment can arrive before or after that correction,
        // including on another replica. Preserve both time bounds.
        if revision != rev && prior.agent == Agent::Claude && !deleted && !conflicted {
            let (newer, older) = if revision > rev {
                (&canonical, prior)
            } else {
                (prior, &canonical)
            };
            let mut adjusted = older.clone();
            adjusted.tokens.output = newer.tokens.output;
            if let Some(wider) = intervals::merge_fragments(newer, &adjusted) {
                canonical = wider;
                revision = revision.max(rev);
            }
        }
        if revision == 1
            && rev > 1
            && !deleted
            && !conflicted
            && (canonical.provider.is_some()
                || (canonical.agent == Agent::Codex
                    && canonical.interval_start < prior.interval_start))
            && matches_original(db, self.scope, self.secret, id, prior, &canonical).await?
        {
            // Keep the correction and its reservations. Propagate
            // only the route and a wider possible Codex interval.
            let provider = canonical.provider;
            let start = canonical.interval_start;
            canonical = prior.clone();
            canonical.provider = provider;
            if canonical.agent == Agent::Codex {
                canonical.interval_start = prior.interval_start.min(start);
            }
            revision = rev;
        }
        if revision > 1 && !canonical.deleted && !deleted {
            // A peer may have corrected from a narrower baseline.
            if revision > rev && canonical.agent == Agent::Codex && !conflicted {
                canonical.interval_start = prior.interval_start.min(canonical.interval_start);
            }
            // Preserve the receiver's own selected original across
            // independent corrections and retries. A disputed
            // initial quantity is not a trustworthy route basis.
            if matches!(canonical.agent, Agent::Codex | Agent::Opencode) {
                canonical.route_basis = if rev == 1 {
                    (!conflicted).then(|| previous.digest.clone())
                } else {
                    prior.route_basis.clone()
                };
            }
            // A quantity correction cannot settle a route dispute.
            canonical.provider =
                crate::provider::Service::merge(prior.provider, canonical.provider);
        }
        self.retain_evidence(id, revision, previous, &mut canonical)
            .await?;
        let mut enrichment = None;
        // Never turn a retry into a new user correction. Keep
        // weaker receipts immutable and deliver a stronger
        // observation once, under the original revision.
        if revision == rev
            && !conflicted
            && let Some(merged) = intervals::merge_replay(prior, &canonical, revision)
        {
            canonical = merged;
            enrichment = Some(match canonical.span.clone() {
                Some(span) => Enrichment::Interval(Box::new(span)),
                None => Enrichment::Metadata,
            });
        } else if revision == rev
            && rev > 1
            && let (Some(old), Some(new)) = (&prior.span, &mut canonical.span)
            && (old.session, old.basis, old.start, old.end)
                == (new.session, new.basis, new.start, new.end)
            && !intervals::inconsistent(old, new)
        {
            new.comparable.clone_from(&old.comparable);
        }
        let mut prepared = Revision::encode(self.secret, id, revision, &canonical)?;
        prepared.enrichment = enrichment;
        Ok(prepared)
    }

    async fn retain_evidence(
        &mut self,
        id: &str,
        revision: i64,
        previous: &Previous,
        canonical: &mut Fact,
    ) -> Result<()> {
        let prior = &previous.fact;
        let rev = previous.number;
        let db = &mut *self.tx;
        if revision > rev && !previous.deleted && (previous.conflicted || canonical.span.is_some())
        {
            let history = recovery::evidence(db, self.scope, self.secret, id).await?;
            if previous.conflicted {
                if canonical.agent == Agent::Claude {
                    let mut times = history.fragment_times;
                    times.include(canonical);
                    times.apply(canonical);
                }
                // The selected payload alone cannot establish
                // a route when the quantities also disagree.
                canonical.provider =
                    crate::provider::Service::merge(history.latest_provider, canonical.provider);
            }
            if canonical.span.is_some() {
                // Bind only established reservations to a correction.
                bind_guards(canonical, history.spans)?;
            }
        } else if revision == rev
            && canonical.retained.iter().flatten().all(|s| {
                prior
                    .span
                    .iter()
                    .chain(prior.retained.iter().flatten())
                    .any(|p| contains(p, s))
            })
        {
            // A retry can lack the receiving peer's extra evidence.
            canonical.retained.clone_from(&prior.retained);
        }
        Ok(())
    }

    async fn project(&mut self, id: &str, prepared: &Revision, deleted: bool) -> Result<Applied> {
        let db = &mut *self.tx;
        let revision = prepared.number;
        let deleted = i64::from(deleted);
        let changed = sqlx::query("INSERT INTO aue_events VALUES($1,$2,$3,$4,$5,$6,0,$7)
            ON CONFLICT(scope,event_id) DO UPDATE SET revision=excluded.revision,digest=excluded.digest,
            happened=excluded.happened,payload=excluded.payload,conflicted=0,deleted=excluded.deleted
            WHERE (aue_events.deleted=0 AND (excluded.revision>aue_events.revision OR excluded.deleted=1))
               OR (aue_events.deleted=1 AND excluded.deleted=1 AND
                   (excluded.revision,excluded.digest)>(aue_events.revision,aue_events.digest))")
            .bind(self.scope).bind(id).bind(revision).bind(&prepared.digest).bind(prepared.happened).bind(&prepared.payload).bind(deleted).execute(&mut *db).await?;
        let result = if let Some(span) = &prepared.enrichment {
            // The insert above retained the new evidence without replacing
            // the existing revision. Check both neighbors before selecting it.
            let conflict = match span {
                Enrichment::Interval(span) => {
                    intervals::conflicts(db, self.scope, id, span, Check::Admission).await?
                }
                Enrichment::Metadata => false,
            };
            sqlx::query("UPDATE aue_events SET digest=$1,payload=$2,conflicted=$3,happened=$6 WHERE scope=$4 AND event_id=$5")
                .bind(&prepared.digest).bind(&prepared.payload).bind(i64::from(conflict))
                .bind(self.scope).bind(id).bind(prepared.happened).execute(&mut *db).await?;
            if conflict {
                Applied::Conflict
            } else {
                Applied::Repeat
            }
        } else if changed.rows_affected() == 1 {
            if revision == 1 {
                Applied::New
            } else {
                Applied::Revised
            }
        } else {
            let conflict = sqlx::query("UPDATE aue_events SET conflicted=1 WHERE scope=$1 AND event_id=$2 AND revision=$3 AND deleted=0")
                .bind(self.scope).bind(id).bind(revision).execute(&mut *db).await?;
            if conflict.rows_affected() == 1 {
                Applied::Conflict
            } else {
                Applied::Older
            }
        };
        Ok(result)
    }

    async fn enqueue(&mut self, id: &str, prepared: &Revision, now: i64) -> Result<()> {
        let db = &mut *self.tx;
        if let Some(remaining) = &mut self.remaining {
            if *remaining <= 0 {
                return Err("pending limit".into());
            }
            *remaining -= 1;
            let seq: i64 = sqlx::query_scalar(
                "UPDATE aue_scopes SET generation=generation+1 WHERE scope=$1 RETURNING generation",
            )
            .bind(self.scope)
            .fetch_one(&mut *db)
            .await?;
            sqlx::query("INSERT INTO aue_outbox VALUES($1,$2,$3,$4,$5,$6,$7)")
                .bind(self.scope)
                .bind(self.installation)
                .bind(seq)
                .bind(id)
                .bind(prepared.number)
                .bind(&prepared.digest)
                .bind(now)
                .execute(&mut *db)
                .await?;
        }
        Ok(())
    }
}

pub fn fingerprint(secret: &Key, id: &str, revision: i64, payload: &str) -> String {
    hex(key(
        secret,
        &[
            b"fact",
            id.as_bytes(),
            &revision.to_le_bytes(),
            payload.as_bytes(),
        ],
    ))
}
