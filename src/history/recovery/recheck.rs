//! Compare a whole stored scope to the current reader's interpretation.
//! A different interval split can replace event identities. Adding missing
//! rows to the existing projection would double count the overlap.
use super::{Backup, CounterConflict, Manifest, OVERLAP, inspect_manifest, snapshot, verify};
use crate::{
    Result,
    cli::Diagnostic,
    history::{
        Agent, Attribution, Checkpoint, Fact, Import, ScanState,
        report::Lifetime,
        statement::{self, Scope},
    },
};
use serde::Serialize;
use sqlx::{AnyConnection, Connection};
use std::{cmp::Ordering, fs::Permissions, os::unix::fs::PermissionsExt, path::PathBuf};
use tokio_stream::StreamExt;

#[derive(clap::Args)]
pub struct Recheck {
    #[command(flatten)]
    import: Import,
    /// Save only this local scope in a separate empty directory for review.
    #[arg(long)]
    to: Option<PathBuf>,
}

#[derive(Serialize)]
struct Comparison {
    scope: Scope,
    stored: Inventory,
    replayed: Inventory,
    token_delta: i128,
    events: Changes,
    sources: Changes,
    save_blockers: Vec<&'static str>,
    saved: bool,
}

#[derive(Serialize)]
struct Inventory {
    events: u64,
    tokens: u64,
    conflicts: u64,
    deletions: u64,
    corrected_events: i64,
    pending: i64,
    sources: i64,
    invalid: i64,
    ambiguous: i64,
    coverage: &'static str,
}

impl Inventory {
    async fn read(db: &mut AnyConnection, scope: &str, verified: &Manifest) -> Result<Self> {
        let lifetime = Lifetime::load(db, scope).await?;
        let (corrected_events, sources) = sqlx::query_as(
            "SELECT (SELECT COUNT(*) FROM aue_events WHERE scope=$1 AND revision>1 AND deleted=0),
                    (SELECT COUNT(*) FROM aue_sources WHERE scope=$1)",
        )
        .bind(scope)
        .fetch_one(db)
        .await?;
        Ok(Self {
            events: verified.events,
            tokens: verified.tokens,
            conflicts: verified.conflicts,
            deletions: verified.deletions,
            corrected_events,
            pending: verified.pending,
            sources,
            invalid: lifetime.invalid,
            ambiguous: lifetime.ambiguous,
            coverage: lifetime.coverage(verified.conflicts, false),
        })
    }
}

#[derive(Default, Serialize)]
struct Changes {
    stored_only: u64,
    replayed_only: u64,
    changed: u64,
}

// Compare verified projections in key order. A balanced token delta can still
// hide a changed date, model or classification. Never print event identities.
async fn events(
    old: &mut AnyConnection,
    new: &mut AnyConnection,
    scope: &str,
) -> Result<(Changes, bool)> {
    const SELECT: &str = "SELECT event_id,revision,payload,conflicted FROM aue_events WHERE scope=$1 ORDER BY event_id";
    type Row = (String, i64, String, i64);
    let mut stored = sqlx::query_as::<_, Row>(SELECT).bind(scope).fetch(old);
    let mut replayed = sqlx::query_as::<_, Row>(SELECT).bind(scope).fetch(new);
    let mut left = stored.next().await.transpose()?;
    let mut right = replayed.next().await.transpose()?;
    let mut changes = Changes::default();
    let mut snapshot_changed = false;
    while left.is_some() || right.is_some() {
        let order = match (&left, &right) {
            (Some(a), Some(b)) => a.0.cmp(&b.0),
            (Some(_), None) => Ordering::Less,
            _ => Ordering::Greater,
        };
        match order {
            Ordering::Less => changes.stored_only += 1,
            Ordering::Greater => changes.replayed_only += 1,
            Ordering::Equal => changes.changed += u64::from(left != right),
        }
        if order != Ordering::Greater {
            // A current database snapshot cannot establish what an earlier
            // step said before an in-place rewrite, dispute or removal.
            if left != right
                && !snapshot_changed
                && let Some((_, _, raw, _)) = &left
            {
                snapshot_changed = serde_json::from_str::<Fact>(raw)?.agent == Agent::Opencode;
            }
            left = stored.next().await.transpose()?;
        }
        if order != Ordering::Less {
            right = replayed.next().await.transpose()?;
        }
    }
    Ok((changes, snapshot_changed))
}

