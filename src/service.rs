//! Startup, source polling and graceful shutdown for the live exporter.
use crate::{
    access::Bearer,
    cli,
    config::Serve,
    dashboard,
    metrics::Metrics,
    opencode,
    otlp::Transport,
    output,
    provider::Agent,
    quota,
    reader::{FileRole, Source},
    receiver,
    state::State,
    watch,
};
use axum::{Router, routing::get};
use opentelemetry::metrics::MeterProvider;
use opentelemetry_sdk::{
    Resource,
    metrics::{PeriodicReader, SdkMeterProvider},
};
use prometheus::{Encoder, Registry, TextEncoder};
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::net::TcpListener;

type ServiceResult<T> = Result<T, &'static str>;

struct Readers {
    sources: Vec<Source>,
    directories: Vec<watch::Directory>,
    opencode: Option<opencode::Source>,
    quota_sources: Vec<quota::status::Source>,
    native: Option<Agent>,
    recovering: bool,
}

struct Pass {
    usable: bool,
    busy: bool,
}

fn destinations(args: &Serve) -> [(Option<u16>, Transport); 2] {
    [
        (args.otlp_http, Transport::Http),
        (args.otlp_grpc, Transport::Grpc),
    ]
}

fn outputs(
    args: &Serve,
    scrape_port: u16,
    registry: &Registry,
    observer: &output::Observer,
) -> ServiceResult<SdkMeterProvider> {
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
    for (port, transport) in destinations(args) {
        if let Some(port) = port {
            if port == 0 || port == scrape_port || args.otlp_http == args.otlp_grpc {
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
    Ok(builder.build())
}

fn routes(
    registry: Registry,
    check_ready: Arc<AtomicBool>,
    scrape: Option<Bearer>,
    args: &mut Serve,
) -> Router {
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
                if scrape.is_some_and(|auth| {
                    !auth.accepts(
                        headers
                            .get("authorization")
                            .map(axum::http::HeaderValue::as_bytes),
                    )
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
    let app = match (args.forecast_dir.take(), scrape) {
        (Some(dir), Some(auth)) => quota::forecast::route(app, dir, auth, args.quota_ttl),
        _ => app,
    };
    let app = if args.dashboard
        && let (Some(dir), Some(auth)) = (args.claude_session_dir.take(), scrape)
    {
        let ttl = args.session_ttl;
        dashboard::private_json(app, "/api/v1/sessions", auth, move || {
            crate::sessions::report(&dir, ttl)
        })
    } else {
        app
    };
    match (args.dashboard, scrape) {
        (true, Some(auth)) => dashboard::live(app, dashboard_registry, auth),
        _ => app,
    }
}

impl Readers {
    fn new(
        args: &mut Serve,
        sources: Vec<Source>,
        native: Option<Agent>,
        metrics: &Metrics,
    ) -> Self {
        if args.claude_session_dir.is_some()
            && native != Some(Agent::Claude)
            && !sources.iter().any(|s| s.agent() == Agent::Claude)
            && args.watch.claude_root.is_none()
        {
            metrics.enable_source(Agent::Claude, false, false);
        }
        let quota_sources = quota::status::sources(args).collect();
        let enable = |agent| {
            metrics.enable_source(agent, native == Some(agent), true);
            metrics.scan(agent, 0, 0, 0, 0, &BTreeMap::new());
        };
        let directories: Vec<_> = args.watch.selected().map(watch::Directory::new).collect();
        for dir in &directories {
            enable(dir.agent);
        }
        for source in &sources {
            enable(source.agent());
            if let Some(version) = source.version() {
                metrics.version(source.agent(), version);
            }
        }
        let opencode = args.opencode_db.take().map(opencode::Source::new);
        if opencode.is_some() {
            enable(Agent::Opencode);
        }
        if opencode.is_none() && args.opencode_quota_dir.is_some() {
            metrics.enable_source(Agent::Opencode, false, false);
        }
        Self {
            sources,
            directories,
            opencode,
            quota_sources,
            native,
            recovering: true,
        }
    }
    async fn discover(&mut self, state: &mut State, metrics: &Metrics) {
        for source in &mut self.quota_sources {
            source.poll(metrics);
        }
        for dir in &mut self.directories {
            dir.healthy = dir.refresh(state).await.is_ok();
        }
    }

    async fn poll(&mut self, state: &mut State, metrics: &Metrics) -> Pass {
        let Self {
            sources,
            directories,
            opencode,
            quota_sources,
            native,
            recovering,
        } = self;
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
            let resume_first = *recovering
                && (sources.iter().any(|s| s.agent() == agent && s.resuming())
                    || directory
                        .as_ref()
                        .is_some_and(|d| d.sources.values().any(Source::resuming)));
            let watched = directory.into_iter().flat_map(|d| d.sources.values_mut());
            let role = if *native == Some(agent) {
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
                match source.poll(state, metrics, role).await {
                    Ok(ready) => {
                        valid &= source.valid();
                        busy |= !ready;
                        more_recovery |= !ready && source.resuming();
                        healthy &= ready;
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
                    *native == Some(agent),
                );
            }
        }
        if let Some(source) = opencode {
            let status = source.poll(state, metrics).await;
            usable &= status.ready;
            busy |= status.more;
        }
        *recovering &= more_recovery;
        Pass { usable, busy }
    }
}

struct Recording {
    recorder: Option<quota::forecast::Recorder>,
    health: opentelemetry::metrics::Gauge<u64>,
}

impl Recording {
    fn open(
        args: &Serve,
        state: &State,
        meter: &opentelemetry::metrics::Meter,
    ) -> ServiceResult<Self> {
        let recorder = args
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
            .map_err(
                |_| "Check the dedicated forecast directory, permissions and profile binding.",
            )?;
        let recording = meter
            .u64_gauge("ai_forecast_recorder_up")
            .with_unit("1")
            .build();
        if recorder.is_some() {
            recording.record(1, &[]);
        }
        Ok(Self {
            recorder,
            health: recording,
        })
    }

    fn sample(&mut self, metrics: &Metrics) {
        if let (Some(out), Some(quota)) = (&mut self.recorder, &metrics.quota)
            && tokio::task::block_in_place(|| out.record(quota)).is_err()
        {
            cli::warn("Quota history stopped. Check permissions, free space and the 4 MiB limit.");
            self.health.record(0, &[]);
            self.recorder = None;
        }
    }
}

pub(crate) async fn serve(mut args: Serve) -> ServiceResult<()> {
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
    let mut contexts =
        crate::sessions::Gauges::configure(&registry, args.claude_session_dir.clone())
            .map_err(|_| "Cannot configure context gauges.")?;
    let observer = output::Observer::new(contexts.as_ref().map(|(_, g)| g.values.clone()));
    let sdk = outputs(&args, addr.port(), &registry, &observer)?;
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
    for (port, transport) in destinations(&args) {
        if port.is_some() {
            metrics.enable_destination(transport.name(), args.queue_points);
        }
    }
    let mut readers = Readers::new(&mut args, sources, native, &metrics);
    let ready = Arc::new(AtomicBool::default());
    let mut recording = Recording::open(&args, &state, &meter)?;
    let app = routes(registry, ready.clone(), access.scrape, &mut args);
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .map_err(|_| "Cannot handle shutdown.")?;
    servers.spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    cli::line(format_args!("http://{addr}/metrics"))?;
    let mut context_ready = contexts.is_none();
    let mut next_discovery = Instant::now();
    loop {
        if Instant::now() >= next_discovery {
            readers.discover(&mut state, &metrics).await;
            if let Some((dir, gauges)) = &mut contexts {
                context_ready = tokio::task::block_in_place(|| gauges.poll(dir, args.session_ttl));
                metrics.feature(Agent::Claude, "context", context_ready);
            }
            recording.sample(&metrics);
            next_discovery = Instant::now() + Duration::from_millis(args.poll_ms.max(1000));
        }
        let Pass { usable, busy } = readers.poll(&mut state, &metrics).await;
        ready.store(usable && context_ready, Ordering::Relaxed);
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
            () = next_pass => {}
        }
    }
    servers.shutdown().await;
    observer.begin_shutdown();
    tokio::task::spawn_blocking(move || sdk.shutdown())
        .await
        .map_err(|_| "Shutdown failed.")?
        .map_err(|_| "Final export failed.")
}
