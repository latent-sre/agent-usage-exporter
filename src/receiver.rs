//! Authenticated loopback token metrics. Both transports share stream state.
//! No raw resources or point attributes survive a request.
use crate::{
    Result,
    access::Bearer,
    mapping::{Interval, Kind, Mapping, Observation},
    metrics::Metrics,
    provider::{Key, Usage},
};
use axum::{Router, body::to_bytes, extract::Request, http::StatusCode, routing::post};
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Meter},
};
use opentelemetry_proto::tonic::{
    collector::metrics::v1::{
        ExportMetricsPartialSuccess, ExportMetricsServiceRequest as Batch,
        ExportMetricsServiceResponse as Ack,
        metrics_service_server::{MetricsService, MetricsServiceServer},
    },
    metrics::v1::{AggregationTemporality as Temp, metric::Data},
};
use prost::Message;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Response, Status};

const MAX_BYTES: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
fn nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
}

enum Outcome {
    Credit(u64, bool),
    Duplicate,
    Older,
    Invalid,
}

fn advance(streams: &mut HashMap<Key, Interval>, id: Key, next: Interval, started: u64) -> Outcome {
    // A zero-duration cumulative point supplies a baseline after an unknown start.
    let reset = next.temporality == Temp::Cumulative && next.start == next.end;
    if next.start == 0
        || (next.start >= next.end && !reset)
        || next.end < started
        || next.end > nanos() + 2_000_000_000
    {
        return Outcome::Invalid;
    }
    let previous = streams.get(&id);
    if previous.is_none() && streams.len() >= 1024 {
        return Outcome::Invalid;
    }
    if let Some(old) = previous {
        if *old == next {
            return Outcome::Duplicate;
        }
        if next.end < old.end || (next.end == old.end && (!reset || old.start == old.end)) {
            return Outcome::Older;
        }
    }
    let delta = match (next.temporality, previous) {
        (Temp::Delta, old) if next.start >= started && old.is_none_or(|p| next.start >= p.end) => {
            next.value
        }
        (Temp::Cumulative, Some(old))
            if old.temporality == Temp::Cumulative
                && old.start == next.start
                && old.value <= next.value
                && match (old.distribution, next.distribution) {
                    (Some((bounds, count)), Some((next_bounds, next_count))) => {
                        bounds == next_bounds
                            && (next_count > count
                                || next_count == count && next.value == old.value)
                    }
                    (None, None) => true,
                    _ => false,
                } =>
        {
            next.value - old.value
        }
        (Temp::Cumulative, old) if old.is_none_or(|p| next.start >= p.end) => 0,
        _ => return Outcome::Invalid,
    };
    // Bound individual credits, not long-lived cumulative totals. A rejected
    // jump must not replace the baseline for the next valid observation.
    if delta > u64::from(u32::MAX) {
        return Outcome::Invalid;
    }
    let gap = previous.is_some_and(|p| next.start > p.end);
    streams.insert(id, next);
    Outcome::Credit(delta, gap)
}

struct Inner {
    secret: Key,
    auth: Bearer,
    mapping: Mapping,
    started: u64,
    streams: Mutex<HashMap<Key, Interval>>,
    metrics: Arc<Metrics>,
    received: Counter<u64>,
    rejected: Counter<u64>,
    duplicates: Counter<u64>,
    older: Counter<u64>,
    gaps: Counter<u64>,
    subtotals: Counter<u64>,
    requests: Counter<u64>,
    permits: Semaphore,
}
#[derive(Clone)]
struct Receiver(Arc<Inner>);

