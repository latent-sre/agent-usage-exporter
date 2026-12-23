// Source data and exporter failures must not panic the long-running process.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::print_stdout,
        clippy::print_stderr
    )
)]

mod access;
mod cli;
mod config;
mod dashboard;
mod executions;
mod history;
mod mapping;
mod metrics;
mod opencode;
mod otlp;
mod output;
mod prices;
mod provider;
mod quota;
mod reader;
mod receiver;
mod service;
mod sessions;
mod state;
mod terminal;
mod tokens;
mod watch;

use clap::{Parser, Subcommand};
use config::{Inputs, Serve};
use provider::Agent;
use std::{
    path::PathBuf,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Capture one Claude Code status line from stdin in private session storage.
    ClaudeSession(sessions::Capture),
    /// Compare session samples by workload, model and CLI version.
    Sessions(sessions::Report),
    /// Summarize measured turn latency, outcomes and tool activity offline.
    Executions(executions::Report),
    /// Exercise a synthetic month with two offline replicas. Requires no provider login.
    Demo {
        /// Keep the fixture, report store and live configuration in an empty private directory.
        #[arg(long)]
        directory: Option<PathBuf>,
    },
    /// Read selected files without writing state. Counts candidates before cross-file reconciliation.
    Scan(Box<history::Import>),
    /// Import normalized historical facts without changing live metrics.
    Import(Box<history::Import>),
    /// Compare a verified scope with a fresh, isolated import of the selected sources.
    RecheckHistory(Box<history::Recheck>),
    /// Summarize reconciled usage across a half-open interval.
    Report(Box<history::Report>),
    /// Include private event references and revision evidence.
    Explain(Box<history::Report>),
    /// Preview or confirm the last complete scan of a retired input.
    RetireSource(Box<history::RetireSource>),
    /// Preview or apply a revision to a private event.
    Correct(Box<history::Correct>),
    /// Drain a hybrid history outbox to its configured PostgreSQL account.
    Sync(Box<history::Sync>),
    /// Check revision fingerprints, projections and pending deliveries.
    Verify(Box<history::Storage>),
    /// Preview or apply the database-wide history format upgrade after backup.
    UpgradeHistory(Box<history::Upgrade>),
    /// Snapshot the whole local history directory and verify the selected scope.
    Backup(Box<history::Backup>),
    /// Restore a snapshot into a separate empty history directory.
    Restore(Box<history::Backup>),
    /// Preview or copy normalized revisions between SQLite and PostgreSQL.
    Migrate(Box<history::Migrate>),
    /// Preview or enforce a cutoff on the selected account and optional project.
    Retention(Box<history::Retention>),
    /// Serve one authenticated daily report for one fixed account and date range.
    Api(Box<history::Api>),
    /// Print the `OpenAPI` document for the private reporting endpoint.
    Openapi,
    /// Show the agreement for the bundled TLS trust data.
    TrustDataLicense,
    /// Check explicit files or inspect standard session roots without reading contents.
    Discover {
        /// Look for the three supported session layouts. No sources are enabled.
        #[arg(long, exclusive = true)]
        defaults: bool,
        #[command(flatten)]
        inputs: Inputs,
    },
    /// Create a private TOML config without touching provider files.
    Init {
        #[arg(long, default_value = "exporter.toml")]
        config: PathBuf,
        /// Select a standard session directory. Repeat for multiple agents.
        #[arg(long, value_enum)]
        watch: Vec<Agent>,
        /// An explicit `OpenCode` SQLite file, relative to the configuration directory.
        #[arg(long)]
        opencode_db: Option<PathBuf>,
        #[command(flatten)]
        inputs: Inputs,
    },
    /// Preview, apply or roll back a passive provider integration.
    Configure(config::Configure),
    /// Validate configuration, source permissions and local collector connections.
    Doctor {
        #[arg(long, default_value = "exporter.toml")]
        config: PathBuf,
    },
    /// Print quota and process usage from the authenticated loopback dashboard.
    Status(terminal::Status),
    /// Compare local inference throughput, measured energy and cost scenarios offline.
    Energy(prices::energy::Report),
    /// Read Claude Code status line JSON from stdin. Save only subscription quota.
    ClaudeQuota {
        /// Dedicated private directory shared with serve --claude-quota-dir.
        #[arg(long)]
        directory: PathBuf,
    },
    /// Estimate exhaustion from a private local quota observation history.
    Forecast(quota::forecast::Forecast),
    /// Read Antigravity CLI status line JSON from stdin. Save only known quota buckets.
    AgyQuota {
        /// Dedicated private directory shared with serve --agy-quota-dir.
        #[arg(long)]
        directory: PathBuf,
    },
    /// Read one `OpenCode` Go usage response from stdin. Never reads an API key.
    OpencodeQuota {
        /// Trusted response Date header or RFC 3339 fetch time. Never use the replay time.
        #[arg(long)]
        observed_at: String,
        #[arg(long)]
        directory: PathBuf,
    },
    /// Print the JSON Schema for TOML configuration.
    ConfigSchema,
    /// Collect new usage and serve loopback metrics.
    Serve(Box<Serve>),
}

