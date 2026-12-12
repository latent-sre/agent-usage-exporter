//! Each SDK periodic reader owns one in-flight cumulative snapshot.
//! Decode acknowledgements because partial success must not count as full delivery.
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
    time::Duration,
};
use tonic::transport::Channel;

pub type Observer = Arc<OnceLock<Weak<Metrics>>>;
#[derive(Clone)]
enum Client {
    Http(reqwest::Client, String),
    Grpc(Channel),
}
pub struct Sink {
    client: Client,
    observer: Observer,
    runtime: tokio::runtime::Handle,
}
impl Sink {
    pub fn new(port: u16, grpc: bool, observer: Observer) -> Result<Self> {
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
        Ok(Self {
            client,
            observer,
            runtime: tokio::runtime::Handle::current(),
        })
    }
}
const MAX_ACK: usize = 65536;
impl Client {
    async fn send(&self, batch: Batch) -> Result<(u64, u64)> {
        let points = batch
            .resource_metrics
            .iter()
            .flat_map(|r| &r.scope_metrics)
            .flat_map(|s| &s.metrics)
            .map(|m| match &m.data {
                Some(Data::Sum(s)) => s.data_points.len(),
                Some(Data::Gauge(g)) => g.data_points.len(),
                _ => 0,
            })
            .sum::<usize>() as u64;
        let ack = match self {
            Self::Grpc(channel) => MetricsServiceClient::new(channel.clone())
                .max_decoding_message_size(MAX_ACK)
                .export(batch)
                .await?
                .into_inner(),
            Self::Http(client, url) => {
                let mut response = client
                    .post(url)
                    .header("content-type", "application/x-protobuf")
                    .body(batch.encode_to_vec())
                    .send()
                    .await?;
                if response.status() != 200
                    || response
                        .headers()
                        .get("content-type")
                        .and_then(|s| s.to_str().ok())
                        .and_then(|s| s.split(';').next())
                        != Some("application/x-protobuf")
                {
                    return Err("invalid acknowledgement".into());
                }
                let mut data = Vec::new();
                while let Some(chunk) = response.chunk().await? {
                    if data.len() + chunk.len() > MAX_ACK {
                        return Err("large acknowledgement".into());
                    }
                    data.extend_from_slice(&chunk)
                }
                Ack::decode(data.as_slice())?
            }
        };
        let rejected = u64::try_from(ack.partial_success.map_or(0, |p| p.rejected_data_points))?;
        Ok((
            points
                .checked_sub(rejected)
                .ok_or("invalid rejection count")?,
            rejected,
        ))
    }
}

impl PushMetricExporter for Sink {
    async fn export(&self, metrics: &ResourceMetrics) -> OTelSdkResult {
        let batch = Batch::from(metrics);
        let client = self.client.clone();
        let result = self
            .runtime
            .spawn(async move {
                tokio::time::timeout(Duration::from_secs(2), client.send(batch))
                    .await
                    .ok()?
                    .ok()
            })
            .await
            .ok()
            .flatten();
        if let Some(observer) = self.observer.get().and_then(Weak::upgrade) {
            observer.delivery(
                match self.client {
                    Client::Http(..) => "http",
                    Client::Grpc(_) => "grpc",
                },
                result,
            );
        }
        result
            .map(|_| ())
            .ok_or_else(|| OTelSdkError::InternalFailure("OTLP delivery failed".into()))
    }
    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }
    fn shutdown_with_timeout(&self, _: Duration) -> OTelSdkResult {
        Ok(())
    }
    fn temporality(&self) -> Temporality {
        Temporality::Cumulative
    }
}
