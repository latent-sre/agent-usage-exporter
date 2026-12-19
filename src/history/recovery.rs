//! Scope-aware reconciliation and consistent local snapshots. Only normalized
//! revisions cross store boundaries. Keep local checkpoints and receipts local.
use super::{
    Agent, AnyConnection, Fact, Key, PathBuf, Result, Serialize, Storage, hex, intervals, key,
    reader, store,
};
use crate::tokens::Span;
use sqlx::{Any, Connection, Transaction};
use std::{fs::File, os::unix::fs::OpenOptionsExt, path::Path};
use store::Store;

mod recheck;
pub use recheck::Recheck;

#[derive(Default, Serialize, PartialEq)]
pub(super) struct Manifest {
    pub(super) events: u64,
    revisions: u64,
    conflicts: u64,
    deletions: u64,
    pub(super) tokens: u64,
    pending: i64,
    digest: String,
}
type Guard = (
    String,
    i64,
    i64,
    i64,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
);
type Revision = (String, i64, String, String);
type ProjectedRevision = (
    String,
    i64,
    String,
    String,
    i64,
    String,
    i64,
    i64,
    Option<String>,
);

async fn snapshot(store: &mut Store, shared: bool) -> Result<Transaction<'_, Any>> {
    let mut tx = store.db.begin().await?;
    if shared {
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
    } else {
        let status: String = sqlx::query_scalar("PRAGMA quick_check")
            .fetch_one(&mut *tx)
            .await?;
        if status != "ok" {
            return Err("invalid database".into());
        }
    }
    Ok(tx)
}
async fn page(
    tx: &mut AnyConnection,
    scope: &str,
    after: &(String, i64, String),
) -> Result<Vec<ProjectedRevision>> {
    Ok(sqlx::query_as("SELECT r.event_id,r.revision,r.digest,r.payload,
          COALESCE(e.revision,0),COALESCE(e.digest,''),COALESCE(e.conflicted,-1),COALESCE(e.deleted,-1),
          CASE WHEN r.revision=e.revision AND r.digest<>e.digest AND e.conflicted=0 AND e.deleted=0
               THEN e.payload END
        FROM aue_revisions r LEFT JOIN aue_events e ON e.scope=r.scope AND e.event_id=r.event_id
        WHERE r.scope=$1 AND (r.event_id,r.revision,r.digest)>($2,$3,$4)
        ORDER BY r.event_id,r.revision,r.digest LIMIT 256")
        .bind(scope).bind(&after.0).bind(after.1).bind(&after.2).fetch_all(&mut *tx).await?)
}
fn check_fact(secret: &Key, row: &Revision) -> Result<Fact> {
    let (id, rev, digest, payload) = row;
    if *rev < 1 || store::fingerprint(secret, id, *rev, payload) != *digest {
        return Err("invalid fingerprint".into());
    }
    let fact: Fact = serde_json::from_str(payload)?;
    if fact.parser != 1 || serde_json::to_string(&fact)? != *payload {
        return Err("unknown payload".into());
    }
    Ok(fact)
}

pub(super) async fn verify(store: &mut Store, shared: bool) -> Result<Manifest> {
    let scope = store.scope.clone();
    let secret = store.secret;
    let mut tx = snapshot(store, shared).await?;
    let result = manifest(&mut tx, &scope, &secret).await?;
    tx.commit().await?;
    Ok(result)
}

#[derive(Debug)]
struct CounterConflict;
const OVERLAP: &str = "History verification found overlapping Codex counters. Preserve this ledger and compare a separate import before using the totals.";

impl std::fmt::Display for CounterConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("overlapping Codex counters")
    }
}

impl std::error::Error for CounterConflict {}

