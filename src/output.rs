//! SDK readers enqueue immutable cumulative snapshots. A slow receiver can
//! occupy one worker and its point budget but cannot hold another destination.
use crate::{
    Result,
    metrics::Metrics,
    otlp::{self, Transport},
};
use axum::body::Bytes;
use opentelemetry_proto::tonic::collector::metrics::v1::{
    ExportMetricsServiceRequest as Batch, ExportMetricsServiceResponse as Ack,
    metrics_service_client::MetricsServiceClient,
};
use opentelemetry_sdk::{
    error::{OTelSdkError, OTelSdkResult},
    metrics::{Temporality, data::ResourceMetrics, exporter::PushMetricExporter},
};
use prost::Message;
use std::{
    sync::{Arc, OnceLock, Weak},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tonic::{Code, transport::Channel};
use tonic_types::StatusExt;

const MAX_ACK: usize = 65536;
const ATTEMPT_LIMIT: u32 = 3;
const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);

/// Shared observation and shutdown state for the SDK reader threads.
#[derive(Clone, Default)]
pub struct Observer(Arc<Signals>);

#[derive(Default)]
struct Signals {
    contexts: Option<crate::sessions::Published>,
    metrics: OnceLock<Weak<Metrics>>,
    stopping: OnceLock<Shutdown>,
}

struct Shutdown {
    runtime: tokio::runtime::Handle,
    deadline: Instant,
}

impl Observer {
    pub fn new(contexts: Option<crate::sessions::Published>) -> Self {
        Self(Arc::new(Signals {
            contexts,
            ..Default::default()
        }))
    }

    pub fn attach(&self, metrics: &Arc<Metrics>) {
        self.0.metrics.get_or_init(|| Arc::downgrade(metrics));
    }

    /// Give a final cumulative snapshot one attempt timeout to fit in the
    /// existing point budget. Periodic exports during normal operation never wait.
    pub fn begin_shutdown(&self) {
        self.0.stopping.get_or_init(|| Shutdown {
            runtime: tokio::runtime::Handle::current(),
            deadline: Instant::now() + TIMEOUT,
        });
    }
}

enum Client {
    Http(reqwest::Client, String),
    Grpc(Channel),
}

enum Delivery {
    Send(Batch, OwnedSemaphorePermit),
    Flush(std::sync::mpsc::Sender<bool>),
}

#[derive(Clone)]
struct Queue {
    permits: Arc<Semaphore>,
    capacity: usize,
    name: &'static str,
    observer: Observer,
}

impl Queue {
    fn metrics(&self) -> Option<Arc<Metrics>> {
        self.observer.0.metrics.get()?.upgrade()
    }
    fn update(&self) {
        if let Some(m) = self.metrics() {
            m.backlog(self.name, self.capacity - self.permits.available_permits());
        }
    }

    async fn reserve(&self, points: usize) -> Option<OwnedSemaphorePermit> {
        if points > self.capacity {
            return None;
        }
        let points = u32::try_from(points).ok()?;
        if let Ok(permit) = self.permits.clone().try_acquire_many_owned(points) {
            return Some(permit);
        }
        // The SDK runs the exporter on its own thread outside Tokio. Use
        // the serving runtime for the timer, leaving both workers runnable.
        let stop = self.observer.0.stopping.get()?;
        let deadline = stop.deadline;
        let permits = self.permits.clone();
        stop.runtime
            .spawn(async move {
                let remaining = deadline.checked_duration_since(Instant::now())?;
                tokio::time::timeout(remaining, permits.acquire_many_owned(points))
                    .await
                    .ok()?
                    .ok()
            })
            .await
            .ok()
            .flatten()
    }

    async fn run(self, client: Client, mut rx: mpsc::Receiver<Delivery>) {
        let mut success = true;
        while let Some(item) = rx.recv().await {
            match item {
                Delivery::Send(batch, permits) => {
                    let count = permits.num_permits() as u64;
                    success = self.deliver(&client, batch, count).await;
                    drop(permits);
                    self.update();
                }
                Delivery::Flush(ack) => {
                    let _ = ack.send(success);
                }
            }
        }
    }

