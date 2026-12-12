//! Authenticated loopback Claude output sums. Both transports share stream state.
//! No raw resources or point attributes survive a request.
use crate::{
    Result,
    metrics::Metrics,
    provider::{Agent, Key, Model, Usage, key},
    tokens::Tokens,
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
    common::v1::any_value::Value::StringValue,
    metrics::v1::{
        AggregationTemporality as Temp, NumberDataPoint, metric::Data, number_data_point::Value,
    },
};
use prost::Message;
use std::{
    collections::HashMap,
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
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

#[derive(Clone, Copy, PartialEq)]
struct Interval {
    start: u64,
    end: u64,
    value: u64,
    temporality: Temp,
}
enum Outcome {
    Credit(u64),
    Duplicate,
    Older,
    Invalid,
}

fn advance(streams: &mut HashMap<Key, Interval>, id: Key, next: Interval, started: u64) -> Outcome {
    if next.start == 0
        || next.start >= next.end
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
        if next.end <= old.end {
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
                && old.value <= next.value =>
        {
            next.value - old.value
        }
        (Temp::Cumulative, old) if old.is_none_or(|p| next.start >= p.end) => 0,
        _ => return Outcome::Invalid,
    };
    streams.insert(id, next);
    Outcome::Credit(delta)
}

struct Inner {
    secret: Key,
    auth: Key,
    started: u64,
    streams: Mutex<HashMap<Key, Interval>>,
    metrics: Arc<Metrics>,
    received: Counter<u64>,
    rejected: Counter<u64>,
    duplicates: Counter<u64>,
    older: Counter<u64>,
    requests: Counter<u64>,
    permits: Semaphore,
}
#[derive(Clone)]
struct Receiver(Arc<Inner>);

impl Receiver {
    fn new(file: &Path, secret: Key, meter: &Meter, metrics: Arc<Metrics>) -> Result<Self> {
        let file = crate::reader::open(file)?;
        let meta = file.metadata()?;
        if meta.mode() & 0o077 != 0
            || meta.uid() != rustix::process::getuid().as_raw()
            || meta.len() > 129
        {
            return Err("private token file required".into());
        }
        let mut token = String::new();
        file.take(130).read_to_string(&mut token)?;
        let token = token.trim_end();
        if !(32..=128).contains(&token.len()) || !token.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("invalid token".into());
        }
        let auth = key(&secret, &[format!("Bearer {token}").as_bytes()]);
        let count = |name| meter.u64_counter(name).with_unit("{point}").build();
        Ok(Self(Arc::new(Inner {
            secret,
            auth,
            started: nanos(),
            streams: Mutex::default(),
            metrics,
            received: count("ai_exporter_metrics_received"),
            rejected: count("ai_exporter_metrics_rejected"),
            duplicates: count("ai_otlp_duplicate_points"),
            older: count("ai_otlp_out_of_order_points"),
            requests: meter
                .u64_counter("ai_otlp_receiver_requests")
                .with_unit("{request}")
                .build(),
            permits: Semaphore::new(8),
        })))
    }
    fn authorized(&self, value: Option<&[u8]>) -> bool {
        value.is_some_and(|bytes| blake3::Hash::from(key(&self.0.secret, &[bytes])) == self.0.auth)
    }
    fn point(&self, p: &NumberDataPoint, temporality: Temp) -> Outcome {
        if p.flags != 0 || p.attributes.len() > 32 {
            return Outcome::Invalid;
        }
        let mut fields = [None; 5];
        for attr in &p.attributes {
            let slot = match attr.key.as_str() {
                "session.id" => 0,
                "model" => 1,
                "type" => 2,
                "query_source" => 3,
                "effort" => 4,
                _ => continue,
            };
            let Some(StringValue(s)) = attr.value.as_ref().and_then(|v| v.value.as_ref()) else {
                return Outcome::Invalid;
            };
            if s.trim().is_empty() || s.len() > 256 || fields[slot].replace(s.as_str()).is_some() {
                return Outcome::Invalid;
            }
        }
        if fields[0].is_none() {
            return Outcome::Invalid;
        }
        let Some(kind) = fields[2] else {
            return Outcome::Invalid;
        };
        let mut tokens = Tokens::default();
        let Some(field) = tokens.claude_field(kind) else {
            return Outcome::Invalid;
        };
        let model = Model::parse(fields[1]);
        let id = key(&self.0.secret, &fields.map(|s| s.unwrap_or("").as_bytes()));
        let value = match p.value {
            Some(Value::AsInt(v)) if v >= 0 && v <= u32::MAX.into() => v as u64,
            Some(Value::AsDouble(v)) if v >= 0. && v <= u32::MAX.into() && v.fract() == 0. => {
                v as u64
            }
            _ => return Outcome::Invalid,
        };
        let interval = Interval {
            start: p.start_time_unix_nano,
            end: p.time_unix_nano,
            value,
            temporality,
        };
        let Ok(mut streams) = self.0.streams.lock() else {
            return Outcome::Invalid;
        };
        let result = advance(&mut streams, id, interval, self.0.started);
        if let Outcome::Credit(value) = result {
            *field = Some(value);
            self.0.metrics.usage(
                Agent::Claude,
                &Usage {
                    id,
                    model,
                    tokens,
                    time: Some((interval.end / 1_000_000_000) as i64),
                },
                true,
            )
        }
        result
    }
    fn accept(&self, batch: Batch, transport: &'static str) -> Ack {
        let labels = [KeyValue::new("transport", transport)];
        self.0.requests.add(1, &labels);
        let mut received = 0;
        let mut rejected = 0;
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
            let Some(Data::Sum(sum)) = &m.data else {
                rejected += n;
                continue;
            };
            if !sum.is_monotonic
                || m.name != "claude_code.token.usage"
                || m.unit != "tokens"
                || received > 512
            {
                rejected += n;
                continue;
            }
            for p in &sum.data_points {
                match self.point(p, sum.aggregation_temporality()) {
                    Outcome::Credit(_) => {}
                    Outcome::Duplicate => self.0.duplicates.add(1, &labels),
                    Outcome::Older => {
                        self.0.older.add(1, &labels);
                        rejected += 1
                    }
                    Outcome::Invalid => rejected += 1,
                }
            }
        }
        self.0
            .received
            .add(received, &[KeyValue::new("source", "otlp")]);
        self.0.rejected.add(
            rejected,
            &[
                KeyValue::new("source", "otlp"),
                KeyValue::new("reason", "invalid"),
            ],
        );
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
    token: &Path,
    secret: Key,
    meter: &Meter,
    metrics: Arc<Metrics>,
    tasks: &mut JoinSet<()>,
) -> Result<()> {
    let receiver = Receiver::new(token, secret, meter, metrics)?;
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
