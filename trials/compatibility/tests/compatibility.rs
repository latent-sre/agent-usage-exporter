//! Loopback wire checks for the proposed stack. No production agent or collector needed.
use std::time::Duration;

use axum::{
    Router,
    body::Bytes,
    routing::{get, post},
};
use opentelemetry::{KeyValue, metrics::MeterProvider};
use opentelemetry_otlp::{MetricExporter, WithExportConfig};
use opentelemetry_proto::tonic::{
    collector::metrics::v1::{
        ExportMetricsServiceRequest as Batch, ExportMetricsServiceResponse as Ack,
        metrics_service_server::{MetricsService, MetricsServiceServer},
    },
    metrics::v1::{AggregationTemporality, metric::Data, number_data_point::Value},
};
use opentelemetry_sdk::{Resource, metrics::SdkMeterProvider};
use prometheus::{Encoder, Registry, TextEncoder};
use prost::Message;
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status, transport::Server};

struct GrpcSink(mpsc::Sender<Batch>);

#[tonic::async_trait]
impl MetricsService for GrpcSink {
    async fn export(&self, request: Request<Batch>) -> Result<Response<Ack>, Status> {
        self.0
            .send(request.into_inner())
            .await
            .map_err(|_| Status::unavailable("test ended"))?;
        Ok(Response::new(Ack::default()))
    }
}

#[cfg(not(feature = "vct"))]
const EXPECTED: &[(&str, i64)] = &[("claude", 80)];
#[cfg(feature = "vct")]
const EXPECTED: &[(&str, i64)] = &[("claude", 80), ("codex", 17), ("agy", 31)];

