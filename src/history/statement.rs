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

#[derive(Default, Clone, Copy)]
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
    ) -> Result<Option<Self>> {
        let data: Statement = toml::from_str(&crate::access::private_text(path, 65536)?)
            .map_err(|_| "invalid statement")?;
        if data.version != 1 || data.currency != "USD" || data.entries.is_empty() {
            return Err("invalid statement".into());
        }
        if Some(data.account.as_str()) != account
            || data.scope != if shared { "shared" } else { "local" }
            || data.zone != zone
            || Some(data.since) != since.map(|d| d.to_string())
            || Some(data.until) != until.map(|d| d.to_string())
        {
            return Ok(None);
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
        sums.net()?;
        Ok(Some(sums))
    }
    fn net(&self) -> Result<Option<i64>> {
        Ok(match (self.charges, self.subscriptions, self.credits) {
            (Some(c), Some(s), Some(k)) => Some(c.checked_add(s).ok_or("statement overflow")? - k),
            _ => None,
        })
    }
    pub fn compare(
        &self,
        estimate: u64,
        boundary: &Boundary,
        mut gaps: Vec<&'static str>,
    ) -> Result<Value> {
        let net = self.net()?;
        if net.is_none() {
            gaps.push("incomplete_statement");
        }
        if boundary.unpriced {
            gaps.push("unpriced_interval");
        }
        let mut difference = None;
        let mut range = None;
        if let Some(n) = net
            && gaps.is_empty()
        {
            let subtract = |amount: u64| -> Result<i64> {
                Ok(i64::try_from(amount)?
                    .checked_sub(n)
                    .ok_or("difference overflow")?)
            };
            if boundary.count == 0 {
                difference = Some(subtract(estimate)?);
            } else {
                range = Some((
                    subtract(
                        estimate
                            .checked_sub(boundary.inside)
                            .ok_or("invalid lower bound")?,
                    )?,
                    subtract(
                        estimate
                            .checked_add(boundary.after)
                            .ok_or("estimate overflow")?,
                    )?,
                ));
            }
        }
        Ok(json!({"currency":"USD","source":"operator_statement",
            "charges_nano_usd":self.charges,"subscriptions_nano_usd":self.subscriptions,
            "credits_nano_usd":self.credits,"payments_nano_usd":self.payments,
            "net_nano_usd":net,"estimate_minus_net_nano_usd":difference,
            "uncertain_intervals":boundary.count,"comparison_gaps":gaps,
            "difference_min_nano_usd":range.map(|v|v.0),"difference_max_nano_usd":range.map(|v|v.1)}))
    }
}

#[derive(Default)]
pub(super) struct Boundary {
    pub count: u64,
    pub unpriced: bool,
    pub inside: u64,
    pub after: u64,
}

pub(super) fn crosses(fact: &super::Fact, since: i64, until: i64) -> bool {
    matches!(fact.agent, super::Agent::Codex | super::Agent::Opencode)
        && fact.at.is_some_and(|end| {
            end >= since
                && fact.interval_start.is_none_or(|start| {
                    start > end || start < since || (start < until && end >= until)
                })
        })
}

// The winning date alone cannot rule out the other side of a dispute.
// Inspect every competing payload at the disputed revision, in bounded pages.
pub(super) async fn disputed(
    db: &mut sqlx::AnyConnection,
    scope: &str,
    since: i64,
    until: i64,
) -> Result<u64> {
    let mut count: u64 = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM aue_events WHERE scope=$1 AND deleted<>0 AND happened IS NULL",
    )
    .bind(scope)
    .fetch_one(&mut *db)
    .await?
    .try_into()?;
    let (mut id, mut digest) = (String::new(), String::new());
    let mut counted = false;
    loop {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT r.event_id,r.digest,r.payload FROM aue_events e JOIN aue_revisions r
            ON r.scope=e.scope AND r.event_id=e.event_id AND r.revision=e.revision
            WHERE e.scope=$1 AND e.conflicted<>0 AND (r.event_id,r.digest)>($2,$3)
            ORDER BY r.event_id,r.digest LIMIT 256",
        )
        .bind(scope)
        .bind(&id)
        .bind(&digest)
        .fetch_all(&mut *db)
        .await?;
        if rows.is_empty() {
            break;
        }
        for (event, key, payload) in rows {
            if id != event {
                counted = false;
            }
            id = event;
            digest = key;
            if !counted {
                let fact: super::Fact = serde_json::from_str(&payload)?;
                if fact.at.is_none_or(|t| (since..until).contains(&t))
                    || crosses(&fact, since, until)
                {
                    count += 1;
                    counted = true;
                }
            }
        }
    }
    Ok(count)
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
    until: i64,
) -> Result<bool> {
    let Some(pending) = pending.filter(|p| !p.incomplete) else {
        return Ok(true);
    };
    for id in &pending.ids {
        if pending.starts.get(id).is_some_and(|start| *start >= until) {
            continue;
        }
        if sqlx::query_scalar::<_,i64>("SELECT revision FROM aue_events WHERE scope=$1 AND event_id=$2 AND conflicted=0 AND deleted=0")
            .bind(scope).bind(id).fetch_optional(&mut *db).await?.is_none() {
            return Ok(true);
        }
    }
    Ok(false)
}