async fn sources(
    old: &mut AnyConnection,
    new: &mut AnyConnection,
    scope: &str,
    replayed: i64,
) -> Result<Changes> {
    let mut changes = Changes {
        replayed_only: replayed.try_into()?,
        ..Changes::default()
    };
    // Only probe the private SQLite replay, even when the original is remote.
    let mut rows = sqlx::query_as::<_, (String, String, i64)>(
        "SELECT source,checkpoint,scanned FROM aue_sources WHERE scope=$1",
    )
    .bind(scope)
    .fetch(old);
    while let Some((id, raw, scanned)) = rows.next().await.transpose()? {
        let fresh: Option<(String, i64)> = sqlx::query_as(
            "SELECT checkpoint,scanned FROM aue_sources WHERE scope=$1 AND source=$2",
        )
        .bind(scope)
        .bind(id)
        .fetch_optional(&mut *new)
        .await?;
        let Some((fresh, rows_read)) = fresh else {
            changes.stored_only += 1;
            continue;
        };
        changes.replayed_only = changes
            .replayed_only
            .checked_sub(1)
            .ok_or("duplicate source")?;
        let before: Checkpoint = serde_json::from_str(&raw)?;
        let after: Checkpoint = serde_json::from_str(&fresh)?;
        if before.retired_at.is_some()
            || before.scan != ScanState::Complete
            || after.scan != ScanState::Complete
            || before.cursor.history_boundary(scanned) != after.cursor.history_boundary(rows_read)
            || (before.counts.unfinished > 0
                && statement::has_unsettled(
                    new,
                    scope,
                    Scope::Local,
                    before.unsettled.as_ref(),
                    i64::MAX,
                )
                .await?)
        {
            changes.changed += 1;
        }
    }
    Ok(changes)
}

impl Recheck {
    pub async fn run(mut self) -> Result<()> {
        let storage = self.import.storage.clone();
        let shared = storage.postgres_file.is_some() && !storage.hybrid;
        let mut original = storage.connect(false, false).await?;
        let scope = original.scope.clone();
        let secret = original.secret;
        let mut tx = snapshot(&mut original, shared).await?;
        let selected = Attribution::new(&self.import, &secret);
        let mut attribution_changed = false;
        let before = inspect_manifest(&mut tx, &scope, &secret, |fact| {
            attribution_changed |= fact.project != selected.project || fact.task != selected.task;
        })
        .await
        .map_err(|error| {
            if error.is::<CounterConflict>() {
                Diagnostic::Report(OVERLAP).into()
            } else {
                error
            }
        })?;
        let stored = Inventory::read(&mut tx, &scope, &before).await?;

        let scratch = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()?;
        // Reuse the scope and installation, never the transport or cursors.
        let local_key = storage
            .key_file
            .is_none()
            .then(|| storage.history_dir.join("local.key"));
        let target = &mut self.import.storage;
        scratch.path().clone_into(&mut target.history_dir);
        if let Some(key) = &local_key {
            target.key_file = Some(key.clone());
        }
        target.postgres_file = None;
        target.hybrid = false;
        self.import.execute(false).await?;
        let mut candidate = self.import.storage.connect(false, false).await?;
        if candidate.scope != scope {
            return Err("scope changed during replay".into());
        }
        let after = verify(&mut candidate, false).await?;
        let replayed = Inventory::read(&mut candidate.db, &scope, &after).await?;
        let (events, snapshot_changed) = events(&mut tx, &mut candidate.db, &scope).await?;
        let sources = sources(&mut tx, &mut candidate.db, &scope, replayed.sources).await?;
        tx.commit().await?;

        let selection_changed = sources.stored_only != 0 || sources.replayed_only != 0;
        let save_blockers = [
            (storage.postgres_file.is_some(), "shared_storage"),
            (stored.pending != 0, "pending_deliveries"),
            (stored.corrected_events != 0, "corrections"),
            (stored.deletions != 0, "deletions"),
            (attribution_changed, "attribution"),
            (snapshot_changed, "snapshot_history"),
            (selection_changed, "source_selection"),
            (sources.changed != 0, "source_boundary"),
        ]
        .into_iter()
        .filter_map(|(blocked, reason)| blocked.then_some(reason))
        .collect();
        let result = Comparison {
            scope: if shared { Scope::Shared } else { Scope::Local },
            token_delta: i128::from(replayed.tokens) - i128::from(stored.tokens),
            stored,
            replayed,
            events,
            sources,
            save_blockers,
            saved: self.to.is_some(),
        };
        if let Some(to) = self.to {
            if !result.save_blockers.is_empty() {
                return Err(Diagnostic::Report(
                    "Cannot save this replay. Run recheck-history without --to and review save_blockers.",
                )
                .into());
            }
            Backup { storage, to }
                .copy(&mut candidate, &after, local_key.as_deref())
                .await?;
        }
        let closed = candidate.db.close().await;
        if scratch.close().is_err() || closed.is_err() {
            return Err(Diagnostic::Report(if result.saved {
                "Replay saved. Check the private temporary directory for incomplete cleanup."
            } else {
                "Check the private temporary directory for incomplete replay cleanup."
            })
            .into());
        }
        crate::cli::receipt(result.saved, serde_json::to_string(&result)?)?;
        Ok(())
    }
}