    async fn deliver(&self, client: &Client, batch: Batch, count: u64) -> bool {
        let mut request = client.prepare(batch);
        for attempt in 0..ATTEMPT_LIMIT {
            if attempt > 0
                && let Some(m) = self.metrics()
            {
                m.retry(self.name);
            }
            let result = tokio::time::timeout(TIMEOUT, request.send())
                .await
                .unwrap_or(Err(Fault::Timeout));
            let Some(m) = self.metrics() else {
                return false;
            };
            match result {
                Ok(ack) => {
                    let rejected = ack.partial_success.map_or(0, |p| p.rejected_data_points);
                    if let Ok(n) = u64::try_from(rejected)
                        && n <= count
                    {
                        m.delivery(self.name, count - n, n);
                        return n == 0;
                    }
                    m.delivery_error(self.name, "protocol");
                    m.drop_points(self.name, "unknown", count);
                    return false;
                }
                Err(fault) => {
                    m.delivery_error(self.name, fault.reason());
                    if let Some(delay) = fault.delay(attempt)
                        && attempt + 1 < ATTEMPT_LIMIT
                    {
                        tokio::time::sleep(delay).await;
                        continue;
                    }
                    m.drop_points(self.name, fault.disposition(), count);
                    return false;
                }
            }
        }
        false
    }
}

pub struct Sink {
    queue: Queue,
    tx: mpsc::Sender<Delivery>,
}

impl Sink {
    pub fn new(
        port: u16,
        transport: Transport,
        observer: Observer,
        capacity: usize,
    ) -> Result<Self> {
        let endpoint = format!("http://127.0.0.1:{port}");
        let client = if transport == Transport::Grpc {
            Client::Grpc(Channel::from_shared(endpoint)?.connect_lazy())
        } else {
            Client::Http(
                reqwest::Client::builder()
                    .no_proxy()
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?,
                format!("{endpoint}/v1/metrics"),
            )
        };
        let queue = Queue {
            name: transport.name(),
            observer,
            permits: Arc::new(Semaphore::new(capacity)),
            capacity,
        };
        // Every batch owns at least one permit. Reserve one extra slot for flush.
        let (tx, rx) = mpsc::channel(capacity + 1);
        tokio::spawn(queue.clone().run(client, rx));
        Ok(Self { queue, tx })
    }

    fn drain(&self, timeout: Duration) -> OTelSdkResult {
        let (tx, rx) = std::sync::mpsc::channel();
        self.tx
            .try_send(Delivery::Flush(tx))
            .map_err(|_| unavailable())?;
        match rx.recv_timeout(timeout) {
            Ok(true) => Ok(()),
            _ => Err(unavailable()),
        }
    }
}

fn unavailable() -> OTelSdkError {
    OTelSdkError::InternalFailure("OTLP destination unavailable".into())
}

enum Fault {
    Transport,
    Timeout,
    Retry(Option<Duration>),
    Rejected,
    Protocol,
}

impl Fault {
    fn grpc(status: &tonic::Status) -> Self {
        // OTLP permits retrying resource exhaustion only when the server
        // explicitly signals recovery via google.rpc.RetryInfo.
        let info = status.get_details_retry_info();
        match status.code() {
            Code::ResourceExhausted if info.is_none() => Self::Rejected,
            Code::ResourceExhausted
            | Code::Cancelled
            | Code::DeadlineExceeded
            | Code::Aborted
            | Code::OutOfRange
            | Code::Unavailable
            | Code::DataLoss => {
                Self::Retry(info.and_then(|i| i.retry_delay).filter(|d| !d.is_zero()))
            }
            _ => Self::Rejected,
        }
    }
    fn reason(&self) -> &'static str {
        match self {
            Self::Transport => "transport",
            Self::Timeout => "timeout",
            Self::Retry(_) => "retryable",
            Self::Rejected => "rejected",
            Self::Protocol => "protocol",
        }
    }
    fn disposition(&self) -> &'static str {
        match self {
            Self::Rejected => "rejected",
            Self::Retry(_) => "retry_exhausted",
            // A missing acknowledgement does not prove the receiver lost data.
            _ => "unknown",
        }
    }
    fn delay(&self, attempt: u32) -> Option<Duration> {
        match self {
            // Do not retry earlier than requested when the hint exceeds our budget.
            Self::Retry(Some(delay)) => {
                (*delay <= MAX_RETRY_DELAY).then(|| (*delay * (1 << attempt)).min(MAX_RETRY_DELAY))
            }
            Self::Retry(None) | Self::Transport | Self::Timeout => {
                let jitter = getrandom::u64().unwrap_or_default() % 50;
                Some(Duration::from_millis((100 << attempt) + jitter))
            }
            _ => None,
        }
    }
}