impl Receiver {
    fn new(
        mapping: Mapping,
        auth: Bearer,
        secret: Key,
        meter: &Meter,
        metrics: Arc<Metrics>,
    ) -> Self {
        let count = |name| meter.u64_counter(name).with_unit("{point}").build();
        Self(Arc::new(Inner {
            secret,
            auth,
            mapping,
            started: nanos(),
            streams: Mutex::default(),
            metrics,
            received: count("ai_exporter_metrics_received"),
            rejected: count("ai_exporter_metrics_rejected"),
            duplicates: count("ai_otlp_duplicate_points"),
            gaps: meter
                .u64_counter("ai_otlp_interval_gaps")
                .with_unit("{gap}")
                .build(),
            subtotals: meter
                .u64_counter("ai_included_tokens")
                .with_unit("{token}")
                .build(),
            older: count("ai_otlp_out_of_order_points"),
            requests: meter
                .u64_counter("ai_otlp_receiver_requests")
                .with_unit("{request}")
                .build(),
            permits: Semaphore::new(8),
        }))
    }
    fn authorized(&self, value: Option<&[u8]>) -> bool {
        self.0.auth.accepts(value)
    }
    fn point(&self, observation: Option<Observation>) -> Outcome {
        let Some(Observation {
            id,
            model,
            kind,
            interval,
        }) = observation
        else {
            return Outcome::Invalid;
        };
        let agent = self.0.mapping.agent();
        let Ok(mut streams) = self.0.streams.lock() else {
            return Outcome::Invalid;
        };
        let result = advance(&mut streams, id, interval, self.0.started);
        if let Outcome::Credit(value, _) = result {
            if let Kind::Subtotal(name) = kind {
                self.0.subtotals.add(
                    value,
                    &[
                        KeyValue::new("agent", agent.name()),
                        KeyValue::new("model", model.name()),
                        KeyValue::new("type", name),
                    ],
                );
            } else {
                self.0.metrics.usage(
                    agent,
                    &Usage {
                        provider: None,
                        workload: None,
                        span: None,
                        interval_start: None,
                        id,
                        model,
                        tokens: kind.tokens(value),
                        time: Some((interval.end / 1_000_000_000) as i64),
                    },
                    true,
                )
            }
        }
        result
    }
    fn accept(&self, batch: Batch, transport: &'static str) -> Ack {
        let labels = [KeyValue::new("transport", transport)];
        self.0.requests.add(1, &labels);
        let mut received = 0;
        let mut unmapped = 0;
        let mut invalid = 0;
        let mapper = self.0.mapping;
        let mut credited = false;
        for m in batch
            .resource_metrics
            .iter()
            .flat_map(|r| &r.scope_metrics)
            .flat_map(|s| &s.metrics)
        {
            let n = match &m.data {
                Some(Data::Sum(s)) => s.data_points.len(),
                Some(Data::Gauge(g)) => g.data_points.len(),
                Some(Data::Histogram(h)) => h.data_points.len(),
                Some(Data::ExponentialHistogram(h)) => h.data_points.len(),
                Some(Data::Summary(s)) => s.data_points.len(),
                None => 0,
            } as u64;
            received += n;
            if !mapper.recognizes(&m.name) {
                unmapped += n;
                continue;
            }
            if received > 512 {
                invalid += n;
                continue;
            }
            let mut process = |p| match self.point(p) {
                Outcome::Credit(_, gap) => {
                    credited = true;
                    if gap {
                        self.0.gaps.add(1, &labels);
                    }
                }
                Outcome::Duplicate => self.0.duplicates.add(1, &labels),
                Outcome::Older => {
                    self.0.older.add(1, &labels);
                    invalid += 1
                }
                Outcome::Invalid => invalid += 1,
            };
            let secret = &self.0.secret;
            match &m.data {
                Some(Data::Sum(s)) if s.is_monotonic => {
                    for p in &s.data_points {
                        process(mapper.sum(
                            secret,
                            &m.name,
                            &m.unit,
                            p,
                            s.aggregation_temporality(),
                        ));
                    }
                }
                Some(Data::Histogram(h)) => {
                    for p in &h.data_points {
                        process(mapper.histogram(
                            secret,
                            &m.name,
                            &m.unit,
                            p,
                            h.aggregation_temporality(),
                        ));
                    }
                }
                _ => invalid += n,
            }
        }
        // A partial batch can prove support while failing its latest check.
        if credited || invalid > 0 {
            let agent = mapper.agent();
            for feature in ["tokens", "native_otlp"] {
                if credited {
                    self.0.metrics.supported(agent, feature);
                }
                self.0.metrics.feature(agent, feature, invalid == 0);
            }
        }
        let rejected = invalid + unmapped;
        self.0
            .received
            .add(received, &[KeyValue::new("source", "otlp")]);
        // Only fixed categories leave the receiver. The acknowledgement
        // still counts every point the selected mapping could not ingest.
        for (reason, count) in [("invalid", invalid), ("unmapped", unmapped)] {
            self.0.rejected.add(
                count,
                &[
                    KeyValue::new("source", "otlp"),
                    KeyValue::new("reason", reason),
                ],
            );
        }
        Ack {
            partial_success: (rejected > 0).then(|| ExportMetricsPartialSuccess {
                rejected_data_points: rejected as i64,
                error_message: "Unsupported or overlapping points".into(),
            }),
        }
    }
    async fn http(
        self,
        req: Request,
    ) -> std::result::Result<impl axum::response::IntoResponse, StatusCode> {
        if !self.authorized(req.headers().get("authorization").map(|h| h.as_bytes())) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if req
            .headers()
            .get("content-type")
            .is_none_or(|v| v != "application/x-protobuf")
            || req.headers().contains_key("content-encoding")
        {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        let _permit = self
            .0
            .permits
            .try_acquire()
            .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
        let bytes = tokio::time::timeout(TIMEOUT, to_bytes(req.into_body(), MAX_BYTES))
            .await
            .map_err(|_| StatusCode::REQUEST_TIMEOUT)?
            .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)?;
        let batch = Batch::decode(bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
        Ok((
            [("content-type", "application/x-protobuf")],
            self.accept(batch, "http").encode_to_vec(),
        ))
    }
}
#[tonic::async_trait]
impl MetricsService for Receiver {
    async fn export(
        &self,
        req: tonic::Request<Batch>,
    ) -> std::result::Result<Response<Ack>, Status> {
        if !self.authorized(
            req.metadata()
                .get("authorization")
                .map(|h| h.as_encoded_bytes()),
        ) {
            return Err(Status::unauthenticated("unauthorized"));
        }
        let _permit = self
            .0
            .permits
            .try_acquire()
            .map_err(|_| Status::resource_exhausted("busy"))?;
        Ok(Response::new(self.accept(req.into_inner(), "grpc")))
    }
}
pub async fn start(
    ports: [Option<u16>; 2],
    mapping: Mapping,
    token: Bearer,
    secret: Key,
    meter: &Meter,
    metrics: Arc<Metrics>,
    tasks: &mut JoinSet<()>,
) -> Result<()> {
    let receiver = Receiver::new(mapping, token, secret, meter, metrics);
    if let Some(port) = ports[0] {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let handler = receiver.clone();
        let app = Router::new().route("/v1/metrics", post(move |req| handler.http(req)));
        tasks.spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
    }
    if let Some(port) = ports[1] {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        tasks.spawn(async move {
            let _ = tonic::transport::Server::builder()
                .timeout(TIMEOUT)
                .concurrency_limit_per_connection(8)
                .max_concurrent_streams(8)
                .add_service(
                    MetricsServiceServer::new(receiver).max_decoding_message_size(MAX_BYTES),
                )
                .serve_with_incoming(TcpListenerStream::new(listener))
                .await;
        });
    }
    Ok(())
}
