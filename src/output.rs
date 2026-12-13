//! SDK readers enqueue immutable cumulative snapshots. A slow receiver can
//! occupy one worker and its point budget but cannot hold another destination.
use crate::{Result, metrics::Metrics};
use opentelemetry_proto::tonic::{
    collector::metrics::v1::{
        ExportMetricsServiceRequest as Batch, ExportMetricsServiceResponse as Ack,
        metrics_service_client::MetricsServiceClient,
    },
    metrics::v1::metric::Data,
};
use opentelemetry_sdk::{
    error::{OTelSdkError, OTelSdkResult},
    metrics::{Temporality, data::ResourceMetrics, exporter::PushMetricExporter},
};
use prost::Message;
use std::{
    sync::{Arc, OnceLock, Weak},
    time::{Duration, SystemTime},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tonic::{Code, transport::Channel};
use tonic_types::StatusExt;

const MAX_ACK: usize = 65536;
const ATTEMPT_LIMIT: u32 = 3;
const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(60);
pub type Observer = Arc<OnceLock<Weak<Metrics>>>;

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
        self.observer.get()?.upgrade()
    }
    fn update(&self) {
        if let Some(m) = self.metrics() {
            m.backlog(self.name, self.capacity - self.permits.available_permits());
        }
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
        for attempt in 0..ATTEMPT_LIMIT {
            if attempt > 0
                && let Some(m) = self.metrics()
            {
                m.retry(self.name)
            }
            let result = tokio::time::timeout(TIMEOUT, client.send(&batch))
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
    pub fn new(port: u16, grpc: bool, observer: Observer, capacity: usize) -> Result<Self> {
        let endpoint = format!("http://127.0.0.1:{port}");
        let client = if grpc {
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
            name: if grpc { "grpc" } else { "http" },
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
    fn grpc(status: tonic::Status) -> Self {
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

impl Client {
    async fn send(&self, batch: &Batch) -> std::result::Result<Ack, Fault> {
        match self {
            Self::Grpc(channel) => MetricsServiceClient::new(channel.clone())
                .max_decoding_message_size(MAX_ACK)
                .export(batch.clone())
                .await
                .map(|r| r.into_inner())
                .map_err(Fault::grpc),
            Self::Http(client, url) => {
                let mut response = client
                    .post(url)
                    .header("content-type", "application/x-protobuf")
                    .body(batch.encode_to_vec())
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
                if response
                    .headers()
                    .get("content-type")
                    .and_then(|s| s.to_str().ok())
                    .and_then(|s| s.split(';').next())
                    != Some("application/x-protobuf")
                {
                    return Err(Fault::Protocol);
                }
                let mut data = Vec::new();
                while let Some(chunk) = response.chunk().await.map_err(|_| Fault::Transport)? {
                    if data.len() + chunk.len() > MAX_ACK {
                        return Err(Fault::Protocol);
                    }
                    data.extend_from_slice(&chunk)
                }
                Ack::decode(data.as_slice()).map_err(|_| Fault::Protocol)
            }
        }
    }
}

impl PushMetricExporter for Sink {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        let batch = Batch::from(metrics);
        let points = batch
            .resource_metrics
            .iter()
            .flat_map(|r| &r.scope_metrics)
            .flat_map(|s| &s.metrics)
            .map(|m| match &m.data {
                Some(Data::Sum(s)) => s.data_points.len(),
                Some(Data::Gauge(g)) => g.data_points.len(),
                Some(Data::Histogram(h)) => h.data_points.len(),
                Some(Data::ExponentialHistogram(h)) => h.data_points.len(),
                Some(Data::Summary(s)) => s.data_points.len(),
                None => 0,
            })
            .sum::<usize>();
        if let Some(m) = self.queue.metrics() {
            m.snapshot_points(self.queue.name, points);
        }
        if points == 0 {
            return Ok(());
        }
        let Ok(permits) = self
            .queue
            .permits
            .clone()
            .try_acquire_many_owned(u32::try_from(points).map_err(|_| unavailable())?)
        else {
            if let Some(m) = self.queue.metrics() {
                let reason = if points > self.queue.capacity {
                    "snapshot_too_large"
                } else {
                    "queue_full"
                };
                m.drop_points(self.queue.name, reason, points as u64)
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
