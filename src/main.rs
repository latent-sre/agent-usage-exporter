// Source data and exporter failures must not panic the long-running process.
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod access;
mod config;
mod dashboard;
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
mod state;
mod tokens;
mod watch;

use axum::{Router, routing::get};
use clap::{Parser, Subcommand};
use config::{Inputs, Serve};
use metrics::Metrics;
use opentelemetry::metrics::MeterProvider;
use opentelemetry_sdk::{
    Resource,
    metrics::{PeriodicReader, SdkMeterProvider},
};
use otlp::Transport;
use prometheus::{Encoder, Registry, TextEncoder};
use provider::Agent;
use reader::{FileRole, Source};
use state::State;
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpListener;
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
    /// Print the OpenAPI document for the private reporting endpoint.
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
        /// An explicit OpenCode SQLite file, relative to the configuration directory.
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
    /// Read one OpenCode Go usage response from stdin. Never reads an API key.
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
            let _ = e.print();
            return ExitCode::SUCCESS;
        }
        Err(_) => {
            eprintln!("Invalid arguments. See agent-usage-exporter --help.");
            return ExitCode::FAILURE;
        }
    };
    match run(cli.command).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
async fn run(command: Command) -> std::result::Result<(), &'static str> {
    let mut args = match command {
        Command::Forecast(args) => return args.run().map_err(|_| "Check private forecast history and observation fields."),
        Command::Correct(args) => {
            return args.run().await.map_err(|_| {
                "Check event reference, current revision and correction."
            });
        }
        Command::Sync(args) => {
            return args.run().await.map_err(|_| {
                "Sync incomplete. Check hybrid settings, schema, receipts and destination. Retry to drain pending work."
            });
        }
        Command::UpgradeHistory(args) => {
            return args.run().await.map_err(|_| "Upgrade failed. Check the existing store and both version markers.");
        }
        Command::Verify(args) => {
            return args.verify().await.map_err(|_| {
                "History verification failed. Check the selected scope, schema and revision evidence."
            });
        }
        Command::Backup(args)|Command::Restore(args) => {
            return args.run().await.map_err(|_| {
                "Snapshot failed. Use a private empty destination and verify source history."
            });
        }
        Command::Migrate(args) => {
            return args.run().await.map_err(|_| {
                "Migration incomplete. Keep the original writer and compare the selected scopes before retrying."
            });
        }
        Command::RetireSource(args) => {
            return args.run().await.map_err(|_| "Check the original scope, exact source selection, complete scan and retirement preview.");
        }
        Command::Retention(args) => {
            return args.run().await.map_err(|_| {
                "Retention failed. Check scope, storage space and pending deliveries."
            });
        }
        Command::Api(args) => {
            return args.run().await.map_err(|_| {
                "Check the private report token, scope, history and date range of 1 to 31 days."
            });
        }
        Command::Openapi => {
            print!("{}",include_str!("../docs/openapi.json"));
            return Ok(());
        }
        Command::TrustDataLicense => {
            print!("{}", include_str!("history/webpki-roots.LICENSE"));
            return Ok(());
        }
        Command::Demo{directory} => {
            return history::demo(directory).await.map_err(|_| {
                "Demo failed. Use a new private directory with sufficient space."
            });
        }
        Command::Import(args) => return args.run(false).await.map_err(
            |_| "Import stopped. Check whole-second time bounds, source access, protected history, queue capacity, credentials and schema.",
        ),
        Command::Scan(args) => {
            return args
                .run(true)
                .await
                .map_err(|_| "Check whole-second time bounds, source selection and access.");
        }
        Command::Report(args) => {
            return args
                .run(false)
                .await
                .map_err(|_| "Check history access, schema, time zone and interval.");
        }
        Command::Explain(args) => {
            return args
                .run(true)
                .await
                .map_err(|_| "Check history access, schema, time zone and interval.");
        }
        Command::Discover { defaults, inputs } => {
            if defaults {
                watch::discover();
                return Ok(());
            }
            let paths = inputs.paths();
            let mut ok = !paths.is_empty();
            for (agent, path, _) in paths {
                let readable = reader::open(&path).is_ok();
                println!("{} readable={readable}", agent.name());
                ok &= readable;
            }
            return ok
                .then_some(())
                .ok_or("Select readable regular files without symlinks.");
        }
        Command::Init { config, watch, inputs, opencode_db } => return config::init(&config, inputs, watch, opencode_db),
        Command::Configure(args) => {
            return args.run().map_err(|_| {
                "Check source, provider mode and private config. Preserve existing rollback and concurrent edits."
            });
        }
        Command::ClaudeQuota {directory} => return quota::status::capture::<quota::claude::Snapshot>(&directory,None)
            .map_err(|_| "Check Claude status line input and private quota directory."),
        Command::AgyQuota {directory} => return quota::status::capture::<quota::agy::Snapshot>(&directory,None)
            .map_err(|_| "Check Antigravity status line input and private quota directory."),
        Command::OpencodeQuota {directory, observed_at} => return quota::status::capture::<quota::opencode::Snapshot>(&directory,Some(&observed_at))
            .map_err(|_| "Check Go input, observation time and private directory. Valid meters may have updated."),
        Command::ConfigSchema => return config::schema(),
        Command::Doctor { config } => return config::load(&config)?.doctor().await,
        Command::Serve(args) => match &args.config {
            Some(path) => config::load(path)?,
            None => *args,
        },
    };
    let access = args.validate()?;
    let paths = std::mem::take(&mut args.inputs).paths();
    let ports = [args.receive_http, args.receive_grpc];
    let mapping = args.native_mapping.unwrap_or_default();
    let native = access.receiver.map(|_| mapping.agent());
    let mut state = State::open(&args.state_dir).await.map_err(
        |_| "Cannot open private state. Check ownership, permissions, schema and writer lock.",
    )?;
    let mut sources = Vec::new();
    for (agent, path, scope) in paths {
        sources.push(
            Source::load(agent, path, &scope, &mut state)
                .await
                .map_err(|_| "Cannot load checkpoint.")?,
        );
    }
    let listener = TcpListener::bind(("127.0.0.1", args.port))
        .await
        .map_err(|_| "Scrape port unavailable.")?;
    let addr = listener.local_addr().map_err(|_| "No listener.")?;
    let registry = Registry::new();
    let prom = opentelemetry_prometheus::exporter()
        .with_registry(registry.clone())
        .without_units()
        .without_target_info()
        .scope_info_enabled(false)
        .build()
        .map_err(|_| "Cannot configure Prometheus.")?;
    let mut builder = SdkMeterProvider::builder()
        .with_resource(Resource::builder_empty().build())
        .with_reader(prom);
    let observer = output::Observer::default();
    let destinations = [
        (args.otlp_http, Transport::Http),
        (args.otlp_grpc, Transport::Grpc),
    ];
    for (port, transport) in destinations {
        if let Some(port) = port {
            if port == 0 || port == addr.port() || args.otlp_http == args.otlp_grpc {
                return Err("Select distinct OTLP and scrape ports.");
            }
            let sink = output::Sink::new(
                port,
                transport,
                observer.clone(),
                args.queue_points as usize,
            )
            .map_err(|_| "Cannot configure OTLP.")?;
            builder = builder.with_reader(
                PeriodicReader::builder(sink)
                    .with_interval(Duration::from_millis(args.export_ms))
                    .build(),
            );
        }
    }
    let mut quota_sources: Vec<_> = quota::status::sources(&args).collect();
    let sdk = builder.build();
    let meter = sdk.meter("agent-usage-exporter");
    let metrics = Arc::new(Metrics::new(
        &meter,
        quota::Quota::register(&meter, &args),
        access.prices,
    ));
    let mut servers = tokio::task::JoinSet::new();
    if let Some(auth) = access.receiver {
        metrics.enable_source(mapping.agent(), true, false);
        receiver::start(
            ports,
            mapping,
            auth,
            state.secret,
            &meter,
            metrics.clone(),
            &mut servers,
        )
        .await
        .map_err(|_| "Check OTLP receiver ports and private token file.")?;
    }
    observer.attach(&metrics);
    for (port, transport) in destinations {
        if port.is_some() {
            metrics.enable_destination(transport.name(), args.queue_points);
        }
    }
    let mut directories: Vec<_> = args.watch.selected().map(watch::Directory::new).collect();
    for dir in &directories {
        metrics.enable_source(dir.agent, native == Some(dir.agent), true);
        metrics.scan(dir.agent, 0, 0, 0, 0, &Default::default());
    }
    for source in &sources {
        metrics.enable_source(source.agent(), native == Some(source.agent()), true);
        if let Some(version) = source.version() {
            metrics.version(source.agent(), version)
        }
        metrics.scan(source.agent(), 0, 0, 0, 0, &Default::default())
    }
    let mut opencode = args.opencode_db.map(opencode::Source::new);
    if opencode.is_some() {
        metrics.enable_source(Agent::Opencode, false, true);
        metrics.scan(Agent::Opencode, 0, 0, 0, 0, &Default::default());
    }
    if opencode.is_none() && args.opencode_quota_dir.is_some() {
        metrics.enable_source(Agent::Opencode, false, false);
    }
    let ready = Arc::new(AtomicBool::default());
    let check_ready = ready.clone();
    let dashboard_registry = registry.clone();
    let app = Router::new()
        .route("/healthz", get(|| async { "ok\n" }))
        .route(
            "/readyz",
            get(move || async move {
                if check_ready.load(Ordering::Relaxed) {
                    axum::http::StatusCode::OK
                } else {
                    axum::http::StatusCode::SERVICE_UNAVAILABLE
                }
            }),
        )
        .route(
            "/metrics",
            get(move |headers: axum::http::HeaderMap| async move {
                if access.scrape.is_some_and(|auth| {
                    !auth.accepts(headers.get("authorization").map(|v| v.as_bytes()))
                }) {
                    return Err(axum::http::StatusCode::UNAUTHORIZED);
                }
                let mut bytes = Vec::new();
                TextEncoder::new()
                    .encode(&registry.gather(), &mut bytes)
                    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)?;
                Ok::<_, axum::http::StatusCode>((
                    [("content-type", "text/plain; version=0.0.4; charset=utf-8")],
                    bytes,
                ))
            }),
        );
    let mut recorder = args
        .forecast_dir
        .as_deref()
        .map(|dir| {
            quota::forecast::Recorder::open(
                dir,
                args.quota_ttl,
                args.forecast_profile.as_deref(),
                &state.secret,
            )
        })
        .transpose()
        .map_err(|_| "Check the dedicated forecast directory, permissions and profile binding.")?;
    let recording = meter
        .u64_gauge("ai_forecast_recorder_up")
        .with_unit("1")
        .build();
    if recorder.is_some() {
        recording.record(1, &[]);
    }
    let app = match (args.forecast_dir, access.scrape) {
        (Some(dir), Some(auth)) => quota::forecast::route(app, dir, auth, args.quota_ttl),
        _ => app,
    };
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "Cannot handle shutdown.")?;
    servers.spawn(async move {
        let app = match (args.dashboard, access.scrape) {
            (true, Some(auth)) => dashboard::live(app, dashboard_registry, auth),
            _ => app,
        };
        let _ = axum::serve(listener, app).await;
    });
    println!("http://{addr}/metrics");
    let mut next_discovery = std::time::Instant::now();
    let mut recovering = true;
    loop {
        if std::time::Instant::now() >= next_discovery {
            for source in &mut quota_sources {
                source.poll(&metrics);
            }
            for dir in &mut directories {
                dir.healthy = dir.refresh(&mut state).await.is_ok();
            }
            if let (Some(out), Some(quota)) = (&mut recorder, &metrics.quota)
                && tokio::task::block_in_place(|| out.record(quota)).is_err()
            {
                eprintln!(
                    "Quota history stopped. Check permissions, free space and the 4 MiB limit."
                );
                recording.record(0, &[]);
                recorder = None;
            }
            next_discovery =
                std::time::Instant::now() + Duration::from_millis(args.poll_ms.max(1000));
        }
        let mut busy = false;
        let mut more_recovery = false;
        // Keep the last read result between polls. A balance can expire
        // normally while its configured snapshot remains readable.
        let mut usable = quota_sources.iter().all(|source| source.healthy);
        for agent in [Agent::Claude, Agent::Codex, Agent::Agy] {
            let directory = directories.iter_mut().find(|d| d.agent == agent);
            let mut enabled = directory.is_some();
            let mut healthy = directory.as_ref().is_none_or(|d| d.healthy);
            // Hold newly copied sources while earlier checkpoints advance.
            // An unreadable source cannot indefinitely stall other readers.
            let resume_first = recovering
                && (sources.iter().any(|s| s.agent() == agent && s.resuming())
                    || directory
                        .as_ref()
                        .is_some_and(|d| d.sources.values().any(Source::resuming)));
            let watched = directory.into_iter().flat_map(|d| d.sources.values_mut());
            let role = if native == Some(agent) {
                FileRole::Diagnostics
            } else {
                FileRole::Writer
            };
            let mut valid = true;
            let mut discovered = 0;
            let mut tracked = 0;
            for source in sources
                .iter_mut()
                .filter(|s| s.agent() == agent)
                .chain(watched)
            {
                enabled = true;
                // Discovery describes the selected set even if a poll fails.
                discovered += 1;
                if resume_first && !source.resuming() {
                    tracked += u64::from(source.tracked());
                    busy = true;
                    healthy = false;
                    continue;
                }
                match source.poll(&mut state, &metrics, role).await {
                    Ok(ready) => {
                        valid &= source.valid();
                        busy |= !ready;
                        more_recovery |= !ready && source.resuming();
                        healthy &= ready
                    }
                    Err(_) => {
                        healthy = false;
                    }
                }
                tracked += u64::from(source.tracked());
            }
            if enabled {
                usable &= healthy;
                metrics.health(
                    agent,
                    healthy,
                    valid,
                    discovered,
                    tracked,
                    native == Some(agent),
                )
            }
        }
        if let Some(source) = &mut opencode {
            let status = source.poll(&mut state, &metrics).await;
            usable &= status.ready;
            busy |= status.more;
        }
        recovering &= more_recovery;
        ready.store(usable, Ordering::Relaxed);
        // Each busy reader made progress on a bounded page or yielded to
        // a recovering peer. Give other tasks a turn without a timer per page.
        let next_pass = async {
            if busy {
                tokio::task::yield_now().await;
            } else {
                tokio::time::sleep(Duration::from_millis(args.poll_ms)).await;
            }
        };
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            _ = term.recv() => break,
            _ = servers.join_next() => return Err("Listener failed."),
            _ = next_pass => {}
        }
    }
    servers.shutdown().await;
    observer.begin_shutdown();
    tokio::task::spawn_blocking(move || sdk.shutdown())
        .await
        .map_err(|_| "Shutdown failed.")?
        .map_err(|_| "Final export failed.")
}
