use super::{Agent, Applied, Fact, Result, Storage, recovery, store};
use sqlx::Connection;

#[derive(clap::Args)]
pub struct Correct {
    #[command(flatten)]
    storage: Storage,
    /// Private event reference printed by explain.
    #[arg(long)]
    event: String,
    /// Current revision. An old preview cannot overwrite a concurrent correction.
    #[arg(long)]
    revision: i64,
    /// Replace the output quantity, preserving any known reasoning portion.
    #[arg(long, required_unless_present = "delete", conflicts_with = "delete")]
    output: Option<u32>,
    /// Suppress this event permanently, including on replay.
    #[arg(long)]
    delete: bool,
    /// Without this flag the transaction is rolled back.
    #[arg(long)]
    apply: bool,
}
impl Correct {
    pub async fn run(self) -> Result<()> {
        let mut store = self.storage.open(false).await?;
        let mut w = store.writer().await?;
        let payload:String=sqlx::query_scalar("SELECT payload FROM aue_events WHERE scope=$1 AND event_id=$2 AND revision=$3 AND deleted=0")
            .bind(w.scope).bind(&self.event).bind(self.revision).fetch_one(&mut *w.tx).await?;
        let mut fact: Fact = serde_json::from_str(&payload)?;
        let before = fact.tokens.clone();
        if self.delete {
            fact.suppress();
            if fact.agent == Agent::Codex {
                // The writer records only authenticated reservations.
                fact.span = None;
            }
        } else if let Some(n) = self.output {
            let t = &mut fact.tokens;
            let field = t
                .output
                .as_mut()
                .or(t.output_inclusive.as_mut())
                .ok_or("no output")?;
            if let Some(total) = &mut t.reported {
                *total = total
                    .checked_sub(*field)
                    .and_then(|v| v.checked_add(n.into()))
                    .filter(|v| *v <= u32::MAX.into())
                    .ok_or("invalid correction")?;
            }
            *field = n.into();
        }
        let revision = self.revision.checked_add(1).ok_or("revision exhausted")?;
        if !matches!(
            w.apply(&self.event, revision, &fact).await?,
            Applied::Revised
        ) {
            return Err("conflict".into());
        }
        // The writer also reconciles the dates of disputed fragments.
        let at: Option<i64> = sqlx::query_scalar(
            "SELECT happened FROM aue_events WHERE scope=$1 AND event_id=$2 AND revision=$3",
        )
        .bind(w.scope)
        .bind(&self.event)
        .bind(revision)
        .fetch_one(&mut *w.tx)
        .await?;
        if self.apply {
            w.commit().await?;
        } else {
            w.tx.rollback().await?;
        }
        crate::cli::receipt(
            self.apply,
            serde_json::json!({"applied":self.apply,"revision":revision,"at":at,"deleted":fact.deleted,"before":before,"after":fact.tokens}),
        )?;
        Ok(())
    }
}

// Protocol v2. The receipt's composite key binds the identity of a delivery.
// The keyed digest covers operation, event, revision and the normalized body.
pub(super) const DELIVERY_PROTOCOL: i64 = 2;
#[derive(clap::Args)]
pub struct Sync {
    #[command(flatten)]
    storage: Storage,
    #[arg(long,default_value_t=128,value_parser=clap::value_parser!(i64).range(1..=512))]
    batch_size: i64,
}
type Delivery = (i64, String, i64, String, String);
impl Sync {
    pub async fn run(self) -> Result<()> {
        if !self.storage.hybrid {
            return Err("hybrid required".into());
        }
        let mut local = self.storage.open(false).await?;
        let mut remote = self.storage.open(true).await?;
        if local.scope != remote.scope || local.installation != remote.installation {
            return Err("scope changed".into());
        }
        let result = deliver(&mut local, &mut remote, self.batch_size).await?;
        crate::cli::receipt(true, result)?;
        Ok(())
    }
}
pub(super) async fn deliver(
    local: &mut store::Store,
    remote: &mut store::Store,
    batch_size: i64,
) -> Result<serde_json::Value> {
    if local.scope != remote.scope {
        return Err("different account".into());
    }
    let mut count = 0;
    let mut duplicates = 0;
    loop {
        let batch:Vec<Delivery>=sqlx::query_as("SELECT o.seq,o.event_id,o.revision,o.digest,r.payload
              FROM aue_outbox o JOIN aue_revisions r ON o.scope=r.scope AND o.event_id=r.event_id AND o.revision=r.revision AND o.digest=r.digest
              WHERE o.scope=$1 AND o.installation=$2 ORDER BY o.seq LIMIT $3")
                .bind(&local.scope).bind(&local.delivery).bind(batch_size).fetch_all(&mut local.db).await?;
        if batch.is_empty() {
            break;
        }
        let mut w = remote.writer().await?;
        let version: Vec<i64> = sqlx::query_scalar("SELECT version FROM aue_protocol")
            .fetch_all(&mut *w.tx)
            .await?;
        if version != [DELIVERY_PROTOCOL] {
            return Err("unsupported peer".into());
        }
        for (seq, id, revision, digest, payload) in &batch {
            if store::fingerprint(&local.secret, id, *revision, payload) != *digest {
                return Err("damaged delivery".into());
            }
            let fact: Fact = serde_json::from_str(payload)?;
            if fact.parser != 1 || serde_json::to_string(&fact)? != *payload {
                return Err("unknown payload".into());
            }
            let receipt = sqlx::query(
                "INSERT INTO aue_receipts VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
            )
            .bind(w.scope)
            .bind(&local.delivery)
            .bind(seq)
            .bind(digest)
            .bind(i64::try_from(crate::now())?)
            .execute(&mut *w.tx)
            .await?;
            if receipt.rows_affected() == 0 {
                let prior: String = sqlx::query_scalar(
                    "SELECT digest FROM aue_receipts WHERE scope=$1 AND installation=$2 AND seq=$3",
                )
                .bind(w.scope)
                .bind(&local.delivery)
                .bind(seq)
                .fetch_one(&mut *w.tx)
                .await?;
                if prior != *digest {
                    return Err("receipt mismatch".into());
                }
                // The original transaction already applied this payload.
                // Never re-sign it with a later projection's reservations.
                for span in fact.retained.iter().flatten() {
                    if !recovery::covered(&mut w.tx, w.scope, id, span).await? {
                        return Err("missing acknowledged reservation".into());
                    }
                }
                duplicates += 1;
                continue;
            }
            w.apply(id, *revision, &fact).await?;
        }
        w.commit().await?;
        let mut ack = local.db.begin().await?;
        for (seq, _, _, digest, _) in &batch {
            let deleted=sqlx::query("DELETE FROM aue_outbox WHERE scope=$1 AND installation=$2 AND seq=$3 AND digest=$4")
                    .bind(&local.scope).bind(&local.delivery).bind(seq).bind(digest).execute(&mut *ack).await?;
            if deleted.rows_affected() != 1 {
                return Err("invalid receipt".into());
            }
        }
        ack.commit().await?;
        local.available = None;
        count += batch.len();
    }
    let pending: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM aue_outbox WHERE scope=$1")
        .bind(&local.scope)
        .fetch_one(&mut local.db)
        .await?;
    if pending != 0 {
        return Err("undeliverable rows".into());
    }
    Ok(
        serde_json::json!({"protocol":DELIVERY_PROTOCOL,"acknowledged":count,"duplicate_receipts":duplicates}),
    )
}
