//! Private report-time overrides. An event reference already includes the
//! selected ledger scope. Changing an alias never rekeys the ledger or receipts.
use super::{Fact, Result};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Assignments {
    events: BTreeMap<String, Assignment>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    account: String,
    billing: Option<String>,
}
impl Assignments {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let Some(path) = path else {
            return Ok(Self::default());
        };
        let mapped: Self = toml::from_str(&crate::access::private_text(path, 65536)?)
            .map_err(|_| "invalid event assignment")?;
        for (id, row) in &mapped.events {
            if id.len() != 64
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || !(1..=32).contains(&row.account.len())
                || matches!(row.account.as_str(), "unknown" | "configured")
                || !row
                    .account
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
                || !matches!(
                    row.billing.as_deref(),
                    None | Some("subscription" | "api" | "credits" | "local")
                )
            {
                return Err("invalid event assignment".into());
            }
        }
        Ok(mapped)
    }
}

#[derive(Default)]
pub(super) struct Breakdown {
    pub provider: BTreeMap<&'static str, u64>,
    pub model: BTreeMap<&'static str, u64>,
    pub account: BTreeMap<String, u64>,
    pub billing: BTreeMap<String, u64>,
    pub assigned: usize,
}
impl Breakdown {
    pub fn add(
        &mut self,
        id: &str,
        fact: &Fact,
        assignments: &Assignments,
        configured: bool,
    ) -> Result<()> {
        // The caller has already checked the global sum for overflow.
        let n = fact.accounted()?;
        let route = fact.provider.map_or("missing", |p| p.name());
        *self.provider.entry(route).or_default() += n;
        *self.model.entry(fact.model.name()).or_default() += n;
        let row = assignments.events.get(id);
        self.assigned += usize::from(row.is_some());
        let account = row.map_or(if configured { "configured" } else { "unknown" }, |r| {
            &r.account
        });
        let billing = row.and_then(|r| r.billing.as_deref()).unwrap_or("unknown");
        *self.account.entry(account.to_owned()).or_default() += n;
        *self.billing.entry(billing.to_owned()).or_default() += n;
        Ok(())
    }
}
