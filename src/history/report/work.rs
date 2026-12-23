//! Project and task assignments are a view of credited facts. They never
//! participate in event identity, retention, corrections or delivery receipts.
use super::{DETAIL_LIMIT, Fact, Group, Result, ordinal};
use crate::history::{Key, hex, key};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::Path};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Map {
    projects: Vec<String>,
    tasks: Vec<String>,
    events: BTreeMap<String, Assignment>,
    sessions: BTreeMap<String, Assignment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    project: String,
    task: String,
}

#[derive(Default, Clone, Copy, PartialOrd, Ord, PartialEq, Eq, Serialize)]
pub(super) struct Pair {
    pub project: Option<usize>,
    pub task: Option<usize>,
}

#[derive(Default)]
struct Rule {
    pair: Pair,
    used: bool,
}

#[derive(Default)]
pub(super) struct Work {
    projects: BTreeMap<String, usize>,
    tasks: BTreeMap<String, usize>,
    events: BTreeMap<String, Rule>,
    sessions: BTreeMap<String, Rule>,
    groups: BTreeMap<Pair, Group>,
    overrides: u64,
    truncated: bool,
}

pub(super) fn session_ref(fact: &Fact, secret: &Key, scope: &str) -> Option<String> {
    fact.span.as_ref().map(|s| {
        hex(key(
            secret,
            &[b"work-session", scope.as_bytes(), &s.session],
        ))
    })
}

fn aliases(names: &[String], domain: &[u8], secret: &Key) -> Result<BTreeMap<String, usize>> {
    let mut values = BTreeMap::new();
    for (n, alias) in names.iter().enumerate() {
        if n >= DETAIL_LIMIT
            || !(1..=32).contains(&alias.len())
            || !alias
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return Err("invalid alias".into());
        }
        let id = hex(key(secret, &[domain, alias.as_bytes()]));
        if values.insert(id, n + 1).is_some() {
            return Err("duplicate alias".into());
        }
    }
    Ok(values)
}

impl Work {
    pub fn load(path: &Path, secret: &Key) -> Result<Self> {
        let map: Map = toml::from_str(&crate::access::private_text(path, 65536)?)?;
        let projects = aliases(&map.projects, b"project", secret)?;
        let tasks = aliases(&map.tasks, b"task", secret)?;
        let rules = |rows: BTreeMap<String, Assignment>| -> Result<BTreeMap<String, Rule>> {
            rows.into_iter()
                .map(|(id, a)| {
                    if id.len() != 64
                        || !id
                            .bytes()
                            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
                    {
                        return Err("invalid work reference".into());
                    }
                    let index = |values: &[String], name: &str| {
                        values
                            .iter()
                            .position(|v| v == name)
                            .map(|i| i + 1)
                            .ok_or("undeclared alias")
                    };
                    Ok((
                        id,
                        Rule {
                            pair: Pair {
                                project: Some(index(&map.projects, &a.project)?),
                                task: Some(index(&map.tasks, &a.task)?),
                            },
                            used: false,
                        },
                    ))
                })
                .collect()
        };
        Ok(Self {
            projects,
            tasks,
            events: rules(map.events)?,
            sessions: rules(map.sessions)?,
            ..Self::default()
        })
    }

    pub fn add(
        &mut self,
        id: &str,
        session: Option<&str>,
        fact: &Fact,
        rate: Option<&crate::prices::Rate>,
    ) -> Result<Pair> {
        let rule = self
            .events
            .get_mut(id)
            .or_else(|| self.sessions.get_mut(session?));
        let pair = if let Some(rule) = rule {
            rule.used = true;
            self.overrides += 1;
            rule.pair
        } else if self.truncated {
            // At >256 distinct pairs the finer detail is necessarily full too.
            return Ok(Pair::default());
        } else {
            Pair {
                project: fact
                    .project
                    .as_ref()
                    .map(|id| ordinal(&mut self.projects, id.clone())),
                task: fact
                    .task
                    .as_ref()
                    .map(|id| ordinal(&mut self.tasks, id.clone())),
            }
        };
        if !self.truncated {
            self.groups.entry(pair).or_default().add(fact, rate)?;
            if self.groups.len() > DETAIL_LIMIT {
                self.truncated = true;
                self.groups.clear();
            }
        }
        Ok(pair)
    }

    pub fn encode(self, report: &mut serde_json::Value) {
        report["work_truncated"] = self.truncated.into();
        report["work_override_events"] = self.overrides.into();
        report["work_unmatched"] = self
            .events
            .values()
            .chain(self.sessions.values())
            .filter(|r| !r.used)
            .count()
            .into();
        report["work"] = self
            .groups
            .into_iter()
            .map(|(pair, usage)| {
                serde_json::json!({
                    "project":pair.project,"task":pair.task,"usage":usage
                })
            })
            .collect();
    }
}
