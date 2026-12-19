//! Final cumulative snapshots during a bounded receiver outage.
use super::{
    Ack, Batch, Bytes, Duration, EIGHTY, Instant, Message, Router, Server, TcpListener, append, fs,
    mpsc, post, row, tempdir, timeout, tokens,
};
use rustix::process::{Pid, Signal, kill_process};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_retries_the_final_snapshot_when_the_queue_is_full() {
    check_shutdown(Backoff::Brief).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_can_time_out_without_retrying_early_or_blocking_grpc() {
    check_shutdown(Backoff::BeyondShutdown).await;
}

enum Backoff {
    Brief,
    BeyondShutdown,
}

async fn check_shutdown(backoff: Backoff) {
    let retry_after = match backoff {
        Backoff::Brief => "1",
        Backoff::BeyondShutdown => "60",
    };
    let mut grpc = super::grpc_collector().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let (tx, mut rx) = mpsc::channel(32);
    let count = Arc::new(AtomicUsize::new(0));
    let ready = Arc::new(tokio::sync::Notify::new());
    let release = ready.clone();
    let app = Router::new().route(
        "/v1/metrics",
        post(move |body: Bytes| async move {
            let attempt = count.fetch_add(1, Ordering::SeqCst);
            tx.send(Batch::decode(body).unwrap()).await.unwrap();
            if attempt == 0 {
                // Keep the first delivery in flight until the new credit is
                // visible at the other destination and the queue has filled.
                release.notified().await;
                (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    [("retry-after", retry_after)],
                    vec![],
                )
            } else {
                (
                    axum::http::StatusCode::OK,
                    [("content-type", "application/x-protobuf")],
                    Ack::default().encode_to_vec(),
                )
            }
        }),
    );
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    fs::write(&path, row("original", 500)).unwrap();
    let mut server = Server::start(
        dir.path(),
        &[
            "--claude",
            "session",
            "--otlp-http",
            &port,
            "--otlp-grpc",
            &grpc.port,
            "--export-ms",
            "100",
            "--queue-points",
            "80",
        ],
    );
    let first = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    append(&path, &row("fresh", 80));
    server
        .expect(&[
            EIGHTY,
            r#"ai_exporter_metrics_dropped_total{destination="http",reason="queue_full"} >0"#,
        ])
        .await;
    let expected = [("ai_tokens", "claude", "demo", "output", 80)];
    tokens(&mut grpc.batches, &expected).await;
    // Keep acknowledging the healthy sink while the HTTP queue drains.
    let drain = tokio::spawn(async move { while grpc.batches.recv().await.is_some() {} });
    ready.notify_one();
    let status = shutdown(&mut server).await;
    grpc.task.abort();
    drain.abort();
    if matches!(backoff, Backoff::BeyondShutdown) {
        assert!(
            !status.success(),
            "an unacknowledged final export must fail"
        );
        assert!(rx.try_recv().is_err(), "retried before the requested delay");
        task.abort();
        return;
    }
    assert!(
        status.success(),
        "queue recovered during shutdown but the last export failed"
    );
    assert_eq!(
        rx.try_recv().expect("retry of the original snapshot"),
        first,
        "retry must preserve the first snapshot"
    );
    tokens(&mut rx, &expected).await;
    task.abort();
}

async fn shutdown(server: &mut Server) -> std::process::ExitStatus {
    kill_process(Pid::from_child(&server.0), Signal::TERM).unwrap();
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = server.0.try_wait().unwrap() {
            use std::io::Read;
            let mut log = String::new();
            server
                .0
                .stderr
                .take()
                .expect("captured exporter diagnostics")
                .read_to_string(&mut log)
                .unwrap();
            assert!(!log.contains("PRIVATE"));
            if !status.success() {
                assert_eq!(log.trim(), "Final export failed.");
            }
            break status;
        }
        assert!(Instant::now() < end, "shutdown exceeded its budget");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn final_acknowledgment_distinguishes_media_types_and_partial_rejection() {
    use super::ExportMetricsPartialSuccess;
    for (media_type, rejected, accepted) in [
        ("application/x-protobuf", 1, false),
        ("application/json", 0, false),
        ("application/x-protobuf-other", 0, false),
        ("Application/X-Protobuf ; version=1", 0, true),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let app = Router::new().route(
            "/v1/metrics",
            post(move || async move {
                let ack = Ack {
                    partial_success: (rejected > 0).then(|| ExportMetricsPartialSuccess {
                        rejected_data_points: rejected,
                        error_message: "PRIVATE".to_owned(),
                    }),
                };
                ([("content-type", media_type)], ack.encode_to_vec())
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("session"), row("first", 500)).unwrap();
        let mut server = Server::start(
            dir.path(),
            &[
                "--claude",
                "session",
                "--otlp-http",
                &port,
                "--export-ms",
                "60000",
            ],
        );
        server.expect(&[super::UP]).await;
        let status = shutdown(&mut server).await;
        assert_eq!(
            status.success(),
            accepted,
            "{media_type} rejected={rejected}"
        );
        task.abort();
    }
}
