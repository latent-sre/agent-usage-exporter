//! Private report-time overrides. An event reference already includes the
//! selected ledger scope. Changing an alias never rekeys the ledger or receipts.
use super::{Fact, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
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
    billing: Option<Billing>,
    #[serde(default)]
    evidence: Evidence,
    from: Option<i64>,
    until: Option<i64>,
}
#[derive(Deserialize, Serialize, Ord, PartialOrd, Eq, PartialEq, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum Billing {
    Subscription,
    Api,
    Credits,
    Local,
    #[serde(skip_deserializing)]
    Unknown,
}
#[derive(Deserialize, Serialize, Ord, PartialOrd, Eq, PartialEq, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(super) enum Evidence {
    #[default]
    Configured,
    Verified,
    Observed,
    Inferred,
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
                || row.from.is_some() != row.until.is_some()
                || row
                    .from
                    .zip(row.until)
                    .is_some_and(|(start, end)| start >= end)
                || matches!(row.evidence, Evidence::Observed) && row.from.is_none()
            {
                return Err("invalid event assignment".into());
            }
        }
        Ok(mapped)
    }
    fn resolve(&self, id: &str, at: Option<i64>, account: Option<&str>) -> Resolution<'_> {
        let Some(row) = self.events.get(id) else {
            return Resolution::Absent;
        };
        if let Some((from, until)) = row.from.zip(row.until)
            && at.is_none_or(|t| !(from..until).contains(&t))
        {
            return Resolution::Outside;
        }
        if matches!(row.evidence, Evidence::Inferred) || account.is_some_and(|a| a != row.account) {
            return Resolution::Unresolved;
        }
        Resolution::Assigned(row)
    }
}

#[derive(Clone, Copy)]
enum Resolution<'a> {
    Absent,
    Outside,
    Unresolved,
    Assigned(&'a Assignment),
}

#[derive(Default, Serialize)]
pub(super) struct Grouping {
    pub account: BTreeMap<String, u64>,
    pub billing: BTreeMap<Billing, u64>,
    pub evidence: BTreeMap<Evidence, u64>,
    pub assigned: usize,
    conflicts: usize,
    outside_interval: usize,
    unmatched: usize,
}
impl Grouping {
    fn new(assignments: &Assignments) -> Self {
        Self {
            unmatched: assignments.events.len(),
            ..Self::default()
        }
    }
    fn add(&mut self, resolution: Resolution<'_>, account: Option<&str>, tokens: u64) {
        let configured = if account.is_some() {
            "configured"
        } else {
            "unknown"
        };
        let mut alias = configured;
        let mut billing = Billing::Unknown;
        if !matches!(resolution, Resolution::Absent) {
            self.unmatched -= 1;
        }
        match resolution {
            Resolution::Absent => {}
            Resolution::Outside => self.outside_interval += 1,
            Resolution::Unresolved => {
                self.conflicts += 1;
                alias = "unknown";
            }
            Resolution::Assigned(row) => {
                self.assigned += 1;
                if account.is_none() {
                    alias = &row.account;
                }
                billing = row.billing.unwrap_or(Billing::Unknown);
                *self.evidence.entry(row.evidence).or_default() += tokens;
            }
        }
        *self.account.entry(alias.to_owned()).or_default() += tokens;
        *self.billing.entry(billing).or_default() += tokens;
    }
    pub fn diagnostics(&self) -> Value {
        json!({"unmatched":self.unmatched,"conflicts":self.conflicts,"outside_interval":self.outside_interval})
    }
}

// Only changed buckets appear. A u64 difference fits in i128.
fn delta<'a, K: Ord>(
    before: &'a BTreeMap<K, u64>,
    after: &'a BTreeMap<K, u64>,
) -> BTreeMap<&'a K, i128> {
    before
        .keys()
        .chain(after.keys())
        .filter_map(|key| {
            let diff = i128::from(after.get(key).copied().unwrap_or_default())
                - i128::from(before.get(key).copied().unwrap_or_default());
            (diff != 0).then_some((key, diff))
        })
        .collect()
}

pub(super) struct Breakdown<'a> {
    pub provider: BTreeMap<&'static str, u64>,
    pub model: BTreeMap<&'static str, u64>,
    account: Option<&'a str>,
    current: (Assignments, Grouping),
    proposed: Option<(Assignments, Grouping)>,
}
impl<'a> Breakdown<'a> {
    pub fn new(
        account: Option<&'a str>,
        current: Option<&Path>,
        proposed: Option<&Path>,
    ) -> Result<Self> {
        let pair = |path: Option<&Path>| -> Result<_> {
            let map = Assignments::load(path)?;
            let group = Grouping::new(&map);
            Ok((map, group))
        };
        Ok(Self {
            provider: BTreeMap::new(),
            model: BTreeMap::new(),
            account,
            current: pair(current)?,
            proposed: proposed.map(|p| pair(Some(p))).transpose()?,
        })
    }
    pub fn add(&mut self, id: &str, fact: &Fact) -> Result<()> {
        // The caller checked the global sum before adding this event.
        let n = fact.accounted()?;
        *self
            .provider
            .entry(fact.provider.map_or("missing", |p| p.name()))
            .or_default() += n;
        *self.model.entry(fact.model.name()).or_default() += n;
        for (map, group) in std::iter::once(&mut self.current).chain(self.proposed.iter_mut()) {
            group.add(map.resolve(id, fact.at, self.account), self.account, n);
        }
        Ok(())
    }
    pub fn current(&self) -> &Grouping {
        &self.current.1
    }
    pub fn preview(&self) -> Option<Value> {
        let current = self.current();
        let (_, next) = self.proposed.as_ref()?;
        let mut preview = next.diagnostics();
        preview["assigned"] = next.assigned.into();
        preview["account_delta"] = json!(delta(&current.account, &next.account));
        preview["billing_delta"] = json!(delta(&current.billing, &next.billing));
        preview["evidence_tokens"] = json!(next.evidence);
        Some(preview)
    }
}
