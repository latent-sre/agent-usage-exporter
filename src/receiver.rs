//! Authenticated loopback token metrics. Both transports share stream state.
//! No raw resources or point attributes survive a request.
use crate::{
    Result,
    access::Bearer,
    mapping::{Interval, Kind, Mapping, Observation},
    metrics::Metrics,
    otlp::{self, Transport},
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
use tonic::{Code, Response, Status};
use tonic_types::{ErrorDetails, StatusExt};

const MAX_BYTES: usize = 256 * 1024;
const TIMEOUT: Duration = Duration::from_secs(3);
fn nanos() -> u64 {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
}

enum Outcome {
    Credit { value: u64, gap: bool },
    Duplicate,
    Older,
    Invalid,
}

fn advance(
    streams: &mut HashMap<Key, Interval>,
    id: Key,
    next: Interval,
    started: u64,
    kind: &Kind,
) -> Outcome {
    // A zero-duration cumulative point supplies a baseline after an unknown start.
    let reset = next.temporality == Temp::Cumulative && next.start == next.end;
    if next.start == 0
        || (next.start >= next.end && !reset)
        || next.end < started
        || next.end > nanos().saturating_add(2_000_000_000)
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
            if old.temporality == Temp::Cumulative && old.start == next.start =>
        {
            // A zero-duration baseline also satisfies the reset boundary
            // below. Never let a failed continuation fall through to it.
            let Some(delta) = next.cumulative_delta(old) else {
                return Outcome::Invalid;
            };
            delta
        }
        (Temp::Cumulative, old) if old.is_none_or(|p| next.start >= p.end) => 0,
        _ => return Outcome::Invalid,
    };
    // Bound individual credits, not long-lived cumulative totals. A rejected
    // jump must not replace the baseline for the next valid observation.
    let limit = match kind {
        // Activity is tracked in nanoseconds until the final conversion to seconds.
        Kind::Active(_) => crate::metrics::MAX_EXACT_COUNT,
        _ => u64::from(u32::MAX),
    };
    if delta > limit {
        return Outcome::Invalid;
    }
    let gap = previous.is_some_and(|p| next.start > p.end);
    streams.insert(id, next);
    Outcome::Credit { value: delta, gap }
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
    active: Counter<f64>,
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
            active: meter
                .f64_counter("ai_active_time_seconds")
                .with_unit("s")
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
        let end = interval.end;
        let result = advance(&mut streams, id, interval, self.0.started, &kind);
        if let Outcome::Credit { value, .. } = result {
            if let Kind::Active(name) = kind {
                self.0.active.add(
                    std::time::Duration::from_nanos(value).as_secs_f64(),
                    &[
                        KeyValue::new("agent", agent.name()),
                        KeyValue::new("type", name),
                    ],
                );
            } else if let Kind::Subtotal(name) = kind {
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
                        time: i64::try_from(end / 1_000_000_000).ok(),
                    },
                    crate::reader::Credit::Live,
                );
            }
        }
        result
    }
    fn health(
        &self,
        token_credit: bool,
        activity_credit: bool,
        invalid: u64,
        invalid_activity: u64,
    ) {
        // A partial batch can prove support while failing its latest check.
        let agent = self.0.mapping.agent();
        for (feature, credited, errors) in [
            ("tokens", token_credit, invalid - invalid_activity),
            ("native_otlp", token_credit || activity_credit, invalid),
            ("active_time", activity_credit, invalid_activity),
        ] {
            if credited {
                self.0.metrics.supported(agent, feature);
            }
            if credited || errors > 0 {
                self.0.metrics.feature(agent, feature, errors == 0);
            }
        }
    }

    fn accept(&self, batch: Batch, transport: Transport) -> Ack {
        let labels = [KeyValue::new("transport", transport.name())];
        self.0.requests.add(1, &labels);
        let mut received = 0;
        let mut unmapped = 0;
        let mut invalid = 0;
        let mapper = self.0.mapping;
        let mut token_credit = false;
        let mut activity_credit = false;
        let mut invalid_activity = 0;
        for m in batch
            .resource_metrics
            .into_iter()
            .flat_map(|r| r.scope_metrics)
            .flat_map(|s| s.metrics)
        {
            let n = otlp::point_count(m.data.as_ref()) as u64;
            received += n;
            if !mapper.recognizes(&m.name) {
                unmapped += n;
                continue;
            }
            let activity = m.name == crate::mapping::ACTIVE_TIME;
            let before = invalid;
            if received > 512 {
                if activity {
                    invalid_activity += n;
                }
                invalid += n;
                continue;
            }
            let mut process = |p| match self.point(p) {
                Outcome::Credit { gap, .. } => {
                    activity_credit |= activity;
                    token_credit |= !activity;
                    if gap {
                        self.0.gaps.add(1, &labels);
                    }
                }
                Outcome::Duplicate => self.0.duplicates.add(1, &labels),
                Outcome::Older => {
                    self.0.older.add(1, &labels);
                    invalid += 1;
                }
                Outcome::Invalid => invalid += 1,
            };
            let secret = &self.0.secret;
            match m.data {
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
                    let temporality = h.aggregation_temporality();
                    for p in h.data_points {
                        process(mapper.histogram(secret, &m.name, &m.unit, p, temporality));
                    }
                }
                _ => invalid += n,
            }
            if activity {
                invalid_activity += invalid - before;
            }
        }
        self.health(token_credit, activity_credit, invalid, invalid_activity);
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
                rejected_data_points: i64::try_from(rejected).unwrap_or(i64::MAX),
                error_message: "Unsupported or overlapping points".into(),
            }),
        }
    }
    async fn http(
        self,
        req: Request,
    ) -> std::result::Result<impl axum::response::IntoResponse, StatusCode> {
        if !self.authorized(
            req.headers()
                .get("authorization")
                .map(axum::http::HeaderValue::as_bytes),
        ) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let media_type = req
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok());
        if !otlp::is_protobuf(media_type) || req.headers().contains_key("content-encoding") {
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
            [("content-type", otlp::PROTOBUF)],
            self.accept(batch, Transport::Http).encode_to_vec(),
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
                .map(tonic::metadata::MetadataValue::as_encoded_bytes),
        ) {
            return Err(Status::unauthenticated("unauthorized"));
        }
        let _permit = self.0.permits.try_acquire().map_err(|_| {
            // Unlike an oversized message, a full request pool can recover.
            // OTLP clients need RetryInfo to retry RESOURCE_EXHAUSTED.
            Status::with_error_details(
                Code::ResourceExhausted,
                "busy",
                ErrorDetails::with_retry_info(Some(Duration::from_millis(100))),
            )
        })?;
        Ok(Response::new(
            self.accept(req.into_inner(), Transport::Grpc),
        ))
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