fn retry_after(header: &str) -> Option<Duration> {
    header
        .parse::<u64>()
        .map(Duration::from_secs)
        .ok()
        .or_else(|| {
            httpdate::parse_http_date(header)
                .ok()
                .map(|v| v.duration_since(SystemTime::now()).unwrap_or_default())
        })
}

// Prepare a single immutable snapshot per delivery. HTTP retries share
// encoded bytes. Tonic consumes a message on each call, so keep the original.
enum Request<'client> {
    Http {
        client: &'client reqwest::Client,
        url: &'client str,
        body: Bytes,
    },
    Grpc {
        client: MetricsServiceClient<Channel>,
        batch: Batch,
    },
}

impl Client {
    fn prepare(&self, batch: Batch) -> Request<'_> {
        match self {
            Self::Http(client, url) => Request::Http {
                client,
                url,
                body: batch.encode_to_vec().into(),
            },
            Self::Grpc(channel) => Request::Grpc {
                client: MetricsServiceClient::new(channel.clone())
                    .max_decoding_message_size(MAX_ACK),
                batch,
            },
        }
    }
}

impl Request<'_> {
    async fn send(&mut self) -> std::result::Result<Ack, Fault> {
        match self {
            Self::Grpc { client, batch } => client
                .export(batch.clone())
                .await
                .map(tonic::Response::into_inner)
                .map_err(|status| Fault::grpc(&status)),
            Self::Http { client, url, body } => {
                let mut response = client
                    .post(*url)
                    .header("content-type", otlp::PROTOBUF)
                    .body(body.clone())
                    .send()
                    .await
                    .map_err(|_| Fault::Transport)?;
                match response.status().as_u16() {
                    200 => {}
                    429 | 502 | 503 | 504 => {
                        return Err(Fault::Retry(
                            response
                                .headers()
                                .get("retry-after")
                                .and_then(|v| v.to_str().ok())
                                .and_then(retry_after),
                        ));
                    }
                    _ => return Err(Fault::Rejected),
                }
                let media_type = response
                    .headers()
                    .get("content-type")
                    .and_then(|s| s.to_str().ok());
                if !otlp::is_protobuf(media_type) {
                    return Err(Fault::Protocol);
                }
                let mut data = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| Fault::Transport)? {
                    if data.len() + chunk.len() > MAX_ACK {
                        return Err(Fault::Protocol);
                    }
                    data.extend_from_slice(&chunk);
                }
                Ack::decode(data.as_slice()).map_err(|_| Fault::Protocol)
            }
        }
    }
}

impl PushMetricExporter for Sink {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        let mut batch = Batch::from(metrics);
        // The service has one instrumentation scope. Attach the complete
        // context set before sizing the snapshot or reserving queue capacity.
        if let Some(contexts) = &self.queue.observer.0.contexts
            && let Some(scope) = batch
                .resource_metrics
                .first_mut()
                .and_then(|r| r.scope_metrics.first_mut())
        {
            contexts.append(&mut scope.metrics);
        }
        let points = batch
            .resource_metrics
            .iter()
            .flat_map(|r| &r.scope_metrics)
            .flat_map(|s| &s.metrics)
            .map(|m| otlp::point_count(m.data.as_ref()))
            .sum::<usize>();
        if let Some(m) = self.queue.metrics() {
            m.snapshot_points(self.queue.name, points);
        }
        if points == 0 {
            return Ok(());
        }
        let Some(permits) = self.queue.reserve(points).await else {
            if let Some(m) = self.queue.metrics() {
                let reason = if points > self.queue.capacity {
                    "snapshot_too_large"
                } else {
                    "queue_full"
                };
                m.drop_points(self.queue.name, reason, points as u64);
            }
            return Err(unavailable());
        };
        self.tx
            .try_send(Delivery::Send(batch, permits))
            .map_err(|_| unavailable())?;
        self.queue.update();
        Ok(())
    }
    fn force_flush(&self) -> OTelSdkResult {
        self.drain(Duration::from_secs(5))
    }
    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.drain(timeout)
    }
    fn temporality(&self) -> Temporality {
        Temporality::Cumulative
    }
}