#[tokio::main(worker_threads = 2)]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e) if !e.use_stderr() => {
            return match e.print() {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    cli::warn(cli::Diagnostic::Write(error).into());
                    ExitCode::FAILURE
                }
            };
        }
        Err(_) => {
            cli::warn("Invalid arguments. See agent-usage-exporter --help.");
            return ExitCode::FAILURE;
        }
    };
    match run(cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            cli::warn(reason);
            ExitCode::FAILURE
        }
    }
}

async fn run(command: Command) -> std::result::Result<(), &'static str> {
    use cli::finish;
    use quota::status::capture;
    const REPORT: &str = "Check history access, schema, time zone and interval.";
    match command {
        Command::Executions(args) => finish(args.run(), "Check execution format, measurement bounds and input permissions."),
        Command::Status(args) => finish(args.run().await, "Check the local dashboard and private scrape token."),
        Command::Energy(args) => finish(args.run(), "Check the private measurement file, units, coverage and price bounds."),
        Command::Forecast(args) => finish(
            args.run(),
            "Check private forecast history and observation fields.",
        ),
        Command::Correct(args) => finish(
            args.run().await,
            "Check event reference, current revision and correction.",
        ),
        Command::Sync(args) => finish(
            args.run().await,
            "Sync incomplete. Check hybrid settings, schema, receipts and destination. Retry to drain pending work.",
        ),
        Command::UpgradeHistory(args) => finish(
            args.run().await,
            "Upgrade failed. Check the existing store and both version markers.",
        ),
        Command::Verify(args) => args.verify().await,
        Command::RecheckHistory(args) => finish(
            args.run().await,
            "History recheck failed. Verify the stored scope, selected inputs and private scratch space. Use a separate empty destination.",
        ),
        Command::Backup(args) | Command::Restore(args) => finish(
            args.run().await,
            "Snapshot failed. Use a private empty destination and verify source history.",
        ),
        Command::Migrate(args) => finish(
            args.run().await,
            "Migration incomplete. Keep the original writer and compare the selected scopes before retrying.",
        ),
        Command::RetireSource(args) => finish(
            args.run().await,
            "Check the original scope, exact source selection, complete scan and retirement preview.",
        ),
        Command::Retention(args) => finish(
            args.run().await,
            "Retention failed. Check scope, storage space and pending deliveries.",
        ),
        Command::Api(args) => finish(
            args.run().await,
            "Check the private report token, scope, history and date range of 1 to 31 days.",
        ),
        Command::Openapi => cli::text(include_str!("../docs/openapi.json")).map_err(Into::into),
        Command::TrustDataLicense => {
            cli::text(include_str!("history/webpki-roots.LICENSE")).map_err(Into::into)
        }
        Command::Demo { directory } => finish(
            history::demo(directory).await,
            "Demo failed. Use a new private directory with sufficient space.",
        ),
        Command::Import(args) => finish(
            args.run(false).await,
            "Import stopped. Check whole-second time bounds, source access, protected history, queue capacity, credentials and schema.",
        ),
        Command::Scan(args) => finish(
            args.run(true).await,
            "Check whole-second time bounds, source selection and access.",
        ),
        Command::Report(args) => finish(args.run(false).await, REPORT),
        Command::Explain(args) => finish(args.run(true).await, REPORT),
        Command::Discover { defaults: true, .. } => watch::discover(),
        Command::Discover { inputs, .. } => inputs.discover(),
        Command::Init {
            config,
            watch,
            inputs,
            opencode_db,
        } => config::init(&config, inputs, watch, opencode_db),
        Command::Configure(args) => finish(
            args.run(),
            "Check source, provider mode and private config. Preserve existing rollback and concurrent edits.",
        ),
        Command::ClaudeQuota { directory } => capture::<quota::claude::Snapshot>(&directory, None)
            .map_err(|_| "Check Claude status line input and private quota directory."),
        Command::AgyQuota { directory } => capture::<quota::agy::Snapshot>(&directory, None)
            .map_err(|_| "Check Antigravity status line input and private quota directory."),
        Command::OpencodeQuota {
            directory,
            observed_at,
        } => capture::<quota::opencode::Snapshot>(&directory, Some(&observed_at))
            .map_err(|_| "Check Go input, observation time and private directory. Valid meters may have updated."),
        Command::ClaudeSession(args) => finish(args.run(), "Check status line fields, session ordering and dedicated private storage (4 MiB maximum)."),
        Command::Sessions(args) => finish(args.run(), "Check the private session recording and its format."),
        Command::ConfigSchema => config::schema(),
        Command::Doctor { config } => config::load(&config)?.doctor().await,
        Command::Serve(args) => {
            let settings = match &args.config {
                Some(path) => config::load(path)?,
                None => *args,
            };
            service::serve(settings).await
        }
    }
}
