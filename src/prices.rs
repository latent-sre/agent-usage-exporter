//! Operator-provided offline estimates. Exact nanodollars until metric export.
pub(crate) mod energy;

use crate::{
    access::private_text,
    provider::{Agent, Model, Service},
    tokens::Tokens,
};
use serde::Deserialize;
use std::{collections::BTreeMap, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Book {
    pub version: u32,
    currency: String,
    rates: Vec<Rate>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    agent: Agent,
    model: String,
    provider: Option<Service>,
    from: i64,
    until: i64,
    nano_usd: BTreeMap<String, u32>,
}
impl Book {
    pub fn load(path: Option<&Path>) -> Result<Option<Self>, &'static str> {
        let Some(path) = path else { return Ok(None) };
        let bytes =
            private_text(path, 65536).map_err(|_| "Use a private price file up to 64 KiB.")?;
        let book: Book = toml::from_str(&bytes).map_err(|_| "Invalid offline price table.")?;
        if book.version == 0
            || book.currency != "USD"
            || book.rates.is_empty()
            || book.rates.len() > 256
        {
            return Err("Unsupported price table version, currency or size.");
        }
        for (i, r) in book.rates.iter().enumerate() {
            if (r.agent == Agent::Opencode && r.provider.is_none())
                || r.provider == Some(Service::Unknown)
                || r.from >= r.until
                || Model::parse(Some(&r.model)) == Model::Unknown
                || r.nano_usd.is_empty()
                || r.nano_usd.keys().any(|k| {
                    !Tokens::default()
                        .classified()
                        .iter()
                        .any(|(name, _)| k == name)
                })
                || book.rates[..i].iter().any(|a| {
                    a.agent == r.agent
                        && a.model == r.model
                        && (a.provider.is_none()
                            || r.provider.is_none()
                            || a.provider == r.provider)
                        && a.from < r.until
                        && a.until > r.from
                })
            {
                return Err("Unknown model, invalid category or overlapping price period.");
            }
        }
        Ok(Some(book))
    }
    pub fn rate(
        &self,
        agent: Agent,
        model: Model,
        provider: Option<Service>,
        at: Option<i64>,
    ) -> Option<&Rate> {
        let t = at?;
        self.rates.iter().find(|r| {
            r.agent == agent
                && r.model == model.name()
                && (r.provider.is_none() || r.provider == provider)
                && (r.from..r.until).contains(&t)
        })
    }
}
impl Rate {
    pub fn covers_start(&self, start: i64) -> bool {
        self.from <= start && start < self.until
    }
    pub fn estimate(&self, kind: &str, n: u64) -> Option<u64> {
        n.checked_mul((*self.nano_usd.get(kind)?).into())
    }
}
