use crate::{
    access::{self, Bearer},
    provider::Agent,
    reader,
};
use clap::Args;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    fs::OpenOptions,
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

type Check<T> = std::result::Result<T, &'static str>;
#[derive(Args, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Inputs {
    /// Claude Code session JSONL. Repeat for copied or concurrent sessions.
    #[arg(long)]
    pub(crate) claude: Vec<PathBuf>,
    /// Codex JSONL with session metadata and running totals.
    #[arg(long)]
    pub(crate) codex: Option<PathBuf>,
    /// Antigravity interactive transcript JSONL.
    #[arg(long, requires = "conversation")]
    pub(crate) agy: Option<PathBuf>,
    /// One final JSON result per fresh Antigravity conversation, or stream-json.
    #[arg(long, conflicts_with = "agy")]
    pub(crate) agy_headless: Option<PathBuf>,
    /// Stable local conversation alias for agy step deduplication.
    #[arg(long, requires = "agy")]
    pub(crate) conversation: Option<String>,
}
impl Inputs {
    pub fn discover(self) -> Check<()> {
        let paths = self.paths();
        let mut ok = !paths.is_empty();
        for (agent, path, _) in paths {
            let readable = reader::open(&path).is_ok();
            crate::cli::line(format_args!("{} readable={readable}", agent.name()))?;
            ok &= readable;
        }
        ok.then_some(())
            .ok_or("Select readable regular files without symlinks.")
    }

    pub fn paths(self) -> Vec<(Agent, PathBuf, String)> {
        let mut paths = Vec::new();
        for (agent, files) in [
            (Agent::Claude, self.claude),
            (Agent::Codex, self.codex.into_iter().collect()),
        ] {
            paths.extend(files.into_iter().map(|p| (agent, p, String::new())));
        }
        if let (Some(p), Some(id)) = (self.agy, self.conversation) {
            paths.push((Agent::Agy, p, id));
        }
        if let Some(p) = self.agy_headless {
            paths.push((Agent::Agy, p, String::new()));
        }
        paths
    }
}
#[derive(Args, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Serve {
    /// Load a private TOML file instead of using individual flags.
    #[serde(skip)]
    #[arg(long, exclusive = true)]
    pub config: Option<PathBuf>,
    #[arg(skip = 1u32)]
    #[schemars(range(min = 1, max = 1))]
    pub version: u32,
    /// One explicitly selected `OpenCode` session SQLite database (read-only).
    #[arg(long)]
    pub opencode_db: Option<PathBuf>,
    /// Private offline USD rate table. No prices are fetched.
    #[arg(long)]
    pub prices: Option<PathBuf>,
    /// Serve the embedded live dashboard at / with authenticated scrapes.
    #[arg(long)]
    pub dashboard: bool,
    /// Private bearer token file for Prometheus.
    #[arg(long)]
    pub scrape_token_file: Option<PathBuf>,
    #[command(flatten)]
    #[serde(rename = "sources")]
    pub inputs: Inputs,
    #[command(flatten)]
    pub watch: crate::watch::Roots,
    /// Read normalized Claude Code session snapshots for context gauges.
    #[arg(long)]
    pub claude_session_dir: Option<PathBuf>,
    /// Maximum age of a current context sample in seconds.
    #[arg(long, default_value_t=300,value_parser=clap::value_parser!(u64).range(1..=86400))]
    #[schemars(range(min = 1, max = 86400))]
    pub session_ttl: u64,
    /// Dedicated private directory per local profile.
    #[arg(long, default_value = "state")]
    pub state_dir: PathBuf,
    /// Prometheus loopback port. Zero selects an ephemeral port.
    #[arg(long, default_value_t = 9108)]
    pub port: u16,
    #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u64).range(50..=60000))]
    #[schemars(range(min = 50, max = 60000))]
    pub poll_ms: u64,
    /// Local HTTP/protobuf collector port.
    #[arg(long)]
    pub otlp_http: Option<u16>,
    /// Local gRPC collector port.
    #[arg(long)]
    pub otlp_grpc: Option<u16>,
    #[arg(long,default_value_t=5000,value_parser=clap::value_parser!(u64).range(100..=60000))]
    #[schemars(range(min = 100, max = 60000))]
    pub export_ms: u64,
    /// Maximum queued and in-flight OTLP points for each destination.
    #[arg(long,default_value_t=1024,value_parser=clap::value_parser!(u32).range(64..=65536))]
    #[schemars(range(min = 64, max = 65536))]
    pub queue_points: u32,
    /// This profile represents one local Codex account. Read its quota snapshots.
    #[arg(long)]
    pub codex_quota: bool,
    /// Private snapshot directory for one Claude Code subscription.
    #[arg(long)]
    pub claude_quota_dir: Option<PathBuf>,
    /// Private snapshot directory for one Antigravity CLI account.
    #[arg(long)]
    pub agy_quota_dir: Option<PathBuf>,
    /// Private snapshot directory for one `OpenCode` Go subscription.
    #[arg(long)]
    pub opencode_quota_dir: Option<PathBuf>,
    /// Quota freshness in seconds. Readings also expire at their reset.
    #[arg(long, default_value_t = 300)]
    #[schemars(range(min = 1, max = 86400))]
    pub quota_ttl: u64,
    /// Save normalized readings for one private local profile.
    #[arg(long)]
    pub forecast_dir: Option<PathBuf>,
    /// Opaque alias for this account set. Use a new directory when changing the alias.
    #[arg(long, requires = "forecast_dir")]
    pub forecast_profile: Option<String>,
    /// Select one token writer. Other native instruments are rejected.
    #[arg(long, value_enum)]
    pub native_mapping: Option<crate::mapping::Mapping>,
    /// Receive loopback OTLP HTTP/protobuf.
    #[arg(long, requires = "receiver_token_file")]
    pub receive_http: Option<u16>,
    /// Receive loopback OTLP gRPC.
    #[arg(long, requires = "receiver_token_file")]
    pub receive_grpc: Option<u16>,
    /// Private file containing the receiver bearer token.
    #[arg(long)]
    pub receiver_token_file: Option<PathBuf>,
}

