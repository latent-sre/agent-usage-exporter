//! Private status line transport. Only normalized typed snapshots reach disk.
use super::{Reading, Update};
use crate::{Result, access, metrics::Metrics, provider::Agent, reader, state};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};
use time::OffsetDateTime;

#[derive(Default)]
pub struct Merge {
    pub changed: bool,
    pub partial: bool,
}

pub trait Snapshot: Default + Serialize + DeserializeOwned {
    const AGENT: Agent;
    const NAME: &'static str;
    type Input;
    fn parse(data: &[u8]) -> Result<Option<Self::Input>>;
    fn merge(&mut self, input: Self::Input, observed_ns: i64) -> Result<Merge>;
    fn readings(&self) -> Result<Vec<Reading>>;
}

pub fn capture<S: Snapshot>(dir: &Path, observed_at: Option<&str>) -> Result<()> {
    const LIMIT: u64 = 1024 * 1024;
    let mut data = Vec::new();
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > LIMIT {
        return Err("oversize".into());
    }
    let Some(input) = S::parse(&data)? else {
        return Ok(());
    };
    let _guard = state::private_directory(dir)?;
    // Never add a snapshot to an existing live or history database directory.
    for entry in std::fs::read_dir(dir)? {
        if entry?.file_name() != S::NAME {
            return Err("dedicated quota directory required".into());
        }
    }
    let path = dir.join(S::NAME);
    let mut snapshot = match std::fs::symlink_metadata(&path) {
        Ok(_) => serde_json::from_str::<S>(&access::private_text(&path, 1024)?)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => S::default(),
        Err(e) => return Err(e.into()),
    };
    let now = OffsetDateTime::now_utc();
    let observed = match observed_at {
        Some(value) => OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
            .or_else(|_| httpdate::parse_http_date(value).map(OffsetDateTime::from))?,
        None => now,
    };
    if observed > now {
        return Err("future observation".into());
    }
    let result = snapshot.merge(input, observed.unix_timestamp_nanos().try_into()?)?;
    snapshot.readings()?;
    if result.changed {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        serde_json::to_writer(&mut tmp, &snapshot)?;
        tmp.persist(path)?;
    }
    if result.partial {
        return Err("partial capture".into());
    }
    Ok(())
}

fn read<S: Snapshot>(dir: &Path) -> Result<String> {
    let m = reader::directory(dir)?.metadata()?;
    if m.uid() != rustix::process::getuid().as_raw() || m.mode() & 0o077 != 0 {
        return Err("private directory required".into());
    }
    access::private_text(&dir.join(S::NAME), 1024)
}
pub fn check<S: Snapshot>(dir: &Path) -> bool {
    read::<S>(dir)
        .and_then(|s| serde_json::from_str::<S>(&s)?.readings())
        .is_ok()
}

// Keep the CLI, doctor, directory checks and polling on one list of
// normalized file feeds. Codex quota comes from the session reader.
pub fn sources(config: &crate::config::Serve) -> impl Iterator<Item = Source> {
    [
        Source::configured::<super::claude::Snapshot>(config.claude_quota_dir.as_deref()),
        Source::configured::<super::agy::Snapshot>(config.agy_quota_dir.as_deref()),
        Source::configured::<super::opencode::Snapshot>(config.opencode_quota_dir.as_deref()),
    ]
    .into_iter()
    .flatten()
}

pub struct Source {
    pub agent: Agent,
    pub dir: PathBuf,
    pub healthy: bool,
    check: fn(&Path) -> bool,
    update: fn(&mut Self, &Metrics),
    last: Option<blake3::Hash>,
}
impl Source {
    fn configured<S: Snapshot>(dir: Option<&Path>) -> Option<Self> {
        Some(Self {
            agent: S::AGENT,
            dir: dir?.to_path_buf(),
            healthy: false,
            check: check::<S>,
            update: Self::read_new::<S>,
            last: None,
        })
    }
    pub fn readable(&self) -> bool {
        (self.check)(&self.dir)
    }
    pub fn poll(&mut self, metrics: &Metrics) {
        (self.update)(self, metrics);
    }
    fn read_new<S: Snapshot>(&mut self, metrics: &Metrics) {
        let Some(quota) = &metrics.quota else {
            return;
        };
        let Ok(text) = read::<S>(&self.dir) else {
            self.last = None;
            self.healthy = false;
            metrics.feature(S::AGENT, "quota", false);
            return;
        };
        let hash = blake3::hash(text.as_bytes());
        if self.last == Some(hash) {
            return;
        }
        self.last = Some(hash);
        let readings = serde_json::from_str::<S>(&text)
            .map_err(|_| "schema")
            .and_then(|s| s.readings().map_err(|_| "invalid_value"));
        let mut valid = true;
        match readings {
            Ok(values) => {
                for r in values {
                    if matches!(quota.update(r, false), Update::Rejected) {
                        metrics.quota_rejected(S::AGENT, "out_of_order");
                        valid = false;
                    } else {
                        metrics.supported(S::AGENT, "quota");
                    }
                }
            }
            Err(reason) => {
                metrics.quota_rejected(S::AGENT, reason);
                valid = false;
            }
        }
        self.healthy = valid;
        metrics.feature(S::AGENT, "quota", valid);
    }
}
