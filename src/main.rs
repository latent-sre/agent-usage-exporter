// Source data and exporter failures must not panic the long-running process.
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod metrics;
mod output;
mod provider;
mod reader;
mod receiver;
mod state;
mod tokens;

use axum::{Router, routing::get};
use clap::{Args, Parser, Subcommand};
use metrics::Metrics;
use opentelemetry::metrics::MeterProvider;
use opentelemetry_sdk::{
    Resource,
    metrics::{PeriodicReader, SdkMeterProvider},
};
use prometheus::{Encoder, Registry, TextEncoder};
use provider::Agent;
use reader::Source;
use state::State;
use std::{
    path::PathBuf,
    process::ExitCode,
    sync::Arc,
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
    /// Check explicitly selected JSONL files without reading their contents.
    Discover(Inputs),
    /// Collect new usage and serve loopback metrics.
    Serve(Serve),
}
#[derive(Args)]
struct Inputs {
    /// Claude Code session JSONL. Repeat for copied or concurrent sessions.
    #[arg(long)]
    claude: Vec<PathBuf>,
    /// Codex JSONL with session metadata and running totals.
    #[arg(long)]
    codex: Option<PathBuf>,
    /// Antigravity interactive transcript JSONL.
    #[arg(long, requires = "conversation")]
    agy: Option<PathBuf>,
    /// Stable local conversation alias for agy step deduplication.
    #[arg(long, requires = "agy")]
    conversation: Option<String>,
}
impl Inputs {
    fn paths(self) -> Vec<(Agent, PathBuf, String)> {
        let mut paths = Vec::new();
        for (agent, files) in [
            (Agent::Claude, self.claude),
            (Agent::Codex, self.codex.into_iter().collect()),
        ] {
            paths.extend(files.into_iter().map(|p| (agent, p, String::new())));
        }
        if let (Some(p), Some(id)) = (self.agy, self.conversation) {
            paths.push((Agent::Agy, p, id))
        }
        paths
    }
}
#[derive(Args)]
struct Serve {
    #[command(flatten)]
    inputs: Inputs,
    /// Dedicated private directory per local profile.
    #[arg(long)]
    state_dir: PathBuf,
    /// Prometheus loopback port. Zero selects an ephemeral port.
    #[arg(long, default_value_t = 9108)]
    port: u16,
    #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u64).range(50..=60000))]
    poll_ms: u64,
    /// Local HTTP/protobuf collector port.
    #[arg(long)]
    otlp_http: Option<u16>,
    /// Local gRPC collector port.
    #[arg(long)]
    otlp_grpc: Option<u16>,
    #[arg(long,default_value_t=5000,value_parser=clap::value_parser!(u64).range(100..=60000))]
    export_ms: u64,
    /// Maximum queued and in-flight OTLP points for each destination.
    #[arg(long,default_value_t=1024,value_parser=clap::value_parser!(u32).range(32..=65536))]
    queue_points: u32,
    /// Select native Claude token sums over loopback OTLP HTTP/protobuf.
    #[arg(long, requires = "receiver_token_file")]
    receive_http: Option<u16>,
    /// Select native Claude token sums over loopback OTLP gRPC.
    #[arg(long, requires = "receiver_token_file")]
    receive_grpc: Option<u16>,
    /// Private file containing the receiver bearer token.
    #[arg(long)]
    receiver_token_file: Option<PathBuf>,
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
            eprintln!("Invalid arguments. See ai-exporter --help.");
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
    let args = match command {
        Command::Discover(inputs) => {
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
        Command::Serve(args) => args,
    };
    let paths = args.inputs.paths();
    if paths
        .iter()
        .any(|(a, _, s)| *a == Agent::Agy && s.trim().is_empty())
    {
        return Err("A conversation alias is required.");
    }
    let ports = [args.receive_http, args.receive_grpc];
    let native = ports.iter().any(Option::is_some);
    if native != args.receiver_token_file.is_some()
        || ports
            .iter()
            .flatten()
            .any(|p| *p == 0 || Some(*p) == args.otlp_http || Some(*p) == args.otlp_grpc)
    {
        return Err("Use distinct receiver and export ports and a private receiver token file.");
    }
    if (paths.is_empty() && !native) || paths.len() > 32 {
        return Err("Select 1 to 32 files.");
    }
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
    for (port, grpc) in [(args.otlp_http, false), (args.otlp_grpc, true)] {
        if let Some(port) = port {
            if port == 0 || port == addr.port() || args.otlp_http == args.otlp_grpc {
                return Err("Select distinct OTLP and scrape ports.");
            }
            let sink = output::Sink::new(port, grpc, observer.clone(), args.queue_points as usize)
                .map_err(|_| "Cannot configure OTLP.")?;
            builder = builder.with_reader(
                PeriodicReader::builder(sink)
                    .with_interval(Duration::from_millis(args.export_ms))
                    .build(),
            );
        }
    }
    let sdk = builder.build();
    let meter = sdk.meter("agent-usage-exporter");
    let metrics = Arc::new(Metrics::new(&meter));
    let mut servers = tokio::task::JoinSet::new();
    if let Some(path) = args.receiver_token_file {
        receiver::start(
            ports,
            &path,
            state.secret,
            &meter,
            metrics.clone(),
            &mut servers,
        )
        .await
        .map_err(|_| "Check OTLP receiver ports and private token file.")?;
    }
    let _ = observer.set(Arc::downgrade(&metrics));
    if args.otlp_http.is_some() {
        metrics.enable_destination("http", args.queue_points)
    }
    if args.otlp_grpc.is_some() {
        metrics.enable_destination("grpc", args.queue_points)
    }
    for source in &sources {
        metrics.scan(source.agent(), 0, 0, 0, 0, 0)
    }
    let app = Router::new().route(
        "/metrics",
        get(move || async move {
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
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "Cannot handle shutdown.")?;
    servers.spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    println!("http://{addr}/metrics");
    loop {
        let mut busy = false;
        for agent in [Agent::Claude, Agent::Codex, Agent::Agy] {
            let mut enabled = false;
            let mut healthy = true;
            for source in sources.iter_mut().filter(|s| s.agent() == agent) {
                enabled = true;
                match source
                    .poll(&mut state, &metrics, !(native && agent == Agent::Claude))
                    .await
                {
                    Ok(ready) => {
                        busy |= !ready;
                        healthy &= ready
                    }
                    Err(_) => {
                        healthy = false;
                    }
                }
            }
            if enabled {
                metrics.health(agent, healthy)
            }
        }
        tokio::select! {
        _=tokio::signal::ctrl_c()=>break,
        _=term.recv()=>break,
        _=servers.join_next()=>return Err("Listener failed."),
        _=tokio::time::sleep(Duration::from_millis(if busy{1}else{args.poll_ms}))=>{}
        }
    }
    servers.shutdown().await;
    tokio::task::spawn_blocking(move || sdk.shutdown())
        .await
        .map_err(|_| "Shutdown failed.")?
        .map_err(|_| "Final export failed.")
}