impl Default for Serve {
    fn default() -> Self {
        Self {
            version: 1,
            config: None,
            prices: None,
            opencode_db: None,
            inputs: Inputs::default(),
            watch: crate::watch::Roots::default(),
            claude_session_dir: None,
            session_ttl: 300,
            state_dir: "state".into(),
            port: 9108,
            poll_ms: 1000,
            export_ms: 5000,
            queue_points: 1024,
            forecast_dir: None,
            forecast_profile: None,
            codex_quota: false,
            claude_quota_dir: None,
            agy_quota_dir: None,
            opencode_quota_dir: None,
            quota_ttl: 300,
            otlp_http: None,
            otlp_grpc: None,
            native_mapping: None,
            receive_http: None,
            receive_grpc: None,
            receiver_token_file: None,
            dashboard: false,
            scrape_token_file: None,
        }
    }
}

pub struct Access {
    pub prices: Option<crate::prices::Book>,
    pub scrape: Option<Bearer>,
    pub receiver: Option<Bearer>,
}

pub fn init(
    path: &Path,
    inputs: Inputs,
    watch: Vec<Agent>,
    opencode_db: Option<PathBuf>,
) -> Check<()> {
    let mut settings = Serve {
        opencode_db,
        inputs,
        ..Serve::default()
    };
    if !watch.is_empty() {
        for agent in watch {
            settings.watch.select_default(agent)?;
        }
        settings.validate()?;
    }
    let contents = toml::to_string_pretty(&settings).map_err(|_| "Cannot encode configuration.")?;
    if contents.len() > 65536 {
        return Err("Configuration exceeds 64 KiB.");
    }
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| "Choose an unused config path in a private directory.")?;
    out.write_all(contents.as_bytes())
        .and_then(|()| out.sync_all())
        .map_err(|_| "Could not write config.")?;
    crate::cli::receipt(
        true,
        "Created private configuration. Check the sources and run doctor.",
    )?;
    Ok(())
}

