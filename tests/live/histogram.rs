use super::{
    AggregationTemporality, Data, Metric, Server, collectors, native_attributes, native_batch,
    post_native, receiver_token, tempdir, tokens,
};
use opentelemetry_proto::tonic::metrics::v1::{Histogram, HistogramDataPoint};
use std::time::{SystemTime, UNIX_EPOCH};

const EIGHTY: &str = r#"ai_tokens_total{agent="codex",model="demo",type="output_inclusive"} 80"#;

fn point(start: u64, elapsed: u64, sum: f64, counts: [u64; 2]) -> HistogramDataPoint {
    HistogramDataPoint {
        attributes: native_attributes(&[("model", "demo"), ("token_type", "output")]),
        start_time_unix_nano: start,
        time_unix_nano: start + elapsed,
        sum: Some(sum),
        count: counts.iter().sum(),
        explicit_bounds: vec![60.],
        bucket_counts: counts.into(),
        ..Default::default()
    }
}

async fn rejected(port: &str, token: &str, points: Vec<HistogramDataPoint>) -> i64 {
    let batch = native_batch(Metric {
        name: "codex.turn.token_usage".into(),
        data: Some(Data::Histogram(Histogram {
            data_points: points,
            aggregation_temporality: AggregationTemporality::Cumulative as i32,
        })),
        ..Default::default()
    });
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    post_native(&client, port, token, &batch)
        .await
        .partial_success
        .map_or(0, |p| p.rejected_data_points)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
}

#[tokio::test]
async fn empty_baseline_preserves_first_codex_observation() {
    let dir = tempdir().unwrap();
    let token = receiver_token(dir.path());
    let (mut http, mut grpc) = collectors(false).await;
    let (server, port, _) = Server::native(
        dir.path(),
        &[
            "--native-mapping",
            "codex",
            "--otlp-http",
            &http.port,
            "--otlp-grpc",
            &grpc.port,
            "--export-ms",
            "100",
        ],
        false,
    );
    let start = now();
    let mut missing = point(start, 0, 0., [0, 0]);
    missing.sum = None;
    let invalid = vec![missing, point(start, 0, 1., [0, 0])];
    assert_eq!(rejected(&port, &token, invalid).await, 2);
    let first = point(start, 1, 80., [0, 1]);
    let valid = vec![point(start, 0, 0., [0, 0]), first.clone(), first];
    assert_eq!(
        rejected(&port, &token, valid).await,
        0,
        "empty baseline, first observation and retry"
    );
    server
        .expect(&[
            EIGHTY,
            r#"ai_otlp_duplicate_points_total{transport="http"} 1"#,
        ])
        .await;
    for capture in [&mut http, &mut grpc] {
        tokens(
            &mut capture.batches,
            &[("ai_tokens", "codex", "demo", "output_inclusive", 80)],
        )
        .await;
        capture.task.abort();
    }
}

#[tokio::test]
async fn cumulative_buckets_cannot_lose_observations() {
    let dir = tempdir().unwrap();
    let token = receiver_token(dir.path());
    let (server, port, _) = Server::native(dir.path(), &["--native-mapping", "codex"], false);
    let start = now();
    // 40 and 80 tokens. A larger total cannot erase the 40-token observation.
    let baseline = point(start, 1, 120., [1, 1]);
    assert_eq!(rejected(&port, &token, vec![baseline.clone()]).await, 0);
    let regression = point(start, 2, 300., [0, 3]);
    assert_eq!(
        rejected(&port, &token, vec![regression]).await,
        1,
        "bucket fell despite rising count and sum"
    );
    server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="demo",type="output_inclusive"} 0"#,
            r#"ai_collector_feature_up{agent="codex",feature="native_otlp"} 0"#,
        ])
        .await;
    // Only the exact retry can preserve the original timestamp and counts.
    let conflict = point(start, 1, 120., [2, 0]);
    let no_new_observations = point(start, 2, 200., [1, 1]);
    let mut changed_bounds = point(start, 2, 200., [1, 2]);
    changed_bounds.explicit_bounds = vec![70.];
    let mixed = vec![conflict, no_new_observations, changed_bounds, baseline];
    assert_eq!(rejected(&port, &token, mixed).await, 3);
    let corrected = point(start, 2, 200., [1, 2]);
    assert_eq!(rejected(&port, &token, vec![corrected]).await, 0);
    server
        .expect(&[
            EIGHTY,
            r#"ai_collector_feature_up{agent="codex",feature="native_otlp"} 1"#,
            r#"ai_otlp_duplicate_points_total{transport="http"} 1"#,
        ])
        .await;
    // A new series can start with fewer observations and different bounds.
    let mut reset = point(start + 2, 0, 50., [1, 0]);
    reset.explicit_bounds = vec![70.];
    let mut next = point(start + 2, 1, 130., [1, 1]);
    next.explicit_bounds = vec![70.];
    assert_eq!(rejected(&port, &token, vec![reset, next]).await, 0);
    server
        .expect(&[r#"ai_tokens_total{agent="codex",model="demo",type="output_inclusive"} 160"#])
        .await;
}