// Scan in primary-key order, joining each guard to its already authenticated
// projection. A credited span has exactly one possible guard key, so counting
// validated matches also detects missing rows without a query per event.
async fn verify_spans(
    tx: &mut AnyConnection,
    scope: &str,
    checksum: &mut blake3::Hasher,
    expected: u64,
) -> Result<()> {
    let mut cursor = (String::new(), 0i64, 0i64);
    let mut active = 0;
    let mut tail: Option<intervals::Tail> = None;
    let mut checked_mixed = None;
    loop {
        let rows: Vec<Guard> = sqlx::query_as(
            "SELECT s.session_id,s.basis,s.begin_at,s.finish,s.event_id,e.payload,e.conflicted,e.deleted
             FROM aue_spans s LEFT JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
             WHERE s.scope=$1 AND (s.session_id,s.basis,s.finish)>($2,$3,$4)
             ORDER BY s.session_id,s.basis,s.finish LIMIT 256",
        )
        .bind(scope)
        .bind(&cursor.0)
        .bind(cursor.1)
        .bind(cursor.2)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (session, basis, start, end, id, payload, conflict, deleted) in rows {
            if session == cursor.0 && basis == cursor.1 && start < cursor.2 {
                return Err("overlapping interval guards".into());
            }
            let credited = conflict == Some(0) && deleted == Some(0);
            let matches = |fact: &Fact| {
                fact.span
                    .iter()
                    .chain(fact.retained.iter().flatten())
                    .any(|span| {
                        session == hex(span.session)
                            && (basis, start, end) == (span.basis, span.start, span.end)
                    })
            };
            let current: Fact = serde_json::from_str(&payload.ok_or("orphan guard")?)?;
            // Verify the selected observation even if a correction retained
            // a wider reservation. Older ledgers can double-count a secondary
            // field while every primary range and fingerprint remains valid.
            if credited
                && let Some(span) = current
                    .span
                    .as_ref()
                    .filter(|span| intervals::selects(span, &session, basis, start, end))
            {
                active += 1;
                if let Some(prior) = tail.as_mut().filter(|p| p.same_series(span)) {
                    if !prior.extend(span) {
                        return Err(CounterConflict.into());
                    }
                } else {
                    if tail.as_ref().is_some_and(|t| t.same_session(span))
                        && checked_mixed != Some(span.session)
                    {
                        if intervals::ordered_credits(tx, scope, &session, None)
                            .await?
                            .is_none()
                        {
                            return Err(CounterConflict.into());
                        }
                        checked_mixed = Some(span.session);
                    }
                    tail = Some(intervals::Tail::new(span).ok_or(CounterConflict)?);
                }
            }
            if !matches(&current) {
                // A correction can switch cumulative basis. Preserve the old
                // reservation only with evidence from a verified revision.
                // A wider historical guard can also cover a narrower correction.
                use tokio_stream::StreamExt;
                let mut history = sqlx::query_scalar::<_, String>(
                    "SELECT payload FROM aue_revisions WHERE scope=$1 AND event_id=$2",
                )
                .bind(scope)
                .bind(&id)
                .fetch(&mut *tx);
                loop {
                    let prior = history.next().await.ok_or("invalid retained guard")??;
                    if matches(&serde_json::from_str(&prior)?) {
                        break;
                    }
                }
            }
            checksum.update(b"span");
            checksum.update(session.as_bytes());
            checksum.update(&basis.to_le_bytes());
            checksum.update(&start.to_le_bytes());
            checksum.update(&end.to_le_bytes());
            checksum.update(id.as_bytes());
            cursor = (session, basis, end);
        }
    }
    if active != expected {
        return Err("missing interval guard".into());
    }
    Ok(())
}

