//! Retirement is a scoped operator attestation. It never changes event
//! evidence, resolves exclusions or discards the cursor needed for resumption.
use super::{
    Agent, Checkpoint, Inputs, PathBuf, Result, ScanState, Storage, attribution_bounds, hex,
    input_key, key, reader, within_bounds,
};

#[derive(clap::Args)]
pub struct RetireSource {
    #[command(flatten)]
    storage: Storage,
    #[command(flatten)]
    inputs: Inputs,
    /// Exact database path used by the original import.
    #[arg(long)]
    opencode_db: Option<PathBuf>,
    /// Repeat the original attribution bounds, if any.
    #[arg(long)]
    since: Option<String>,
    #[arg(long)]
    until: Option<String>,
    /// Confirm the exact checkpoint from the preview.
    #[arg(long, requires = "apply")]
    confirm: Option<String>,
    /// Attest that this source stopped at its last complete scan.
    #[arg(long, requires = "confirm")]
    apply: bool,
}

impl RetireSource {
    pub async fn run(self) -> Result<()> {
        if self.storage.account.is_none() {
            return Err("choose the statement account".into());
        }
        let mut paths = self.inputs.paths();
        if let Some(path) = self.opencode_db {
            paths.push((Agent::Opencode, path, String::new()));
        }
        let [(agent, path, alias)] = paths.as_slice() else {
            return Err("select one input".into());
        };
        let (start, end, bounded) =
            attribution_bounds(self.since.as_deref(), self.until.as_deref())?;
        // The original path may be gone. Derive only its keyed identity.
        let mut store = self.storage.connect(false, false).await?;
        let (_, source) = reader::source_keys(*agent, path, alias, &store.secret);
        let id = within_bounds(
            &store.secret,
            input_key(
                &store.secret,
                &store.installation,
                &self.storage.profile,
                &source,
            ),
            start,
            end,
            bounded,
        );
        let raw: String =
            sqlx::query_scalar("SELECT checkpoint FROM aue_sources WHERE scope=$1 AND source=$2")
                .bind(&store.scope)
                .bind(&id)
                .fetch_one(&mut store.db)
                .await?;
        let mut saved: Checkpoint = serde_json::from_str(&raw)?;
        let at = saved
            .scan_started
            .filter(|&t| t >= 0 && t <= jiff::Timestamp::now().as_second())
            .ok_or("missing scan time")?;
        if saved.scan != ScanState::Complete || saved.retired_at.is_some() {
            return Err("need a complete active scan".into());
        }
        let confirmation = hex(key(
            &store.secret,
            &[b"retire-source", id.as_bytes(), raw.as_bytes()],
        ));
        if self.apply {
            if self.confirm.as_deref() != Some(confirmation.as_str()) {
                return Err("stale preview".into());
            }
            let scope = store.scope.clone();
            drop(store);
            let mut writable = self.storage.open(false).await?;
            if writable.scope != scope {
                return Err("scope changed".into());
            }
            let mut writer = writable.writer().await?;
            // Refuse to retire an input that changed after the preview.
            saved.retired_at = Some(at);
            let update=sqlx::query("UPDATE aue_sources SET checkpoint=$1 WHERE scope=$2 AND source=$3 AND checkpoint=$4")
                .bind(serde_json::to_string(&saved)?).bind(writer.scope).bind(id).bind(&raw).execute(&mut *writer.tx).await?;
            if update.rows_affected() != 1 {
                return Err("stale checkpoint".into());
            }
            writer.commit().await?;
        }
        crate::cli::receipt(
            self.apply,
            serde_json::json!({"agent":agent,"effective_at":at,"examined":saved.counts.rows(),"applied":self.apply,"confirmation":(!self.apply).then_some(confirmation)}),
        )?;
        Ok(())
    }
}
