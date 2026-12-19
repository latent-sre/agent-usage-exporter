//! Operator-supplied statement for exactly one reporting scope and calendar
//! interval. Payments settle bills and are never counted as a second charge.
use crate::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Statement {
    version: u32,
    currency: String,
    account: String,
    scope: Scope,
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
pub(super) struct StatementTotals {
    digest: super::Key,
    version: u32,
    charges: Option<i64>,
    subscriptions: Option<i64>,
    credits: Option<i64>,
    payments: Option<i64>,
}
impl StatementTotals {
    pub fn load(
        path: &Path,
        account: Option<&str>,
        scope: Scope,
        zone: &str,
        since: Option<jiff::civil::Date>,
        until: Option<jiff::civil::Date>,
    ) -> Result<Option<Self>> {
        let text = crate::access::private_text(path, 65536)?;
        let data: Statement = toml::from_str(&text).map_err(|_| "invalid statement")?;
        if data.version != 1 || data.currency != "USD" || data.entries.is_empty() {
            return Err("invalid statement".into());
        }
        if Some(data.account.as_str()) != account
            || data.scope != scope
            || data.zone != zone
            || Some(data.since) != since.map(|d| d.to_string())
            || Some(data.until) != until.map(|d| d.to_string())
        {
            return Ok(None);
        }
        let mut ids = BTreeSet::new();
        // Keep only a digest and aggregated fields in the API process.
        // Only a second, scope-keyed digest may be included in reports.
        let mut sums = Self {
            digest: *blake3::hash(text.as_bytes()).as_bytes(),
            version: data.version,
            ..Self::default()
        };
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
            (Some(charges), Some(subscriptions), Some(credits)) => Some(
                charges
                    .checked_add(subscriptions)
                    .ok_or("statement overflow")?
                    - credits,
            ),
            _ => None,
        })
    }
    pub fn compare(
        &self,
        secret: &super::Key,
        estimate: &mut Option<u64>,
        evidence: &Evidence,
        budget: Option<i64>,
    ) -> Result<Value> {
        let net = self.net()?;
        let mut gaps = evidence.gaps();
        let boundary = &evidence.boundary;
        // With no priced classes, a verified zero-usage interval is still
        // worth zero. Missing coverage or a possible overlap cannot prove it.
        if gaps.is_empty() && boundary.count == 0 && evidence.zero_tokens {
            estimate.get_or_insert(0);
        }
        if net.is_none() {
            gaps.push(Gap::IncompleteStatement);
        }
        let mut ratio = None;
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
                let estimate = estimate.ok_or("unknown price")?;
                difference = Some(subtract(estimate)?);
                if n > 0 {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "Only the displayed ratio is approximate. Monetary totals and differences use integer nanodollars"
                    )]
                    let estimate_to_net = estimate as f64 / n as f64;
                    ratio = Some(estimate_to_net);
                }
            } else {
                // A crossing that finishes after the upper bound might be
                // the only possible spend. Its definite contribution is zero.
                let estimate = estimate.unwrap_or(0);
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
        let fingerprint = super::hex(super::key(secret, &[b"statement-file", &self.digest]));
        let mut result = json!({"currency":"USD","source":"operator_statement",
            "statement_version":self.version,"statement_fingerprint":fingerprint,
            "statement_provenance":"observed","value_provenance":"estimated",
            "comparison_provenance":"calculated","cash_savings_established":false,
            "estimate_to_net_ratio":ratio,
            "period_ended":evidence.period_ended,
            "scans_after_period":evidence.scans_after_period,
            "retired_sources":evidence.retired_sources,
            "disputed_or_undated_suppressions":evidence.disputed,
            "all_scans_complete":evidence.all_scans_complete,
            "unsettled_usage":evidence.unsettled,
            "unresolved_baselines":evidence.unresolved_prefixes,
            "scanner_evidence_available":evidence.has_scanner_data,
            "charges_nano_usd":self.charges,"subscriptions_nano_usd":self.subscriptions,
            "credits_nano_usd":self.credits,"payments_nano_usd":self.payments,
            "net_nano_usd":net,"estimate_minus_net_nano_usd":difference,
            "uncertain_intervals":boundary.count,"comparison_gaps":gaps,
            "difference_min_nano_usd":range.map(|v|v.0),"difference_max_nano_usd":range.map(|v|v.1)});
        if let Some(limit) = budget {
            // The observed bill is independent of token pricing and payment timing.
            let exceeded = net.filter(|_| evidence.period_ended).map(|n| n > limit);
            result["over_budget"] = json!(exceeded);
        }
        Ok(result)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Scope {
    Local,
    Shared,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Gap {
    PeriodOpen,
    ScanBeforePeriodEnd,
    IncompleteScan,
    UnsettledUsage,
    MissingScannerEvidence,
    UnresolvedBaseline,
    MissingQuantities,
    UnpricedTokens,
    DisputedEvidence,
    UndatedUsage,
    UnboundedExclusions,
    DeletedUsage,
    IncompleteStatement,
    UnpricedInterval,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "Independent gaps can all affect one statement simultaneously"
)]
pub(super) struct Evidence {
    pub period_ended: bool,
    pub scans_after_period: bool,
    pub retired_sources: u64,
    pub all_scans_complete: bool,
    pub unsettled: bool,
    pub has_scanner_data: bool,
    pub unresolved_prefixes: u64,
    pub missing_quantities: bool,
    pub unpriced_tokens: bool,
    pub disputed: u64,
    pub undated_usage: bool,
    pub unbounded_exclusions: bool,
    pub deleted_usage: bool,
    pub zero_tokens: bool,
    pub boundary: Boundary,
}
impl Evidence {
    fn gaps(&self) -> Vec<Gap> {
        [
            (!self.period_ended, Gap::PeriodOpen),
            (!self.scans_after_period, Gap::ScanBeforePeriodEnd),
            (!self.all_scans_complete, Gap::IncompleteScan),
            (self.unsettled, Gap::UnsettledUsage),
            (!self.has_scanner_data, Gap::MissingScannerEvidence),
            (self.unresolved_prefixes != 0, Gap::UnresolvedBaseline),
            (self.missing_quantities, Gap::MissingQuantities),
            (self.unpriced_tokens, Gap::UnpricedTokens),
            (self.disputed != 0, Gap::DisputedEvidence),
            (self.undated_usage, Gap::UndatedUsage),
            (self.unbounded_exclusions, Gap::UnboundedExclusions),
            (self.deleted_usage, Gap::DeletedUsage),
            (self.boundary.unpriced, Gap::UnpricedInterval),
        ]
        .into_iter()
        .filter_map(|(missing, reason)| missing.then_some(reason))
        .collect()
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
    (matches!(fact.agent, super::Agent::Codex | super::Agent::Opencode)
        || (fact.agent == super::Agent::Claude && fact.interval_start.is_some()))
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
        let Some(endpoint) = prefix.endpoint else {
            return Ok(false);
        };
        let payload: Option<String> = sqlx::query_scalar(
            "SELECT payload FROM aue_events WHERE scope=$1 AND event_id=$2
             AND deleted=0 AND conflicted=0 AND happened IS NOT NULL AND happened<$3",
        )
        .bind(scope)
        .bind(super::hex(endpoint))
        .bind(until)
        .fetch_optional(db)
        .await?;
        let Some(payload) = payload else {
            return Ok(false);
        };
        let fact: super::Fact = serde_json::from_str(&payload)?;
        // A matching endpoint without a reported total cannot establish
        // how much was credited before a partial start.
        return Ok(fact.at == prefix.at
            && fact.span.is_some_and(|span| {
                let coordinates = span.endpoints();
                span.session == prefix.session
                    && [coordinates[1], coordinates[2]]
                        .iter()
                        .all(|&(start, end)| start == 0 && end >= 0)
            }));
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
    storage: Scope,
    pending: Option<&super::Unsettled>,
    until: i64,
) -> Result<bool> {
    let Some(pending) = pending.filter(|p| !p.incomplete) else {
        return Ok(true);
    };
    if pending
        .ids
        .iter()
        .any(|id| pending.starts.get(id).is_none_or(|start| *start < until))
    {
        return Ok(true);
    }
    let ids: Vec<_> = pending
        .steps
        .iter()
        .filter(|(_, start)| start.div_euclid(1000) < until)
        .map(|(id, _)| id)
        .collect();
    if ids.is_empty() {
        return Ok(false);
    }
    // A bounded batch per source. Returning one projection per ID ensures
    // one completion cannot satisfy multiple unresolved incarnations.
    let sql = match storage {
        Scope::Local => {
            "SELECT event_id,payload FROM aue_events WHERE scope=$1 AND conflicted=0 AND deleted=0
            AND event_id IN (SELECT value FROM json_each($2))"
        }
        Scope::Shared => {
            "SELECT event_id,payload FROM aue_events WHERE scope=$1 AND conflicted=0 AND deleted=0
            AND event_id IN (SELECT json_array_elements_text(CAST(CAST($2 AS TEXT) AS JSON)))"
        }
    };
    let settled: Vec<(String, String)> = sqlx::query_as(sql)
        .bind(scope)
        .bind(serde_json::to_string(&ids)?)
        .fetch_all(db)
        .await?;
    if settled.len() != ids.len() {
        return Ok(true);
    }
    for (id, payload) in settled {
        let fact: super::Fact = serde_json::from_str(&payload)?;
        if fact.opencode_created_ms.is_none_or(|start| {
            start.div_euclid(1000) >= until || !pending.steps.contains(&(id, start))
        }) {
            return Ok(true);
        }
    }
    Ok(false)
}