#[cfg(test)]
#[tokio::test]
async fn grpc_busy_signals_temporary_backpressure_and_recovers() -> crate::Result<()> {
    use opentelemetry::metrics::MeterProvider;
    use opentelemetry_sdk::metrics::SdkMeterProvider;
    use std::io::Write;

    let mut token = tempfile::NamedTempFile::new()?;
    let value = "synthetic-012345678901234567890123456789";
    token.write_all(value.as_bytes())?;
    let sdk = SdkMeterProvider::default();
    let meter = sdk.meter("test");
    let metrics = Arc::new(Metrics::new(&meter, None, None));
    let receiver = Receiver::new(
        Mapping::Claude,
        Bearer::read(token.path())?,
        [0; 32],
        &meter,
        metrics,
    );
    let held = receiver
        .0
        .permits
        .try_acquire_many(u32::try_from(receiver.0.permits.available_permits())?)?;
    let request = || {
        let mut req = tonic::Request::new(Batch::default());
        req.metadata_mut()
            .insert("authorization", format!("Bearer {value}").parse().unwrap());
        req
    };
    let status = receiver
        .export(request())
        .await
        .expect_err("all receiver slots are held");
    assert_eq!(status.code(), tonic::Code::ResourceExhausted);
    assert!(
        status
            .get_details_retry_info()
            .and_then(|hint| hint.retry_delay)
            .is_some_and(|d| !d.is_zero()),
        "a retryable overload must include a delay"
    );
    drop(held);
    assert!(
        receiver
            .export(request())
            .await?
            .into_inner()
            .partial_success
            .is_none()
    );
    Ok(())
}