pub fn schema() -> Check<()> {
    let schema = schemars::schema_for!(Serve);
    crate::cli::line(serde_json::to_string_pretty(&schema).map_err(|_| "Cannot encode schema.")?)?;
    Ok(())
}

pub fn load(path: &Path) -> Check<Serve> {
    let contents = access::private_text(path, 65536)
        .map_err(|_| "Use a private owner-only regular config file up to 64 KiB.")?;
    resolve(path, &contents)
}
fn resolve(path: &Path, contents: &str) -> Check<Serve> {
    let mut s: Serve = toml::from_str(contents)
        .map_err(|_| "Invalid TOML configuration. Check keys against config-schema.")?;
    let dir = path.parent().ok_or("Invalid configuration location.")?;
    for file in s
        .inputs
        .claude
        .iter_mut()
        .chain(&mut s.inputs.codex)
        .chain(&mut s.inputs.agy)
        .chain(&mut s.inputs.agy_headless)
        .chain(&mut s.watch.claude_root)
        .chain(&mut s.watch.codex_root)
        .chain(&mut s.watch.agy_root)
        .chain(&mut s.claude_session_dir)
        .chain(&mut s.claude_quota_dir)
        .chain(&mut s.agy_quota_dir)
        .chain(&mut s.opencode_quota_dir)
        .chain(&mut s.opencode_db)
        .chain(&mut s.forecast_dir)
        .chain(&mut s.prices)
        .chain(&mut s.receiver_token_file)
        .chain(&mut s.scrape_token_file)
        .chain(std::iter::once(&mut s.state_dir))
    {
        *file = dir.join(&*file);
    }
    Ok(s)
}

// The writer may need to create these directories. Compare absolute path
// components without requiring them to exist or following symlinks. The
// private directory walker also rejects parent traversal.
fn writer_path(path: &Path) -> Check<PathBuf> {
    if path
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("Use directory paths without parent traversal.");
    }
    std::path::absolute(path).map_err(|_| "Check configured directory paths.")
}

