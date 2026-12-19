//! Shared, link-safe discovery for offline imports and live watch roots.
use crate::{
    Result,
    provider::Agent,
    reader::{self, Source},
    state::State,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
#[derive(Default, clap::Args, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
#[expect(
    clippy::struct_field_names,
    reason = "Use the same provider root names on the CLI and in saved TOML profiles"
)]
pub struct Roots {
    /// Follow JSONL under an explicit Claude projects directory.
    #[arg(long)]
    pub claude_root: Option<PathBuf>,
    /// Follow JSONL under the active Codex sessions directory.
    #[arg(long)]
    pub codex_root: Option<PathBuf>,
    /// Follow conversation transcripts under the Antigravity brain directory.
    #[arg(long)]
    pub agy_root: Option<PathBuf>,
}

// Resolve once at setup. The daemon always uses the stored path, even if its
// service environment differs. Invalid overrides must not select another profile.
fn standard_root(agent: Agent) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    let path = match agent {
        Agent::Claude => std::env::var_os("CLAUDE_CONFIG_DIR")
            .map(PathBuf::from)
            .or_else(|| Some(home()?.join(".claude")))?
            .join("projects"),
        Agent::Codex => std::env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .or_else(|| Some(home()?.join(".codex")))?
            .join("sessions"),
        Agent::Agy => home()?.join(".gemini/antigravity-cli/brain"),
        Agent::Opencode | Agent::Gemini => return None,
    };
    path.is_absolute().then_some(path)
}

pub fn inspect(agent: Agent, path: &Path) -> std::result::Result<usize, &'static str> {
    reader::directory(path).map_err(|err| match err.kind() {
        std::io::ErrorKind::NotFound => "missing",
        _ => "unavailable",
    })?;
    let files = enumerate(agent, path).map_err(|_| "unavailable")?;
    for (_, file, _) in &files {
        reader::open(file).map_err(|_| "unavailable")?;
    }
    Ok(files.len())
}

pub fn discover() -> std::result::Result<(), &'static str> {
    for (agent, access) in [
        (Agent::Claude, "projects/**/*.jsonl"),
        (Agent::Codex, "sessions/**/*.jsonl"),
        (
            Agent::Agy,
            "brain/*/.system_generated/logs/transcript.jsonl",
        ),
    ] {
        let name = agent.name();
        let result = standard_root(agent)
            .ok_or("unavailable")
            .and_then(|path| inspect(agent, &path));
        match result {
            Ok(count) => {
                let status = if count == 0 { "empty" } else { "found" };
                crate::cli::line(format_args!(
                    "{name} status={status} files={count} access={access} select='init --watch {name}'"
                ))?;
            }
            Err(status) => {
                crate::cli::line(format_args!("{name} status={status} access={access}"))?;
            }
        }
    }
    Ok(())
}

impl Roots {
    pub fn select_default(&mut self, agent: Agent) -> std::result::Result<(), &'static str> {
        let slot = match agent {
            Agent::Claude => &mut self.claude_root,
            Agent::Codex => &mut self.codex_root,
            Agent::Agy => &mut self.agy_root,
            Agent::Gemini => return Err("Gemini requires native OTLP."),
            Agent::Opencode => return Err("Use opencode_db to select an explicit database."),
        };
        if slot.is_some() {
            return Err("A watch root is already selected for this agent.");
        }
        let path = standard_root(agent).ok_or("Use absolute profile directories.")?;
        inspect(agent, &path).map_err(|_| "Check the selected root with discover --defaults.")?;
        *slot = Some(path);
        Ok(())
    }

    pub fn selected(&self) -> impl Iterator<Item = (Agent, &Path)> {
        [
            (Agent::Claude, &self.claude_root),
            (Agent::Codex, &self.codex_root),
            (Agent::Agy, &self.agy_root),
        ]
        .into_iter()
        .filter_map(|(agent, p)| Some((agent, p.as_deref()?)))
    }
}
pub type Paths = Vec<(Agent, PathBuf, String)>;
pub fn walk(
    agent: Agent,
    dir: &Path,
    depth: u32,
    paths: &mut Paths,
    remaining: &mut usize,
) -> Result<()> {
    use rustix::fs::{Dir, FileType};
    if depth > 24 {
        return Err("nesting too deep".into());
    }
    for entry in Dir::read_from(reader::directory(dir)?)? {
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if matches!(name, b"." | b"..") {
            continue;
        }
        *remaining = remaining.checked_sub(1).ok_or("too many entries")?;
        let path = dir.join(OsStr::from_bytes(name));
        match entry.file_type() {
            FileType::Directory if agent == Agent::Agy => {
                // Only descend into the documented transcript branch.
                if depth == 0
                    || depth == 1 && name == b".system_generated"
                    || depth == 2 && name == b"logs"
                {
                    walk(agent, &path, depth + 1, paths, remaining)?;
                }
            }
            FileType::RegularFile if agent == Agent::Agy => {
                if depth == 3 && name == b"transcript.jsonl" {
                    let id = path
                        .ancestors()
                        .nth(3)
                        .and_then(Path::file_name)
                        .and_then(OsStr::to_str)
                        .ok_or("invalid conversation")?;
                    paths.push((agent, path.clone(), id.to_owned()));
                }
            }
            FileType::Directory => walk(agent, &path, depth + 1, paths, remaining)?,
            FileType::RegularFile if name.ends_with(b".jsonl") => {
                paths.push((agent, path, String::new()));
            }
            FileType::Unknown => return Err("unknown file type".into()),
            _ => {}
        }
    }
    Ok(())
}

pub fn enumerate(agent: Agent, root: &Path) -> Result<Paths> {
    let mut paths = Vec::new();
    let mut remaining = 100_000;
    walk(agent, root, 0, &mut paths, &mut remaining)?;
    if paths.len() > 4096 {
        return Err("too many active files".into());
    }
    Ok(paths)
}
pub struct Directory {
    pub agent: Agent,
    root: PathBuf,
    pub sources: BTreeMap<PathBuf, Source>,
    started: Option<time::OffsetDateTime>,
    pub healthy: bool,
}
impl Directory {
    pub fn new((agent, root): (Agent, &Path)) -> Self {
        Self {
            agent,
            root: root.to_owned(),
            sources: BTreeMap::new(),
            started: None,
            healthy: false,
        }
    }
    pub async fn refresh(&mut self, state: &mut State) -> Result<()> {
        let scan_start = time::OffsetDateTime::now_utc();
        let paths = tokio::task::block_in_place(|| {
            // An absent root establishes an empty baseline. A permission error
            // or incomplete walk tells us nothing about existing history.
            if self.started.is_none()
                && let Err(error) = reader::directory(&self.root)
            {
                if error.kind() == std::io::ErrorKind::NotFound {
                    self.started = Some(scan_start);
                }
                return Err(error.into());
            }
            enumerate(self.agent, &self.root)
        })?;
        // Keep the last successful set intact if loading a checkpoint fails.
        let mut additions = BTreeMap::new();
        for (agent, path, alias) in &paths {
            if !self.sources.contains_key(path) {
                let mut reader = Source::load(*agent, path.clone(), alias, state).await?;
                reader.watch(self.started);
                additions.insert(path.clone(), reader);
            }
        }
        self.sources.append(&mut additions);
        let present: std::collections::BTreeSet<_> = paths.into_iter().map(|(_, p, _)| p).collect();
        self.sources.retain(|path, _| present.contains(path));
        self.started.get_or_insert(scan_start);
        Ok(())
    }
}
