//! Operator-supplied statement for exactly one reporting scope and calendar
//! interval. Payments settle bills and are never counted as a second charge.
use crate::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Statement {
    version: u32,
    currency: String,
    account: String,
    scope: String,
    zone: String,
    since: String,
    until: String,
    entries: Vec<Entry>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    kind: Kind,
    nano_usd: u64,
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Charge,
    Subscription,
    Credit,
    Payment,
}

#[derive(Default)]
pub(super) struct Totals {
    charges: Option<i64>,
    subscriptions: Option<i64>,
    credits: Option<i64>,
    payments: Option<i64>,
}
impl Totals {
    pub fn load(
        path: &Path,
        account: Option<&str>,
        shared: bool,
        zone: &str,
        since: Option<jiff::civil::Date>,
        until: Option<jiff::civil::Date>,
    ) -> Result<Self> {
        let data: Statement = toml::from_str(&crate::access::private_text(path, 65536)?)?;
        if data.version != 1
            || data.currency != "USD"
            || Some(data.account.as_str()) != account
            || data.scope != if shared { "shared" } else { "local" }
            || data.zone != zone
            || Some(data.since) != since.map(|d| d.to_string())
            || Some(data.until) != until.map(|d| d.to_string())
            || data.entries.is_empty()
        {
            return Err("statement scope or period mismatch".into());
        }
        let mut ids = BTreeSet::new();
        let mut sums = Self::default();
        for entry in data.entries {
            if entry.id.trim().is_empty() || entry.id.len() > 128 || !ids.insert(entry.id) {
                return Err("invalid statement identity".into());
            }
            let field = match entry.kind {
                Kind::Charge => &mut sums.charges,
                Kind::Subscription => &mut sums.subscriptions,
                Kind::Credit => &mut sums.credits,
                Kind::Payment => &mut sums.payments,
            };
            *field = Some(
                field
                    .unwrap_or(0)
                    .checked_add(entry.nano_usd.try_into()?)
                    .ok_or("statement overflow")?,
            );
        }
        Ok(sums)
    }
    pub fn compare(&self, estimate: Option<u64>) -> Result<Value> {
        let net = match (self.charges, self.subscriptions, self.credits) {
            (Some(c), Some(s), Some(k)) => Some(c.checked_add(s).ok_or("statement overflow")? - k),
            _ => None,
        };
        let difference = match (estimate, net) {
            (Some(e), Some(n)) => Some(
                i64::try_from(e)?
                    .checked_sub(n)
                    .ok_or("difference overflow")?,
            ),
            _ => None,
        };
        Ok(json!({"currency":"USD","source":"operator_statement",
            "charges_nano_usd":self.charges,"subscriptions_nano_usd":self.subscriptions,
            "credits_nano_usd":self.credits,"payments_nano_usd":self.payments,
            "net_nano_usd":net,"estimate_minus_net_nano_usd":difference}))
    }
}

/// A delayed, earlier file may have filled the prefix in several pieces.
/// Only disjoint verified credits on the reported-total basis can prove it.
pub(super) async fn prefix_covered(
    db: &mut sqlx::AnyConnection,
    scope: &str,
    prefix: &crate::reader::Prefix,
    since: i64,
    until: i64,
) -> Result<bool> {
    // The snapshot dates the end of a prefix only. A first observation
    // after the report may include activity from inside it.
    if prefix.total == Some(0) || prefix.at.is_some_and(|t| t < since) {
        return Ok(true);
    }
    let Some(total) = prefix.total.and_then(|v| i64::try_from(v).ok()) else {
        return Ok(false);
    };
    let covered: i64 = sqlx::query_scalar(
        "SELECT CAST(COALESCE(SUM(s.finish-s.begin_at),0) AS BIGINT)
         FROM aue_spans s JOIN aue_events e ON e.scope=s.scope AND e.event_id=s.event_id
         WHERE s.scope=$1 AND s.session_id=$2 AND s.basis=0 AND s.begin_at>=0 AND s.finish<=$3
           AND e.conflicted=0 AND e.deleted=0 AND e.happened IS NOT NULL AND e.happened<$4",
    )
    .bind(scope)
    .bind(super::hex(prefix.session))
    .bind(total)
    .bind(until)
    .fetch_one(db)
    .await?;
    Ok(covered == total)
}

/// A different database copy can already have supplied the settled usage.
pub(super) async fn has_unsettled(
    db: &mut sqlx::AnyConnection,
    scope: &str,
    pending: Option<&super::Unsettled>,
) -> Result<bool> {
    let Some(pending) = pending.filter(|p| !p.incomplete) else {
        return Ok(true);
    };
    for id in &pending.ids {
        if sqlx::query_scalar::<_,i64>("SELECT revision FROM aue_events WHERE scope=$1 AND event_id=$2 AND conflicted=0 AND deleted=0")
            .bind(scope).bind(id).fetch_optional(&mut *db).await?.is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}