async fn verify_revisions(
    tx: &mut AnyConnection,
    scope: &str,
    secret: &Key,
    checksum: &mut blake3::Hasher,
) -> Result<(u64, u64)> {
    let mut revisions = 0;
    let mut after = Default::default();
    let mut distinct = 0;
    loop {
        let rows = page(tx, scope, &after).await?;
        if rows.is_empty() {
            break;
        }
        for (id, revision, digest, payload, selected, winner, conflict, deleted, projection) in rows
        {
            let row = (id, revision, digest, payload);
            let fact = check_fact(secret, &row)?;
            // Suppression wins even over a newer non-deletion. Concurrent
            // suppressions use the same total order as Writer::apply.
            if selected < 1
                || !matches!((deleted, conflict), (0, 0 | 1) | (1, 0))
                || (fact.deleted && (deleted == 0 || (revision, &row.2) > (selected, &winner)))
                || (deleted == 0 && revision > selected)
            {
                return Err("incorrect revision selection".into());
            }
            if deleted == 0 && revision == selected && row.2 != winner && conflict == 0 {
                // Only a strict evidence superset can supersede an otherwise
                // identical observation without an accounting conflict.
                // The projection pass below authenticates this payload and
                // its revision in the same snapshot. Reuse the page join to
                // avoid a round trip per superseded fragment.
                let selected_fact: Fact =
                    serde_json::from_str(projection.as_deref().ok_or("missing projection")?)?;
                let neighbor_conflict = match &selected_fact.span {
                    Some(span) => {
                        intervals::conflicts(
                            tx,
                            scope,
                            &row.0,
                            span,
                            intervals::Check::Verification,
                        )
                        .await?
                    }
                    None => !matches!(selected_fact.agent, Agent::Opencode | Agent::Claude),
                };
                if intervals::merge_replay(&fact, &selected_fact, revision).as_ref()
                    != Some(&selected_fact)
                    || neighbor_conflict
                {
                    return Err("unresolved revision conflict".into());
                }
            }
            if row.0 != after.0 {
                distinct += 1;
            }
            // Every revision can commit a reservation, even a correction
            // or a competing tombstone that did not win the projection.
            for span in fact.retained.iter().flatten() {
                if !covered(tx, scope, &row.0, span).await? {
                    return Err("missing retained guard".into());
                }
            }
            checksum.update(row.2.as_bytes());
            after = (row.0, row.1, row.2);
            revisions += 1;
        }
    }
    Ok((distinct, revisions))
}

type Projection = (
    String,
    i64,
    String,
    String,
    i64,
    i64,
    Option<i64>,
    Option<i64>,
);

async fn manifest(tx: &mut AnyConnection, scope: &str, secret: &Key) -> Result<Manifest> {
    inspect_manifest(tx, scope, secret, |_| {}).await
}