impl Serve {
    fn check_forecast(&self) -> Check<()> {
        if let Some(dir) = &self.forecast_dir {
            let mut feeds = crate::quota::status::sources(self).peekable();
            if !self.codex_quota && feeds.peek().is_none() {
                return Err("Select a quota feed before enabling forecasts.");
            }
            let forecast = writer_path(dir)?;
            let check_separate = |path: &Path| -> Check<()> {
                let other = writer_path(path)?;
                if forecast.starts_with(&other) || other.starts_with(&forecast) {
                    return Err("Use separate forecast, state and provider quota directories.");
                }
                Ok(())
            };
            check_separate(&self.state_dir)?;
            for feed in feeds {
                check_separate(&feed.dir)?;
            }
        }
        if let Some(profile) = &self.forecast_profile
            && (self.forecast_dir.is_none()
                || !(1..=32).contains(&profile.len())
                || !profile
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)))
        {
            return Err(
                "Use an opaque forecast profile of 1–32 letters, digits, hyphens or underscores with a dedicated directory.",
            );
        }
        Ok(())
    }

    fn check_quota_sources(&self, native: bool) -> Check<()> {
        let mut directories = vec![self.state_dir.clone()];
        for source in crate::quota::status::sources(self) {
            if directories.contains(&source.dir) {
                return Err("Use separate state and provider quota directories.");
            }
            directories.push(source.dir);
        }
        if self.agy_quota_dir.is_some()
            && self.inputs.agy.is_none()
            && self.inputs.agy_headless.is_none()
            && self.watch.agy_root.is_none()
            && !(native && self.native_mapping.unwrap_or_default().agent() == Agent::Agy)
        {
            return Err("Select an Antigravity source before enabling local quota.");
        }
        if self.claude_quota_dir.is_some()
            && self.inputs.claude.is_empty()
            && self.watch.claude_root.is_none()
            && !(native && self.native_mapping.unwrap_or_default().agent() == Agent::Claude)
        {
            return Err("Select a Claude source before enabling local quota.");
        }
        Ok(())
    }

    fn check_sessions(&self) -> Check<()> {
        if !(1..=86400).contains(&self.session_ttl) {
            return Err("Use a session lifetime between 1 and 86400 seconds.");
        }
        if let Some(dir) = &self.claude_session_dir {
            let sessions = writer_path(dir)?;
            for path in std::iter::once(&self.state_dir)
                .chain(&self.forecast_dir)
                .chain(&self.claude_quota_dir)
                .chain(&self.agy_quota_dir)
                .chain(&self.opencode_quota_dir)
            {
                let other = writer_path(path)?;
                if sessions.starts_with(&other) || other.starts_with(&sessions) {
                    return Err("Select a separate session directory.");
                }
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Check<Access> {
        if self.codex_quota && self.inputs.codex.is_none() && self.watch.codex_root.is_none() {
            return Err("Select a Codex file or root before enabling local quota.");
        }
        self.check_forecast()?;
        if self.version != 1
            || !(1..=86400).contains(&self.quota_ttl)
            || !(50..=60000).contains(&self.poll_ms)
            || !(100..=60000).contains(&self.export_ms)
        {
            return Err("Unsupported config version or out-of-range collection limits.");
        }
        if !(64..=65536).contains(&self.queue_points) {
            return Err("Set queue_points to 64..=65536 and allow room for a full OTLP snapshot.");
        }
        let native = self.receive_http.is_some() || self.receive_grpc.is_some();
        if native != self.receiver_token_file.is_some()
            || (!native && self.native_mapping.is_some())
        {
            return Err("Select receiver ports and a private receiver token together.");
        }
        self.check_quota_sources(native)?;
        self.check_sessions()?;
        let mut used = vec![self.port];
        for p in [
            self.receive_http,
            self.receive_grpc,
            self.otlp_http,
            self.otlp_grpc,
        ]
        .into_iter()
        .flatten()
        {
            if p == 0 || used.contains(&p) {
                return Err("Use distinct nonzero OTLP ports separate from the scrape port.");
            }
            used.push(p);
        }
        if self.inputs.agy_headless.is_some() && self.inputs.agy.is_some() {
            return Err("Select one Antigravity representation per profile.");
        }
        if self.inputs.agy.is_some() != self.inputs.conversation.is_some()
            || self
                .inputs
                .conversation
                .as_deref()
                .is_some_and(|s| s.trim().is_empty() || s.len() > 128)
        {
            return Err("Select a conversation alias with the agy source.");
        }
        let count = self.inputs.claude.len()
            + usize::from(self.inputs.codex.is_some())
            + usize::from(self.inputs.agy.is_some() || self.inputs.agy_headless.is_some());
        if self.watch.claude_root.is_some() && !self.inputs.claude.is_empty()
            || self.watch.codex_root.is_some() && self.inputs.codex.is_some()
            || self.watch.agy_root.is_some()
                && (self.inputs.agy.is_some() || self.inputs.agy_headless.is_some())
        {
            return Err("Choose files or one watch root per provider.");
        }
        if count > 32
            || (count == 0
                && !native
                && self.claude_session_dir.is_none()
                && self.opencode_db.is_none()
                && self.opencode_quota_dir.is_none()
                && self.watch.selected().next().is_none())
        {
            return Err(
                "Select a watch root, up to 32 files, Claude sessions, an OpenCode database, Go quota or a native receiver.",
            );
        }
        let credential = |path: &Option<PathBuf>| {
            path.as_deref()
                .map(Bearer::read)
                .transpose()
                .map_err(|_| "Check private token file ownership, permissions and length.")
        };
        let access = Access {
            prices: crate::prices::Book::load(self.prices.as_deref())?,
            receiver: credential(&self.receiver_token_file)?,
            scrape: credential(&self.scrape_token_file)?,
        };
        if self.dashboard && access.scrape.is_none() {
            return Err("Use a private scrape token for the dashboard.");
        }
        if access.receiver.is_some() && access.receiver == access.scrape {
            return Err("Use separate scrape and receiver credentials.");
        }
        Ok(access)
    }

    pub async fn doctor(self) -> Check<()> {
        let access = self.validate()?;
        let mut ok = true;
        let native = access.receiver.map_or("disabled", |_| {
            self.native_mapping.unwrap_or_default().agent().name()
        });
        crate::cli::line(format_args!(
            "config valid=true scrape_auth={} native_writer={native}",
            access.scrape.is_some()
        ))?;
        if let Some(dir) = &self.claude_session_dir {
            let readable = crate::sessions::readable(dir);
            crate::cli::line(format_args!("sessions readable={readable}"))?;
            ok &= readable;
        }
        let preview = crate::state::State::preview(&self.state_dir).await;
        let state = match &preview {
            Ok(Some(_)) => "private-v1",
            Ok(None) => "new",
            Err(_) => {
                ok = false;
                "unsafe-or-incompatible"
            }
        };
        crate::cli::line(format_args!("state={state}"))?;
        if let Some(dir) = &self.forecast_dir {
            let valid = preview.is_ok_and(|secret| {
                crate::quota::forecast::Recorder::preview(
                    dir,
                    self.forecast_profile.as_deref(),
                    secret.as_ref(),
                )
                .is_ok()
            });
            crate::cli::line(format_args!("forecast compatible={valid}"))?;
            ok &= valid;
        }
        for source in crate::quota::status::sources(&self) {
            let valid = source.readable();
            crate::cli::line(format_args!(
                "{} quota readable={valid}",
                source.agent.name()
            ))?;
            ok &= valid;
        }
        if let Some(db) = &self.opencode_db {
            let status = crate::opencode::inspect(db).await;
            crate::cli::line(format_args!("opencode database status={status}"))?;
            ok &= status == "supported";
        }
        for (agent, path) in self.watch.selected() {
            let check = crate::watch::inspect(agent, path);
            match check {
                Ok(count) => crate::cli::line(format_args!(
                    "{} root readable=true files={count}",
                    agent.name()
                ))?,
                Err(status) => {
                    crate::cli::line(format_args!(
                        "{} root readable=false status={status}",
                        agent.name()
                    ))?;
                    ok = false;
                }
            }
        }
        for (agent, path, _) in self.inputs.paths() {
            let readable = reader::open(&path).is_ok();
            crate::cli::line(format_args!("{} readable={readable}", agent.name()))?;
            ok &= readable;
        }
        for (name, port) in [("http", self.otlp_http), ("grpc", self.otlp_grpc)] {
            if let Some(port) = port {
                let reachable = matches!(
                    tokio::time::timeout(
                        Duration::from_secs(1),
                        tokio::net::TcpStream::connect(("127.0.0.1", port))
                    )
                    .await,
                    Ok(Ok(_))
                );
                crate::cli::line(format_args!("destination={name} tcp_reachable={reachable}"))?;
                ok &= reachable;
            }
        }
        ok.then_some(())
            .ok_or("Check source access, state permissions, forecast profile and local collector availability.")
    }
}

#[derive(Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "Clap validates incompatible combinations of these CLI switches"
)]
pub struct Configure {
    #[arg(value_enum)]
    agent: Agent,
    #[arg(long, default_value = "exporter.toml")]
    config: PathBuf,
    /// Passive input file relative to the configuration directory.
    #[arg(
        long,
        required_unless_present_any = ["rollback", "watch"],
        conflicts_with = "rollback"
    )]
    source: Option<PathBuf>,
    /// Follow the standard session directory for this agent.
    #[arg(long, conflicts_with_all = ["source", "conversation", "rollback"])]
    watch: bool,
    /// Local conversation alias for an interactive agy source.
    #[arg(long, conflicts_with = "rollback")]
    conversation: Option<String>,
    /// Explicit preview. This is the default.
    #[arg(long, conflicts_with = "apply")]
    dry_run: bool,
    /// Switch the exporter configuration. No provider settings are modified.
    #[arg(long)]
    apply: bool,
    /// Restore the previous exporter config if the applied version is unchanged.
    #[arg(long)]
    rollback: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Previous {
    agent: Agent,
    original: String,
    installed_hash: String,
}