fn assert_counter(batch: Batch) {
    let metrics: Vec<_> = batch
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .flat_map(|s| &s.metrics)
        .filter(|m| m.name == "ai_tokens")
        .collect();
    assert_eq!(metrics.len(), 1);
    let Some(Data::Sum(sum)) = &metrics[0].data else {
        panic!("expected token sum")
    };
    assert_eq!(metrics[0].unit, "{token}");
    assert!(sum.is_monotonic);
    assert_eq!(
        sum.aggregation_temporality(),
        AggregationTemporality::Cumulative
    );
    use opentelemetry_proto::tonic::common::v1::any_value::Value::StringValue;
    assert_eq!(sum.data_points.len(), EXPECTED.len());
    for &(agent, tokens) in EXPECTED {
        let found = sum.data_points.iter().any(|point| {
            point.value == Some(Value::AsInt(tokens))
                && point.attributes.len() == 3
                && [("agent", agent), ("model", "demo"), ("type", "output")]
                    .iter()
                    .all(|&(key, value)| {
                        point.attributes.iter().any(|kv| {
                            kv.key == key
                                && matches!(
                                    kv.value.as_ref().and_then(|a| a.value.as_ref()),
                                    Some(StringValue(s)) if s==value
                                )
                        })
                    })
        });
        assert!(found, "missing or incorrect OTLP values for {agent}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_counter_three_outputs() {
    let (http_tx, mut http_rx) = mpsc::channel(4);
    let (grpc_tx, mut grpc_rx) = mpsc::channel(4);
    let registry = Registry::new();
    let scrape_registry = registry.clone();
    let app = Router::new()
        .route(
            "/metrics",
            get(move || async move {
                let mut bytes = Vec::new();
                TextEncoder::new()
                    .encode(&scrape_registry.gather(), &mut bytes)
                    .unwrap();
                bytes
            }),
        )
        .route(
            "/v1/metrics",
            post(move |body: Bytes| async move {
                http_tx.send(Batch::decode(body).unwrap()).await.unwrap();
                (
                    [(axum::http::header::CONTENT_TYPE, "application/x-protobuf")],
                    Ack::default().encode_to_vec(),
                )
            }),
        );
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let grpc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", http.local_addr().unwrap());
    let address = format!("http://{}", grpc.local_addr().unwrap());
    let http_task = tokio::spawn(async move { axum::serve(http, app).await.unwrap() });
    let grpc_task = tokio::spawn(async move {
        Server::builder()
            .add_service(MetricsServiceServer::new(GrpcSink(grpc_tx)))
            .serve_with_incoming(TcpListenerStream::new(grpc))
            .await
            .unwrap()
    });

    let prom = opentelemetry_prometheus::exporter()
        .with_registry(registry)
        .without_units()
        .without_target_info()
        .scope_info_enabled(false)
        .build()
        .unwrap();
    // The SDK's periodic reader flushes on its own thread, outside Tokio.
    let endpoint = format!("{base}/v1/metrics");
    let push = tokio::task::spawn_blocking(move || {
        MetricExporter::builder()
            .with_http()
            .with_endpoint(endpoint)
            .build()
            .unwrap()
    })
    .await
    .unwrap();
    let rpc = MetricExporter::builder()
        .with_tonic()
        .with_endpoint(address)
        .build()
        .unwrap();
    let provider = SdkMeterProvider::builder()
        .with_resource(Resource::builder_empty().build())
        .with_reader(prom)
        .with_periodic_exporter(push)
        .with_periodic_exporter(rpc)
        .build();
    let counter = provider
        .meter("trial")
        .u64_counter("ai_tokens")
        .with_unit("{token}")
        .build();
    #[cfg(feature = "vct")]
    let samples = tokio::task::spawn_blocking(synthetic_provider_usage)
        .await
        .unwrap();
    #[cfg(not(feature = "vct"))]
    let samples = [("claude", 80)];
    for (agent, tokens) in samples {
        counter.add(
            tokens,
            &[
                KeyValue::new("agent", agent),
                KeyValue::new("model", "demo"),
                KeyValue::new("type", "output"),
            ],
        );
    }

    let text = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{base}/metrics"))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    let points: Vec<_> = text
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .collect();
    assert_eq!(points.len(), EXPECTED.len());
    for &(agent, tokens) in EXPECTED {
        let line =
            format!(r#"ai_tokens_total{{agent="{agent}",model="demo",type="output"}} {tokens}"#);
        assert!(points.contains(&line.as_str()), "missing {line} in scrape");
    }
    tokio::task::spawn_blocking(move || {
        provider.force_flush().unwrap();
        provider.shutdown().unwrap();
    })
    .await
    .unwrap();
    for receiver in [&mut http_rx, &mut grpc_rx] {
        let batch = timeout(Duration::from_secs(5), receiver.recv())
            .await
            .unwrap()
            .unwrap();
        assert_counter(batch);
    }
    http_task.abort();
    grpc_task.abort();
}

#[cfg(feature = "storage")]
mod storage {
    use sqlx::{
        Connection, PgConnection, SqliteConnection,
        postgres::{PgConnectOptions, PgSslMode},
    };

    #[tokio::test]
    async fn sqlite_checkpoint_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(dir.path().join("trial.db"))
            .create_if_missing(true);
        let mut db = SqliteConnection::connect_with(&options).await.unwrap();
        sqlx::query("CREATE TABLE checkpoint (id INTEGER PRIMARY KEY, tokens INTEGER)")
            .execute(&mut db)
            .await
            .unwrap();
        sqlx::query("INSERT INTO checkpoint VALUES (1, 80)")
            .execute(&mut db)
            .await
            .unwrap();
        db.close().await.unwrap();
        let mut db = SqliteConnection::connect_with(&options).await.unwrap();
        let tokens: i64 = sqlx::query_scalar("SELECT tokens FROM checkpoint WHERE id=1")
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(tokens, 80);
    }

    #[tokio::test]
    #[ignore = "requires an isolated PostgreSQL Unix socket in TRIAL_PG_SOCKET"]
    async fn postgres_replay() {
        let socket = std::env::var("TRIAL_PG_SOCKET").unwrap();
        assert!(std::path::Path::new(&socket).is_absolute());
        let options = PgConnectOptions::new_without_pgpass()
            .socket(socket)
            .port(5432)
            .username("trial")
            .database("postgres")
            .ssl_mode(PgSslMode::Disable);
        let mut db = PgConnection::connect_with(&options).await.unwrap();
        sqlx::query("CREATE TEMP TABLE usage_trial (id INTEGER PRIMARY KEY, tokens INTEGER)")
            .execute(&mut db)
            .await
            .unwrap();
        for _ in 0..2 {
            sqlx::query("INSERT INTO pg_temp.usage_trial VALUES (1, 80) ON CONFLICT DO NOTHING")
                .execute(&mut db)
                .await
                .unwrap();
        }
        let tokens: i64 = sqlx::query_scalar("SELECT sum(tokens) FROM pg_temp.usage_trial")
            .fetch_one(&mut db)
            .await
            .unwrap();
        assert_eq!(tokens, 80);
    }
}

#[cfg(feature = "vct")]
fn synthetic_provider_usage() -> Vec<(&'static str, u64)> {
    let mut samples = Vec::new();
    use vct_core::{
        ExtensionType,
        session::{ParseMode, parser::parse_session_file_typed_as},
    };
    let dir = tempfile::tempdir().unwrap();
    let claude = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00Z","requestId":"r","message":{"id":"m","role":"assistant","model":"claude-sonnet-4-6","content":[],"usage":{"input_tokens":100,"output_tokens":80}}}"#;
    let codex = r#"{"type":"turn_context","timestamp":"2026-01-01T00:00:00Z","payload":{"model":"gpt-5"}}
{"type":"event_msg","timestamp":"2026-01-01T00:00:01Z","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":100,"output_tokens":17,"total_tokens":117},"last_token_usage":{"input_tokens":100,"output_tokens":17,"total_tokens":117}}}}"#;
    let agy = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-01-01T00:00:01Z","input_tokens":100,"cache_read_tokens":400,"output_tokens":31}"#;
    for (agent, name, provider, contents) in [
        (
            "claude",
            "claude.jsonl",
            ExtensionType::ClaudeCode,
            format!("{claude}\n{claude}"),
        ),
        (
            "codex",
            "codex.jsonl",
            ExtensionType::Codex,
            codex.to_owned(),
        ),
        (
            "agy",
            "brain/demo/.system_generated/logs/transcript.jsonl",
            ExtensionType::Antigravity,
            agy.to_owned(),
        ),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{contents}\n")).unwrap();
        let parsed = parse_session_file_typed_as(path, provider, ParseMode::UsageOnly).unwrap();
        let outputs: Vec<_> = parsed
            .records
            .iter()
            .flat_map(|r| r.conversation_usage.values())
            .map(|u| u.get("total_token_usage").unwrap_or(u)["output_tokens"].as_i64())
            .collect();
        let [Some(tokens)] = outputs.as_slice() else {
            panic!("expected one model with output tokens for {agent}")
        };
        samples.push((agent, u64::try_from(*tokens).unwrap()));
    }
    samples
}
