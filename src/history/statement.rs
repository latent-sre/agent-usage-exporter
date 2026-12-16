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