impl Configure {
    fn lock_directory(parent: &Path) -> crate::Result<std::fs::File> {
        let dir = reader::directory(parent)?;
        let meta = dir.metadata()?;
        if meta.uid() != rustix::process::getuid().as_raw() || meta.mode() & 0o022 != 0 {
            return Err("unsafe configuration directory".into());
        }
        dir.try_lock()?;
        Ok(dir)
    }

    pub fn run(self) -> crate::Result<()> {
        let parent = self
            .config
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = Self::lock_directory(parent)?;
        let original = access::private_text(&self.config, 65536)?;
        let mut current: Serve = toml::from_str(&original)?;
        let mut side = self.config.as_os_str().to_owned();
        side.push(".rollback");
        let backup = PathBuf::from(side);
        let action = if self.rollback { "restore" } else { "select" };
        let next = if self.rollback {
            let previous: Previous =
                serde_json::from_str(&access::private_text(&backup, 512 * 1024)?)?;
            if previous.agent != self.agent
                || previous.installed_hash != blake3::hash(original.as_bytes()).to_hex().as_str()
            {
                return Err("changed configuration".into());
            }
            let _: Serve = toml::from_str(&previous.original)?;
            previous.original
        } else {
            if current.receiver_token_file.is_some()
                && current.native_mapping.unwrap_or_default().agent() == self.agent
            {
                return Err("native writer selected".into());
            }
            if self.watch {
                current.watch.select_default(self.agent)?;
            } else {
                let source = self.source.ok_or("source required")?;
                reader::open(&parent.join(&source))?;
                if self.conversation.is_some() != (self.agent == Agent::Agy) {
                    return Err("check conversation".into());
                }
                match self.agent {
                    Agent::Claude => {
                        if current.inputs.claude.contains(&source) {
                            return Err("already selected".into());
                        }
                        current.inputs.claude.push(source);
                    }
                    Agent::Gemini => return Err("Gemini requires native OTLP.".into()),
                    Agent::Opencode => return Err("Select an explicit database".into()),
                    Agent::Codex => current.inputs.codex = Some(source),
                    Agent::Agy => {
                        current.inputs.agy = Some(source);
                        current.inputs.conversation = self.conversation;
                    }
                }
            }
            let text = toml::to_string_pretty(&current)?;
            if text.len() > 65536 {
                return Err("too large".into());
            }
            resolve(&self.config, &text)?.validate()?;
            if backup.try_exists()? {
                return Err("retain or roll back existing change first".into());
            }
            text
        };
        if self.apply {
            let mut temp = tempfile::NamedTempFile::new_in(parent)?;
            temp.write_all(next.as_bytes())?;
            temp.as_file().sync_all()?;
            if access::private_text(&self.config, 65536)? != original {
                return Err("concurrent change".into());
            }
            if !self.rollback {
                let previous = Previous {
                    agent: self.agent,
                    original,
                    installed_hash: blake3::hash(next.as_bytes()).to_hex().to_string(),
                };
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&backup)?;
                serde_json::to_writer(&mut file, &previous)?;
                file.sync_all()?;
                dir.sync_all()?;
            }
            temp.persist(&self.config)?;
            dir.sync_all()?;
            if self.rollback {
                std::fs::remove_file(backup)?;
                dir.sync_all()?;
            }
        }
        crate::cli::receipt(
            self.apply,
            serde_json::json!({"agent":self.agent,"mode":"passive","action":action,
            "applied":self.apply,"provider_settings_changed":false,"restart_required":self.apply}),
        )?;
        Ok(())
    }
}