// Rechecks also need each authenticated attribution, including on disputed
// events. Inspect it here instead of decoding every projection a second time.
async fn inspect_manifest(
    tx: &mut AnyConnection,
    scope: &str,
    secret: &Key,
    mut inspect: impl FnMut(&Fact),
) -> Result<Manifest> {
    let mut result = Manifest::default();
    let mut checksum = blake3::Hasher::new_keyed(secret);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM aue_scopes WHERE scope=$1")
        .bind(scope)
        .fetch_one(&mut *tx)
        .await?;
    if count != 1 {
        return Err("unknown scope".into());
    }
    let (distinct, revisions) = verify_revisions(tx, scope, secret, &mut checksum).await?;
    result.revisions = revisions;
    // Scan every projection, including those whose only revision disappeared.
    let mut cursor = String::new();
    let mut active_spans = 0;
    loop {
        let rows: Vec<Projection> = sqlx::query_as(
            "SELECT e.event_id,e.revision,e.digest,e.payload,e.conflicted,e.deleted,e.happened,r.revision
             FROM aue_events e LEFT JOIN aue_revisions r ON e.scope=r.scope AND e.event_id=r.event_id AND e.revision=r.revision AND e.digest=r.digest
             WHERE e.scope=$1 AND e.event_id>$2 ORDER BY e.event_id LIMIT 256")
            .bind(scope).bind(&cursor).fetch_all(&mut *tx).await?;
        if rows.is_empty() {
            break;
        }
        for (id, rev, digest, payload, conflict, deleted, happened, linked) in rows {
            if linked.is_none() {
                return Err("missing projection revision".into());
            }
            cursor.clone_from(&id);
            checksum.update(digest.as_bytes());
            checksum.update(&conflict.to_le_bytes());
            let fact = check_fact(secret, &(id, rev, digest, payload))?;
            if happened != fact.at {
                return Err("projection timestamp mismatch".into());
            }
            if fact.deleted != (deleted != 0) {
                return Err("deletion mismatch".into());
            }
            if deleted != 0 {
                result.deletions += 1;
                continue;
            }
            inspect(&fact);
            if conflict != 0 {
                result.conflicts += 1;
                continue;
            }
            if fact.agent == Agent::Codex && fact.span.is_none() {
                return Err("missing Codex interval".into());
            }
            result.events += 1;
            active_spans += u64::from(fact.span.is_some());
            let n = fact.accounted()?;
            result.tokens = result.tokens.checked_add(n).ok_or("overflow")?;
        }
    }
    if distinct != result.events + result.conflicts + result.deletions {
        return Err("incomplete projection".into());
    }
    verify_spans(tx, scope, &mut checksum, active_spans).await?;
    let missing:i64=sqlx::query_scalar("SELECT COUNT(*) FROM aue_outbox q WHERE q.scope=$1 AND NOT EXISTS
        (SELECT 1 FROM aue_revisions r WHERE q.scope=r.scope AND q.event_id=r.event_id AND q.revision=r.revision AND q.digest=r.digest)")
        .bind(scope).fetch_one(&mut *tx).await?;
    if missing != 0 {
        return Err("missing pending revisions".into());
    }
    result.pending = sqlx::query_scalar("SELECT COUNT(*) FROM aue_outbox WHERE scope=$1")
        .bind(scope)
        .fetch_one(&mut *tx)
        .await?;
    result.digest = checksum.finalize().to_hex().to_string();
    Ok(result)
}

impl Storage {
    pub async fn verify(self) -> std::result::Result<(), &'static str> {
        const FAILED: &str =
            "History verification failed. Check the selected scope, schema and revision evidence.";
        let mut store = self.connect(false, false).await.map_err(|_| FAILED)?;
        let shared = self.postgres_file.is_some() && !self.hybrid;
        let manifest = verify(&mut store, shared).await.map_err(|error| {
            if error.is::<CounterConflict>() {
                OVERLAP
            } else {
                FAILED
            }
        })?;
        crate::cli::line(serde_json::to_string(&manifest).map_err(|_| FAILED)?)?;
        Ok(())
    }
}

#[derive(clap::Args)]
pub struct Backup {
    #[command(flatten)]
    storage: Storage,
    /// New private directory. No existing files are replaced.
    #[arg(long)]
    to: PathBuf,
}
impl Backup {
    pub async fn run(self) -> Result<()> {
        if self.storage.postgres_file.is_some() && !self.storage.hybrid {
            return Err("local history required".into());
        }
        let mut source = self.storage.connect(false, false).await?;
        let expected = verify(&mut source, false).await?;
        // A full backup may contain other profiles that need the default key.
        let key = self.storage.history_dir.join("local.key");
        let local_key = key.try_exists()?.then_some(key.as_path());
        self.copy(&mut source, &expected, local_key).await?;
        crate::cli::receipt(true, serde_json::to_string(&expected)?)?;
        Ok(())
    }

    async fn copy(
        self,
        source: &mut Store,
        expected: &Manifest,
        local_key: Option<&Path>,
    ) -> Result<()> {
        // Creating a child, even an empty one, would make the original fail
        // the dedicated-directory check on its next open.
        let parent = self
            .to
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        if parent.canonicalize()? == self.storage.history_dir.canonicalize()? {
            return Err("nested history".into());
        }
        let lock = crate::state::private_directory(&self.to)?;
        if std::fs::read_dir(&self.to)?.next().is_some() {
            return Err("destination not empty".into());
        }
        let out = self.to.canonicalize()?.join("ledger.sqlite");
        let file = File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&out)?;
        sqlx::query("VACUUM INTO $1")
            .bind(out.to_str().ok_or("path")?)
            .execute(&mut source.db)
            .await?;
        file.sync_all()?;
        if let Some(key) = local_key {
            let mut dest = File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(self.to.join("local.key"))?;
            std::io::copy(&mut reader::open(key)?, &mut dest)?;
            dest.sync_all()?;
        }
        lock.sync_all()?;
        drop(lock);
        let storage = Storage {
            history_dir: self.to,
            ..self.storage
        };
        let mut scratch = storage.connect(false, false).await?;
        if &verify(&mut scratch, false).await? != expected {
            return Err("backup mismatch".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Destination {
    Postgres,
    Sqlite,
}
#[derive(clap::Args)]
pub struct Migrate {
    #[command(flatten)]
    storage: Storage,
    /// The other store is the source. Only the selected account is copied.
    #[arg(long, value_enum, requires = "postgres_file")]
    to: Destination,
    /// Default is a read-only source inventory.
    #[arg(long)]
    apply: bool,
}
// Revisions alone cannot reproduce which overlapping interval arrived first.
// Copy the winning revision and conflict flag, plus the original span guards
// (including those retained after deletion). Checkpoints and queues stay local.
async fn copy_scope(
    source: &mut AnyConnection,
    dest: &mut AnyConnection,
    scope: &str,
    secret: &Key,
) -> Result<()> {
    let mut after = (String::new(), 0i64, String::new());
    loop {
        let rows: Vec<(String, i64, String, String, i64, i64, i64)> = sqlx::query_as(
            "SELECT r.event_id,r.revision,r.digest,r.payload,r.observed,
                CASE WHEN (e.revision,e.digest)=(r.revision,r.digest) THEN e.conflicted ELSE -1 END,e.deleted
             FROM aue_revisions r JOIN aue_events e
               ON (e.scope,e.event_id)=(r.scope,r.event_id)
             WHERE r.scope=$1 AND (r.event_id,r.revision,r.digest)>($2,$3,$4)
             ORDER BY r.event_id,r.revision,r.digest LIMIT 256",
        )
        .bind(scope)
        .bind(&after.0)
        .bind(after.1)
        .bind(&after.2)
        .fetch_all(&mut *source)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (id, revision, digest, payload, observed, conflict, suppressed) in rows {
            let row = (id, revision, digest, payload);
            let fact = check_fact(secret, &row)?;
            // Inspect the whole suppressed event once. An earlier
            // tombstone may precede the winner by many rows or pages.
            if row.0 != after.0 && suppressed != 0 {
                let from = evidence(source, scope, secret, &row.0).await?;
                let to = evidence(dest, scope, secret, &row.0).await?;
                if from.usage && to.latest > 0 && !to.usage {
                    return Err("migration would restore pruned usage".into());
                }
                for old in &to.spans {
                    if !covered(source, scope, &row.0, old).await? {
                        return Err("migration would discard a reservation".into());
                    }
                }
                if !from.usage && from.compaction {
                    sqlx::query(
                        "DELETE FROM aue_revisions WHERE scope=$1 AND event_id=$2 AND revision<$3",
                    )
                    .bind(scope)
                    .bind(&row.0)
                    .bind(revision)
                    .execute(&mut *dest)
                    .await?;
                }
            }
            sqlx::query(
                "INSERT INTO aue_revisions VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
            )
            .bind(scope)
            .bind(&row.0)
            .bind(revision)
            .bind(&row.2)
            .bind(&row.3)
            .bind(observed)
            .execute(&mut *dest)
            .await?;
            if conflict >= 0 {
                sqlx::query(
                    "INSERT INTO aue_events VALUES($1,$2,$3,$4,$5,$6,$7,$8)
                     ON CONFLICT(scope,event_id) DO UPDATE SET
                       revision=excluded.revision,digest=excluded.digest,happened=excluded.happened,
                       payload=excluded.payload,conflicted=excluded.conflicted,deleted=excluded.deleted
                     WHERE aue_events.deleted=0 OR
                       (excluded.deleted=1 AND (excluded.revision,excluded.digest)>(aue_events.revision,aue_events.digest))",
                )
                .bind(scope).bind(&row.0).bind(revision).bind(&row.2).bind(fact.at)
                .bind(&row.3).bind(conflict).bind(i64::from(fact.deleted))
                .execute(&mut *dest).await?;
            }
            after = (row.0, revision, row.2);
        }
    }
    copy_guards(source, dest, scope).await
}

async fn copy_guards(
    source: &mut AnyConnection,
    dest: &mut AnyConnection,
    scope: &str,
) -> Result<()> {
    sqlx::query("DELETE FROM aue_spans WHERE scope=$1")
        .bind(scope)
        .execute(&mut *dest)
        .await?;
    let mut cursor = (String::new(), 0i64, 0i64);
    loop {
        let spans: Vec<(String, i64, i64, i64, String)> = sqlx::query_as(
            "SELECT session_id,basis,begin_at,finish,event_id FROM aue_spans
             WHERE scope=$1 AND (session_id,basis,finish)>($2,$3,$4)
             ORDER BY session_id,basis,finish LIMIT 256",
        )
        .bind(scope)
        .bind(&cursor.0)
        .bind(cursor.1)
        .bind(cursor.2)
        .fetch_all(&mut *source)
        .await?;
        if spans.is_empty() {
            break;
        }
        for (session, basis, start, end, id) in spans {
            sqlx::query("INSERT INTO aue_spans VALUES($1,$2,$3,$4,$5,$6)")
                .bind(scope)
                .bind(&session)
                .bind(basis)
                .bind(start)
                .bind(end)
                .bind(id)
                .execute(&mut *dest)
                .await?;
            cursor = (session, basis, end);
        }
    }
    Ok(())
}

impl Migrate {
    pub async fn run(mut self) -> Result<()> {
        let to_pg = matches!(self.to, Destination::Postgres);
        self.storage.hybrid = true;
        let mut source = self.storage.connect(!to_pg, false).await?;
        let scope = source.scope.clone();
        let secret = source.secret;
        let mut tx = snapshot(&mut source, !to_pg).await?;
        let expected = manifest(&mut tx, &scope, &secret).await?;
        if !self.apply {
            tx.commit().await?;
            crate::cli::line(serde_json::json!({"applied":false,"source":expected}))?;
            return Ok(());
        }
        let mut dest = self.storage.open(to_pg).await?;
        if dest.scope != scope {
            return Err("scope mismatch".into());
        }
        dest.enqueue = false;
        let installation = dest.installation.clone();
        let mut writer = dest.writer().await?;
        if !to_pg {
            let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM aue_outbox WHERE scope=$1")
                .bind(&scope)
                .fetch_one(&mut *writer.tx)
                .await?;
            if pending != 0 {
                return Err("drain pending deliveries before restore".into());
            }
            // An older hybrid directory can deliver unseen sequences after
            // the snapshot. Preserve source identity but isolate new receipts.
            let mut epoch = [0; 32];
            getrandom::fill(&mut epoch).map_err(|_| "random")?;
            sqlx::query(
                "INSERT INTO aue_delivery_epochs VALUES($1,$2,$3)
                 ON CONFLICT(scope,installation) DO UPDATE SET delivery=excluded.delivery",
            )
            .bind(&scope)
            .bind(&installation)
            .bind(hex(epoch))
            .execute(&mut *writer.tx)
            .await?;
        }
        copy_scope(&mut tx, &mut writer.tx, &scope, &secret).await?;
        tx.commit().await?;
        let actual = manifest(&mut writer.tx, &scope, &secret).await?;
        let matched = actual.digest == expected.digest && actual.tokens == expected.tokens;
        if matched {
            // Migration transfers the ledger without source checkpoints.
            // Record one receipt per destination scope in the same transaction.
            // Transport identities are hex digests and sequences start at one,
            // so a migration receipt can never acknowledge an outbox item.
            sqlx::query(
                "INSERT INTO aue_receipts(scope,installation,seq,digest,received)
                 VALUES($1,'migration',0,$2,$3)
                 ON CONFLICT(scope,installation,seq) DO UPDATE
                 SET digest=excluded.digest,received=excluded.received",
            )
            .bind(&scope)
            .bind(&expected.digest)
            .bind(i64::try_from(crate::now())?)
            .execute(&mut *writer.tx)
            .await?;
            writer.commit().await?;
        } else {
            writer.tx.rollback().await?;
        }
        crate::cli::receipt(
            matched,
            serde_json::json!({"applied":matched,"matched":matched,"source":expected,"destination":actual}),
        )?;
        if !matched {
            return Err("discrepancy".into());
        }
        Ok(())
    }
}

#[derive(clap::Args)]
pub struct Retention {
    #[command(flatten)]
    storage: Storage,
    /// Remove observed usage strictly before this UTC date. Undated history is retained.
    #[arg(long)]
    before: jiff::civil::Date,
    /// Restrict the operation to one operator-assigned project.
    #[arg(long)]
    project: Option<String>,
    /// Persist suppression markers and discard superseded local revisions.
    #[arg(long)]
    apply: bool,
}

async fn guard_bounds(
    tx: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
) -> Result<Option<(i64, i64)>> {
    let next = store::next_guard(tx, scope, span).await?;
    Ok(next.and_then(|(start, end, owner)| (owner == id).then_some((start, end))))
}

pub(super) async fn covered(
    tx: &mut AnyConnection,
    scope: &str,
    id: &str,
    span: &Span,
) -> Result<bool> {
    Ok(guard_bounds(tx, scope, id, span)
        .await?
        .is_some_and(|(start, end)| start <= span.start && end >= span.end))
}

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) spans: Vec<Span>,
    latest: i64,
    pub(super) fragment_times: intervals::FragmentTimes,
    pub(super) latest_provider: Option<crate::provider::Service>,
    usage: bool,
    project: Option<String>,
    compaction: bool,
}

// Copy only coordinates still reserved by this event. Never sign coordinates
// read solely from aue_spans, or keep usage and annotations as guard evidence.
pub(super) async fn evidence(
    tx: &mut AnyConnection,
    scope: &str,
    secret: &Key,
    id: &str,
) -> Result<Evidence> {
    let mut result = Evidence::default();
    let mut retained = std::collections::BTreeMap::new();
    let mut cursor = (0i64, String::new());
    loop {
        let rows: Vec<(i64, String, String, i64)> = sqlx::query_as(
            "SELECT r.revision,r.digest,r.payload,
             CAST(CASE WHEN e.deleted=0 AND e.conflicted=0 THEN 1 ELSE 0 END AS BIGINT)
             FROM aue_revisions r LEFT JOIN aue_events e
               ON (e.scope,e.event_id,e.revision,e.digest)=(r.scope,r.event_id,r.revision,r.digest)
             WHERE r.scope=$1 AND r.event_id=$2 AND (r.revision,r.digest)>($3,$4)
             ORDER BY r.revision,r.digest LIMIT 256",
        )
        .bind(scope)
        .bind(id)
        .bind(cursor.0)
        .bind(&cursor.1)
        .fetch_all(&mut *tx)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (revision, digest, payload, credited) in rows {
            let row = (id.to_owned(), revision, digest, payload);
            let fact = check_fact(secret, &row)?;
            cursor = (revision, row.2);
            // Rows are ordered by revision. Fold every competing copy
            // at the current revision, keeping rejected older copies out.
            if result.latest != revision {
                result.latest = revision;
                result.latest_provider = None;
                result.fragment_times = intervals::FragmentTimes::of(&fact);
            } else if fact.agent == Agent::Claude {
                result.fragment_times.include(&fact);
            }
            result.latest_provider =
                crate::provider::Service::merge(result.latest_provider, fact.provider);
            if !fact.deleted && !result.usage {
                result.usage = true;
                result.project = fact.project;
            }
            result.compaction |= fact.deleted && fact.retained.is_some();
            for (span, required) in fact
                .span
                .into_iter()
                .map(|span| (span, credited == 1))
                .chain(fact.retained.into_iter().flatten().map(|span| (span, true)))
            {
                let bounds = guard_bounds(tx, scope, id, &span).await?;
                if required
                    && !bounds.is_some_and(|(start, end)| start <= span.start && end >= span.end)
                {
                    return Err("unprotected prior reservation".into());
                }
                if bounds == Some((span.start, span.end)) {
                    // Digest order is unrelated to evidence quality. A
                    // weaker receipt must not replace the selected boundary.
                    let key = (span.session, span.basis, span.end);
                    if required {
                        retained.insert(key, span);
                    } else {
                        retained.entry(key).or_insert(span);
                    }
                }
            }
        }
    }
    result.spans = retained.into_values().collect();
    Ok(result)
}

impl Retention {
    pub async fn run(self) -> Result<()> {
        let cutoff = self
            .before
            .at(0, 0, 0, 0)
            .in_tz("UTC")?
            .timestamp()
            .as_second();
        let mut store = self.storage.open(false).await?;
        let project = self
            .project
            .map(|s| hex(key(&store.secret, &[b"project", s.as_bytes()])));
        let secret = store.secret;
        let mut writer = store.writer().await?;
        if self.apply {
            manifest(&mut writer.tx, writer.scope, &secret).await?;
        }
        let mut cursor = String::new();
        let mut eligible = 0;
        let mut held = 0;
        let mut removed = 0;
        loop {
            let rows:Vec<(String,i64,String,i64)>=sqlx::query_as(
                "SELECT e.event_id,e.revision,e.payload,(SELECT COUNT(*) FROM aue_outbox o WHERE o.scope=e.scope AND o.event_id=e.event_id)
                FROM aue_events e WHERE e.scope=$1 AND e.happened<$2 AND e.event_id>$3 ORDER BY e.event_id LIMIT 256")
                .bind(writer.scope).bind(cutoff).bind(&cursor).fetch_all(&mut *writer.tx).await?;
            if rows.is_empty() {
                break;
            }
            for (id, revision, payload, pending) in rows {
                cursor = id;
                let mut fact: Fact = serde_json::from_str(&payload)?;
                // Logical deletion clears aliases, but earlier usage still
                // belongs to its original project until locally pruned.
                let history = if fact.deleted {
                    let prior = evidence(&mut writer.tx, writer.scope, &secret, &cursor).await?;
                    if !prior.usage || (project.is_some() && prior.project != project) {
                        continue;
                    }
                    Some(prior)
                } else {
                    if project.is_some() && fact.project != project {
                        continue;
                    }
                    None
                };
                if pending > 0 {
                    held += 1;
                    continue;
                }
                eligible += 1;
                if self.apply {
                    fact.suppress();
                    fact.workload = None;
                    fact.span = None;
                    let latest = history.as_ref().map_or(revision, |h| h.latest);
                    fact.retained = Some(if let Some(history) = history {
                        history.spans
                    } else if fact.agent == Agent::Codex {
                        evidence(&mut writer.tx, writer.scope, &secret, &cursor)
                            .await?
                            .spans
                    } else {
                        Vec::new()
                    });
                    let next = latest.checked_add(1).ok_or("revision")?;
                    writer.apply(&cursor, next, &fact).await?;
                    removed += sqlx::query(
                        "DELETE FROM aue_revisions WHERE scope=$1 AND event_id=$2 AND revision<$3",
                    )
                    .bind(writer.scope)
                    .bind(&cursor)
                    .bind(next)
                    .execute(&mut *writer.tx)
                    .await?
                    .rows_affected();
                }
            }
        }
        if self.apply {
            writer.commit().await?;
        } else {
            writer.tx.rollback().await?;
        }
        crate::cli::receipt(
            self.apply,
            serde_json::json!({"eligible":eligible,"held_pending":held,"applied":self.apply,"discarded_revisions":removed}),
        )?;
        Ok(())
    }
}
