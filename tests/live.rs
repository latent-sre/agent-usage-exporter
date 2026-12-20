use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
use tempfile::tempdir;

#[path = "live/delivery.rs"]
mod delivery;
#[path = "live/diagnostics.rs"]
mod diagnostics;
#[path = "live/histogram.rs"]
mod histogram;
#[path = "live/watch.rs"]
mod watch;

struct Server(Child, String);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Server {
    fn pause(&self) {
        use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
        let pid = Pid::from_child(&self.0);
        kill_process(pid, Signal::STOP).unwrap();
        let (_, state) = waitpid(Some(pid), WaitOptions::UNTRACED)
            .unwrap()
            .expect("child state change");
        assert!(state.stopped());
    }

    fn resume(&self) {
        use rustix::process::{Pid, Signal, kill_process};
        kill_process(Pid::from_child(&self.0), Signal::CONT).unwrap();
    }

    fn start(dir: &Path, args: &[&str]) -> Self {
        Self::launch(dir, args).expect("exporter startup")
    }

    // The receiver requires explicit ports. Between closing the probes
    // and binding in the child, another test or the scrape listener can
    // claim one. Only retry that startup failure, never an OTLP request.
    fn native(dir: &Path, args: &[&str], grpc: bool) -> (Self, String, Option<String>) {
        let probe = || std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        for attempt in 0..3 {
            let http = probe();
            let rpc = grpc.then(probe);
            let hp = http.local_addr().unwrap().port().to_string();
            let gp = rpc
                .as_ref()
                .map(|socket| socket.local_addr().unwrap().port().to_string());
            let mut options = args.to_vec();
            options.extend(["--receiver-token-file", "auth", "--receive-http", &hp]);
            if let Some(port) = &gp {
                options.extend(["--receive-grpc", port]);
            }
            drop((http, rpc));
            match Self::launch(dir, &options) {
                Ok(server) => return (server, hp, gp),
                Err(reason)
                    if attempt < 2
                        && reason == "Check OTLP receiver ports and private token file." => {}
                Err(reason) => panic!("receiver startup failed: {reason}"),
            }
        }
        unreachable!()
    }

    fn launch(dir: &Path, args: &[&str]) -> Result<Self, String> {
        let mut child = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(dir)
            .args([
                "serve",
                "--state-dir",
                "state",
                "--port",
                "0",
                "--poll-ms",
                "50",
            ])
            .args(args)
            .stderr(
                if args.contains(&"--receive-http") || args.contains(&"--otlp-http") {
                    Stdio::piped()
                } else {
                    Stdio::inherit()
                },
            )
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        if line.is_empty() {
            let output = child.wait_with_output().unwrap();
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        assert!(line.starts_with("http://127.0.0.1:"), "{line}");
        Ok(Self(child, line.trim().into()))
    }
    async fn expect(&self, samples: &[&str]) -> String {
        let until = Instant::now() + Duration::from_secs(6);
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        loop {
            let body = client
                .get(&self.1)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(!body.contains("PRIVATE"));
            if samples.iter().all(|s| {
                body.lines().any(|l| {
                    l == *s
                        || s.strip_suffix(" >0").is_some_and(|key| {
                            l.strip_prefix(key)
                                .and_then(|n| n.trim().parse::<u64>().ok())
                                .is_some_and(|n| n > 0)
                        })
                })
            }) {
                return body;
            }
            assert!(Instant::now() < until, "missing {samples:?} in {body}");
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
}

// Publish a single snapshot just like the status helpers. Truncating the
// watched file can expose an extra empty document to a concurrent poll.
fn replace_quota_snapshot(path: &Path, bytes: &[u8]) {
    let mut staged = tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
    staged.write_all(bytes).unwrap();
    staged.persist(path).unwrap();
}

fn append(path: &Path, data: &str) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(data.as_bytes())
        .unwrap();
}
fn row(id: &str, n: u32) -> String {
    format!(
        r#"{{"type":"assistant","requestId":"PRIVATE-{id}","message":{{"id":"m-{id}","model":"demo","usage":{{"output_tokens":{n}}},"content":["PRIVATE"]}}}}
"#
    )
}
const UP: &str = r#"ai_collector_up{agent="claude"} 1"#;
const EIGHTY: &str = r#"ai_tokens_total{agent="claude",model="demo",type="output"} 80"#;
#[tokio::test]
async fn live_claude() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("PRIVATE.jsonl");
    fs::write(&path, row("old", 500)).unwrap();
    let args = ["--claude", "PRIVATE.jsonl"];
    let server = Server::start(dir.path(), &args);
    let zero = r#"ai_tokens_total{agent="claude",model="demo",type="output"} 0"#;
    let baseline = server
        .expect(&[UP, zero, r#"ai_input_breakdown_complete{agent="claude"} 1"#])
        .await;
    assert!(!baseline.contains("ai_forecast_recorder_up"));
    let new = row("new", 80);
    let (a, b) = new.split_at(41);
    append(&path, a);
    tokio::time::sleep(Duration::from_millis(150)).await;
    server.expect(&[zero]).await;
    append(&path, b);
    server
        .expect(&[EIGHTY, r#"ai_input_breakdown_complete{agent="claude"} 0"#])
        .await;
    append(
        &path,
        &format!("{new}{}{}PRIVATE\n", row("new", 12), row("new", 100)),
    );
    server
        .expect(&[
            EIGHTY,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
            r#"ai_collector_accounting_discrepancies_total{agent="claude"} 2"#,
            r#"ai_collector_accounting_exclusions_total{agent="claude",reason="conflicting_evidence"} 2"#,
            r#"ai_collector_parse_errors_total{agent="claude",reason="schema"} 1"#,
        ])
        .await;
    fs::rename(&path, dir.path().join("old")).unwrap();
    server
        .expect(&[r#"ai_collector_up{agent="claude"} 0"#])
        .await;
    fs::write(&path, &new).unwrap();
    server.expect(&[UP, EIGHTY]).await;
    append(&path, &row("next", 80));
    server
        .expect(&[r#"ai_tokens_total{agent="claude",model="demo",type="output"} 160"#])
        .await;
    drop(server);
    append(&path, &row("offline", 999));
    let server = Server::start(dir.path(), &args);
    server.expect(&[UP, zero]).await;
    append(
        &path,
        &format!("{new}{}{}", row("offline", 999), row("fresh", 80)),
    );
    server
        .expect(&[
            EIGHTY,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 2"#,
        ])
        .await;
    for entry in fs::read_dir(dir.path().join("state")).unwrap() {
        assert!(
            !fs::read(entry.unwrap().path())
                .unwrap()
                .windows(7)
                .any(|s| s == b"PRIVATE")
        );
    }
}

use axum::{Router, body::Bytes, routing::post};
use opentelemetry_proto::tonic::{
    collector::metrics::v1::{
        ExportMetricsPartialSuccess, ExportMetricsServiceRequest as Batch,
        ExportMetricsServiceResponse as Ack,
        metrics_service_server::{MetricsService, MetricsServiceServer},
    },
    common::v1::{AnyValue, KeyValue, any_value::Value::StringValue},
    metrics::v1::{AggregationTemporality, Metric, metric::Data, number_data_point::Value},
};
use prost::Message;
use tokio::{net::TcpListener, sync::mpsc, time::timeout};
use tokio_stream::wrappers::TcpListenerStream;
use tonic::{Request, Response, Status};

struct Grpc(mpsc::Sender<Batch>);
#[tonic::async_trait]
impl MetricsService for Grpc {
    async fn export(&self, request: Request<Batch>) -> Result<Response<Ack>, Status> {
        self.0
            .send(request.into_inner())
            .await
            .map_err(|_| Status::unavailable("closed"))?;
        Ok(Response::new(Ack::default()))
    }
}
// A missing type belongs to a separate two-label family. Require an exact
// snapshot across families so an extra inclusive or stale series fails too.
type Sample<'a> = (&'a str, &'a str, &'a str, &'a str, i64);
async fn tokens(rx: &mut mpsc::Receiver<Batch>, expected: &[Sample<'_>]) {
    timeout(Duration::from_secs(6), async {
        while let Some(batch) = rx.recv().await {
            assert!(!batch.encode_to_vec().windows(7).any(|s| s == b"PRIVATE"));
            let mut actual = Vec::new();
            for metric in batch
                .resource_metrics
                .iter()
                .flat_map(|r| &r.scope_metrics)
                .flat_map(|s| &s.metrics)
                .filter(|m| {
                    matches!(
                        m.name.as_str(),
                        "ai_tokens" | "ai_reported_tokens" | "ai_unclassified_tokens"
                    )
                })
            {
                let Some(Data::Sum(sum)) = &metric.data else {
                    panic!()
                };
                assert_eq!(metric.unit, "{token}");
                assert!(sum.is_monotonic);
                assert_eq!(
                    sum.aggregation_temporality(),
                    AggregationTemporality::Cumulative
                );
                for p in &sum.data_points {
                    assert!(
                        p.start_time_unix_nano > 0 && p.time_unix_nano >= p.start_time_unix_nano
                    );
                    let Some(Value::AsInt(n)) = p.value else {
                        panic!()
                    };
                    let attr = |key| {
                        let kv = p.attributes.iter().find(|kv| kv.key == key).unwrap();
                        let Some(StringValue(v)) = kv.value.as_ref().and_then(|v| v.value.as_ref())
                        else {
                            panic!()
                        };
                        v.as_str()
                    };
                    let kind = if metric.name == "ai_tokens" {
                        assert_eq!(p.attributes.len(), 3);
                        attr("type")
                    } else {
                        assert_eq!(p.attributes.len(), 2);
                        ""
                    };
                    actual.push((metric.name.as_str(), attr("agent"), attr("model"), kind, n));
                }
            }
            if actual.len() == expected.len()
                && expected.iter().all(|sample| actual.contains(sample))
            {
                return;
            }
        }
        panic!("closed")
    })
    .await
    .expect("expected OTLP points");
}

fn now_nanos() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    )
    .unwrap()
}

fn snapshot(counts: &serde_json::Value) -> String {
    let row = serde_json::json!({"type":"event_msg","payload":{"type":"token_count","info":{
        "total_token_usage":counts, "last_token_usage":{"output_tokens":999}
    }}});
    format!("{row}\n")
}
fn codex(n: u64, reason: u64) -> String {
    format!(
        r#"{{"type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"output_tokens":{n},"reasoning_output_tokens":{reason}}},"last_token_usage":{{"output_tokens":999}}}}}}}}
"#
    )
}

struct Capture {
    port: String,
    batches: mpsc::Receiver<Batch>,
    task: tokio::task::JoinHandle<()>,
}

async fn collectors(reject_point: bool) -> (Capture, Capture) {
    let http = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let hp = http.local_addr().unwrap().port().to_string();
    let (ht, hr) = mpsc::channel(32);
    let router = Router::new().route(
        "/v1/metrics",
        post(move |body: Bytes| async move {
            ht.send(Batch::decode(body).unwrap()).await.unwrap();
            (
                [("content-type", "application/x-protobuf")],
                Ack {
                    partial_success: reject_point.then(|| ExportMetricsPartialSuccess {
                        rejected_data_points: 1,
                        error_message: "PRIVATE".into(),
                    }),
                }
                .encode_to_vec(),
            )
        }),
    );
    let http_task = tokio::spawn(async move { axum::serve(http, router).await.unwrap() });
    (
        Capture {
            port: hp,
            batches: hr,
            task: http_task,
        },
        grpc_collector().await,
    )
}

async fn grpc_collector() -> Capture {
    let rpc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gp = rpc.local_addr().unwrap().port().to_string();
    let (gt, gr) = mpsc::channel(32);
    let grpc_task = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(MetricsServiceServer::new(Grpc(gt)))
            .serve_with_incoming(TcpListenerStream::new(rpc))
            .await
            .unwrap();
    });
    Capture {
        port: gp,
        batches: gr,
        task: grpc_task,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_forecast_history_stops_recording_but_quota_remains_live() {
    let dir = tempdir().unwrap();
    let marker = format!("PRIVATE-{}", getrandom::u64().unwrap());
    let source = dir.path().join("input");
    fs::write(
        &source,
        format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{marker}\"}}}}\n"),
    )
    .unwrap();
    let (mut http, mut grpc) = collectors(false).await;
    let server = Server::start(
        dir.path(),
        &[
            "--codex",
            "input",
            "--codex-quota",
            "--forecast-dir",
            "trend",
            "--otlp-http",
            &http.port,
            "--otlp-grpc",
            &grpc.port,
            "--export-ms",
            "200",
        ],
    );
    for expected in [1, 0] {
        if expected == 0 {
            let file = OpenOptions::new()
                .append(true)
                .open(dir.path().join("trend/observations.jsonl"))
                .unwrap();
            file.set_len(4 * 1024 * 1024).unwrap();
            let now = time::OffsetDateTime::now_utc();
            let reading = serde_json::json!({"type":"event_msg","timestamp":now.format(&time::format_description::well_known::Rfc3339).unwrap(),
            "payload":{"type":"token_count","rate_limits":{"limit_id":"codex","account":marker,
                "primary":{"window_minutes":300,"resets_at":now.unix_timestamp()+3600,"used_percent":65}}}});
            append(&source, &format!("{reading}\n"));
        }
        server
            .expect(&[&format!("ai_forecast_recorder_up {expected}")])
            .await;
        for capture in [&mut http, &mut grpc] {
            timeout(Duration::from_secs(6), async {
                while let Some(batch) = capture.batches.recv().await {
                    assert!(
                        !batch
                            .encode_to_vec()
                            .windows(marker.len())
                            .any(|s| s == marker.as_bytes())
                    );
                    for metric in batch
                        .resource_metrics
                        .iter()
                        .flat_map(|r| &r.scope_metrics)
                        .flat_map(|s| &s.metrics)
                        .filter(|m| m.name == "ai_forecast_recorder_up")
                    {
                        let Some(Data::Gauge(gauge)) = &metric.data else {
                            panic!("expected a gauge")
                        };
                        assert_eq!(metric.unit, "1");
                        assert_eq!(gauge.data_points.len(), 1);
                        let point = &gauge.data_points[0];
                        assert_eq!(
                            point.attributes,
                            [] as [opentelemetry_proto::tonic::common::v1::KeyValue; 0]
                        );
                        if point.value == Some(Value::AsInt(expected)) {
                            return;
                        }
                    }
                }
                panic!("collector stopped");
            })
            .await
            .expect("missing recorder gauge");
        }
    }
    server.expect(&[r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="five_hour"} 0.35"#]).await;
    http.task.abort();
    grpc.task.abort();
}

fn start_three_agents(root: &Path, hp: &str, gp: &str) -> Server {
    let c = root.join("claude");
    let x = root.join("codex");
    let a = root.join("agy");
    fs::write(&c, row("old", 300)).unwrap();
    fs::write(
        &x,
        format!(
            "{}{}",
            r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
{"type":"turn_context","payload":{"model":"gpt-5"}}
"#,
            snapshot(&serde_json::json!({"input_tokens":500,"cached_input_tokens":100,"output_tokens":120,"reasoning_output_tokens":10,"total_tokens":620}))
        ),
    )
    .unwrap();
    fs::write(&a, "").unwrap();
    Server::start(
        root,
        &[
            "--claude",
            "claude",
            "--codex",
            "codex",
            "--agy",
            "agy",
            "--conversation",
            "PRIVATE",
            "--otlp-http",
            hp,
            "--otlp-grpc",
            gp,
            "--export-ms",
            "200",
        ],
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_agents_over_both_protocols() {
    let (mut http, mut grpc) = collectors(true).await;
    let dir = tempdir().unwrap();
    let server = start_three_agents(dir.path(), &http.port, &grpc.port);
    server
        .expect(&[
            UP,
            r#"ai_collector_up{agent="agy"} 1"#,
            r#"ai_exporter_export_errors_total{destination="grpc",reason="transport"} 0"#,
            r#"ai_collector_up{agent="codex"} 1"#,
        ])
        .await;
    for rx in [&mut http.batches, &mut grpc.batches] {
        tokens(rx, &[("ai_tokens", "claude", "demo", "output", 0)]).await;
    }
    let claude = row("live",80).replace(r#""output_tokens":80"#, r#""input_tokens":400,"cache_read_input_tokens":600,"cache_creation_input_tokens":25,"cache_creation":{"ephemeral_5m_input_tokens":25},"output_tokens":80"#);
    append(&dir.path().join("claude"), &claude.repeat(2));
    // +1000 input (including +600 cached), +80 output (including +30
    // reasoning). Then +37 with no classification. Replay both snapshots.
    let detail = snapshot(
        &serde_json::json!({"input_tokens":1500,"cached_input_tokens":700,"output_tokens":200,"reasoning_output_tokens":40,"total_tokens":1700}),
    );
    let total_only = snapshot(&serde_json::json!({"total_tokens":1737}));
    append(
        &dir.path().join("codex"),
        &format!("{detail}{detail}{total_only}{total_only}"),
    );
    let step = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","model":"gemini-4-neon-high","input_tokens":100,"cache_read_tokens":400,"output_tokens":31}
"#;
    append(&dir.path().join("agy"), &step.repeat(2));
    let expected = [
        ("ai_tokens", "claude", "demo", "output", 80),
        ("ai_tokens", "claude", "demo", "input", 400),
        ("ai_tokens", "claude", "demo", "cache_read", 600),
        ("ai_tokens", "claude", "demo", "cache_write", 25),
        ("ai_tokens", "codex", "gpt-5", "input", 400),
        ("ai_tokens", "codex", "gpt-5", "cache_read", 600),
        ("ai_tokens", "codex", "gpt-5", "output", 50),
        ("ai_tokens", "codex", "gpt-5", "reasoning", 30),
        ("ai_tokens", "agy", "gemini-4-neon-high", "input", 100),
        ("ai_tokens", "agy", "gemini-4-neon-high", "cache_read", 400),
        (
            "ai_tokens",
            "agy",
            "gemini-4-neon-high",
            "output_inclusive",
            31,
        ),
        ("ai_reported_tokens", "codex", "gpt-5", "", 1117),
        ("ai_unclassified_tokens", "codex", "gpt-5", "", 37),
    ];
    let body = server
        .expect(&[
            EIGHTY,
            r#"ai_tokens_total{agent="claude",model="demo",type="input"} 400"#,
            r#"ai_tokens_total{agent="claude",model="demo",type="cache_read"} 600"#,
            r#"ai_tokens_total{agent="claude",model="demo",type="cache_write"} 25"#,
            r#"ai_tokens_total{agent="agy",model="gemini-4-neon-high",type="input"} 100"#,
            r#"ai_tokens_total{agent="agy",model="gemini-4-neon-high",type="cache_read"} 400"#,
            r#"ai_tokens_total{agent="agy",model="gemini-4-neon-high",type="output_inclusive"} 31"#,
            r#"ai_tokens_total{agent="codex",model="gpt-5",type="input"} 400"#,
            r#"ai_tokens_total{agent="codex",model="gpt-5",type="cache_read"} 600"#,
            r#"ai_tokens_total{agent="codex",model="gpt-5",type="output"} 50"#,
            r#"ai_tokens_total{agent="codex",model="gpt-5",type="reasoning"} 30"#,
            r#"ai_reported_tokens_total{agent="codex",model="gpt-5"} 1117"#,
            r#"ai_unclassified_tokens_total{agent="codex",model="gpt-5"} 37"#,
            r#"ai_collector_unclassified_records_total{agent="codex"} 1"#,
        ])
        .await;
    assert_eq!(
        body.lines()
            .filter(|s| s.starts_with("ai_tokens_total{"))
            .count(),
        11
    );
    for rx in [&mut http.batches, &mut grpc.batches] {
        tokens(rx, &expected).await;
    }
    server
        .expect(&[
            EIGHTY,
            r#"ai_exporter_metrics_dropped_total{destination="http",reason="rejected"} >0"#,
        ])
        .await;
    http.task.abort();
    append(&dir.path().join("claude"), &row("another", 80));
    let mut next = expected;
    next[0].4 = 160;
    tokens(&mut grpc.batches, &next).await;
    server
        .expect(&[r#"ai_exporter_export_errors_total{destination="http",reason="transport"} >0"#])
        .await;
    grpc.task.abort();
}

#[tokio::test]
async fn copies_replay_bad_data_and_private_state() {
    use std::os::unix::fs::symlink;
    let dir = tempdir().unwrap();
    let path = dir.path().join("a");
    let copy = dir.path().join("b");
    fs::write(&path, "").unwrap();
    fs::write(&copy, "").unwrap();
    let server = Server::start(dir.path(), &["--claude", "a", "--claude", "b"]);
    server.expect(&[UP]).await;
    let second = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(dir.path())
        .args(["serve", "--state-dir", "state", "--claude", "PRIVATE"])
        .output()
        .unwrap();
    assert!(!second.status.success());
    assert!(!String::from_utf8_lossy(&second.stderr).contains("PRIVATE"));
    let live = row("fresh", 80);
    append(&path, &live);
    append(&copy, &live);
    append(
        &path,
        &format!(
            "{}\n{}{}{}",
            "x".repeat(1_200_000),
            row("no", 500).replace("requestId", "missing"),
            row("past", 1000).replace("{\"type\"", r#"{"timestamp":"2020-01-01T00:00:00Z","type""#),
            row("unknown", 8).replace("demo", "PRIVATE")
        ),
    );
    server
        .expect(&[
            EIGHTY,
            r#"ai_tokens_total{agent="claude",model="unknown",type="output"} 8"#,
            r#"ai_collector_parse_errors_total{agent="claude",reason="oversize"} 1"#,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
            r#"ai_collector_accounting_discrepancies_total{agent="claude"} 1"#,
        ])
        .await;
    fs::remove_file(&copy).unwrap();
    symlink(&path, &copy).unwrap();
    server
        .expect(&[r#"ai_collector_up{agent="claude"} 0"#])
        .await;
    fs::write(&path, row("replaced", 700)).unwrap();
    server
        .expect(&[
            r#"ai_collector_records_processed_total{agent="claude"} 7"#,
            EIGHTY,
        ])
        .await;
    append(&path, &row("more", 80));
    server
        .expect(&[r#"ai_tokens_total{agent="claude",model="demo",type="output"} 160"#])
        .await;
}

#[tokio::test]
async fn codex_inheritance_and_restart() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let args = ["--codex", "session"];
    let base = r#"{"type":"session_meta","payload":{"id":"parent"}}
{"type":"turn_context","payload":{"model":"gpt-5"}}
{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":120}}}}
"#;
    let next = r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":200}}}}
"#;
    fs::write(&path, base).unwrap();
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    drop(server);
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    append(&path, &next.repeat(2));
    let expected = r#"ai_tokens_total{agent="codex",model="gpt-5",type="output_inclusive"} 80"#;
    server
        .expect(&[
            expected,
            r#"ai_collector_duplicates_suppressed_total{agent="codex"} 1"#,
        ])
        .await;
    append(
        &path,
        &format!(
            "{}{next}",
            base.replace(
                r#""id":"parent""#,
                r#""id":"child","forked_from_id":"parent""#
            )
        ),
    );
    server
        .expect(&[
            expected,
            // A changed session, its inherited model context and two totals (120 and 200).
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 4"#,
            r#"ai_collector_accounting_exclusions_total{agent="codex",reason="session_mismatch"} 1"#,
            r#"ai_collector_accounting_exclusions_total{agent="codex",reason="ambiguous_inheritance"} 3"#,
        ])
        .await;
}

fn native_attributes(tags: &[(&str, &str)]) -> Vec<KeyValue> {
    tags.iter()
        .map(|&(key, value)| KeyValue {
            key: key.into(),
            value: Some(AnyValue {
                value: Some(StringValue(value.into())),
            }),
            ..Default::default()
        })
        .collect()
}

fn native(start: u64, end: u64, tokens: i64, temp: AggregationTemporality) -> Batch {
    use opentelemetry_proto::tonic::metrics::v1::{NumberDataPoint, Sum};
    let attributes = native_attributes(&[
        ("session.id", "PRIVATE"),
        ("model", "demo"),
        ("type", "output"),
        ("untrusted", "PRIVATE"),
    ]);
    let point = NumberDataPoint {
        attributes,
        start_time_unix_nano: start,
        time_unix_nano: end,
        value: Some(Value::AsInt(tokens)),
        ..Default::default()
    };
    let metric = Metric {
        name: "claude_code.token.usage".into(),
        unit: "tokens".into(),
        data: Some(Data::Sum(Sum {
            data_points: vec![point],
            is_monotonic: true,
            aggregation_temporality: temp as i32,
        })),
        ..Default::default()
    };
    native_batch(metric)
}

fn native_batch(metric: Metric) -> Batch {
    use opentelemetry_proto::tonic::metrics::v1::{ResourceMetrics, ScopeMetrics};
    let scope = ScopeMetrics {
        metrics: vec![metric],
        ..Default::default()
    };
    Batch {
        resource_metrics: vec![ResourceMetrics {
            scope_metrics: vec![scope],
            ..Default::default()
        }],
    }
}

async fn post_native(client: &reqwest::Client, port: &str, token: &str, batch: &Batch) -> Ack {
    let body = client
        .post(format!("http://127.0.0.1:{port}/v1/metrics"))
        .header("content-type", "application/x-protobuf")
        .bearer_auth(token)
        .body(batch.encode_to_vec())
        .send()
        .await
        .expect("submit synthetic OTLP metrics")
        .error_for_status()
        .expect("successful OTLP HTTP response")
        .bytes()
        .await
        .expect("read OTLP response");
    assert!(!body.windows(7).any(|s| s == b"PRIVATE"));
    Ack::decode(body).expect("decode OTLP acknowledgement")
}

fn receiver_token(dir: &Path) -> String {
    private_token(dir, "auth")
}

fn private_token(dir: &Path, name: &str) -> String {
    use std::os::unix::fs::OpenOptionsExt;
    let token = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join(name))
        .unwrap()
        .write_all(token.as_bytes())
        .unwrap();
    token
}

async fn check_native_http_requests(client: &reqwest::Client, hp: &str, token: &str) {
    let post = || {
        client
            .post(format!("http://127.0.0.1:{hp}/v1/metrics"))
            .header("content-type", "application/x-protobuf")
    };
    assert_eq!(post().send().await.unwrap().status(), 401);
    assert_eq!(
        post()
            .bearer_auth(token)
            .header("content-encoding", "gzip")
            .body("PRIVATE")
            .send()
            .await
            .unwrap()
            .status(),
        415
    );
    assert_eq!(
        post()
            .bearer_auth(token)
            .body(vec![255; 300_000])
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
    assert_eq!(
        post()
            .bearer_auth(token)
            .body(vec![255])
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    for (kind, expected) in [
        ("Application/X-Protobuf ; version=1", 200),
        ("application/x-protobuf-other", 415),
    ] {
        let response = client
            .post(format!("http://127.0.0.1:{hp}/v1/metrics"))
            .header("content-type", kind)
            .bearer_auth(token)
            .body(Batch::default().encode_to_vec())
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), expected, "{kind}");
    }
}

async fn check_native_delta_replay(server: &Server, start: u64, send: impl AsyncFn(Batch) -> Ack) {
    let delta = |a, b| native(start + a, start + b, 80, AggregationTemporality::Delta);
    assert!(send(delta(1, 3)).await.partial_success.is_some());
    server
        .expect(&[
            EIGHTY,
            r#"ai_otlp_duplicate_points_total{transport="http"} 1"#,
            r#"ai_otlp_out_of_order_points_total{transport="http"} 1"#,
        ])
        .await;
    assert!(send(delta(2, 3)).await.partial_success.is_none());
    assert!(send(delta(2, 3)).await.partial_success.is_none());
    for (kind, n) in [("input", 400), ("cacheRead", 600), ("cacheCreation", 25)] {
        let mut batch = native(start, start + 1, n, AggregationTemporality::Delta);
        let Some(Data::Sum(sum)) = &mut batch.resource_metrics[0].scope_metrics[0].metrics[0].data
        else {
            panic!()
        };
        let attr = sum.data_points[0]
            .attributes
            .iter_mut()
            .find(|a| a.key == "type")
            .unwrap();
        attr.value.as_mut().unwrap().value = Some(StringValue(kind.into()));
        for _ in 0..2 {
            assert!(send(batch.clone()).await.partial_success.is_none());
        }
    }
    server
        .expect(&[
            r#"ai_tokens_total{agent="claude",model="demo",type="input"} 400"#,
            r#"ai_tokens_total{agent="claude",model="demo",type="cache_read"} 600"#,
            r#"ai_tokens_total{agent="claude",model="demo",type="cache_write"} 25"#,
        ])
        .await;
    let mut echo = delta(3, 4);
    echo.resource_metrics[0].scope_metrics[0].metrics[0].name = "ai_tokens".into();
    assert!(send(echo).await.partial_success.is_some());
    assert!(
        send(native(
            start + 3,
            start + 4,
            999,
            AggregationTemporality::Cumulative
        ))
        .await
        .partial_success
        .is_none()
    );
    server
        .expect(&[
            r#"ai_tokens_total{agent="claude",model="demo",type="output"} 160"#,
            r#"ai_exporter_metrics_rejected_total{reason="invalid",source="otlp"} 2"#,
            r#"ai_exporter_metrics_rejected_total{reason="unmapped",source="otlp"} 4"#,
        ])
        .await;
    let (a, b) = tokio::join!(send(delta(6, 8)), send(delta(6, 8)));
    assert!(a.partial_success.is_none() && b.partial_success.is_none());
    assert!(send(delta(4, 6)).await.partial_success.is_some());
    server
        .expect(&[
            r#"ai_tokens_total{agent="claude",model="demo",type="output"} 240"#,
            r#"ai_otlp_interval_gaps_total{transport="http"} 1"#,
        ])
        .await;
    for (offset, count, expected) in [(0, 513, 513), (0, 512, 0), (512, 512, 4)] {
        let mut batch = delta(6, 8);
        let Some(Data::Sum(sum)) = &mut batch.resource_metrics[0].scope_metrics[0].metrics[0].data
        else {
            panic!()
        };
        let point = sum.data_points.remove(0);
        sum.data_points = (offset..offset + count)
            .map(|i| {
                let mut p = point.clone();
                p.attributes[0].value.as_mut().unwrap().value =
                    Some(StringValue(format!("PRIVATE-{i}")));
                p
            })
            .collect();
        let ack = send(batch).await;
        assert_eq!(
            ack.partial_success.map_or(0, |p| p.rejected_data_points),
            expected
        );
    }
    server
        .expect(&[r#"ai_tokens_total{agent="claude",model="demo",type="output"} 81840"#])
        .await;
}

#[tokio::test]
async fn active_seconds_do_not_change_token_coverage_or_double_count_retries() {
    let temp = tempdir().unwrap();
    let token = receiver_token(temp.path());
    let (server, port, _) =
        Server::native(temp.path(), &["--native-mapping", "claude-activity"], false);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let start = now_nanos();
    let active = |offset, kind: &str, seconds| {
        let mut batch = native(start, start + offset, 0, AggregationTemporality::Cumulative);
        let metric = &mut batch.resource_metrics[0].scope_metrics[0].metrics[0];
        metric.name = "claude_code.active_time.total".into();
        metric.unit = "s".into();
        let Some(Data::Sum(s)) = &mut metric.data else {
            panic!()
        };
        s.data_points[0].attributes =
            native_attributes(&[("session.id", "PRIVATE-session"), ("type", kind)]);
        s.data_points[0].value = Some(Value::AsDouble(seconds));
        batch
    };
    let send = async |batch: &Batch| {
        post_native(&client, &port, &token, batch)
            .await
            .partial_success
            .is_none()
    };
    assert!(!send(&active(1, "PRIVATE-type", 10.)).await);
    assert!(!send(&active(1, "cli", -1.)).await);
    assert!(send(&active(2, "cli", 10.)).await);
    assert!(send(&active(2, "user", 20.)).await);
    assert!(send(&active(3, "cli", 15.)).await);
    assert!(!send(&active(4, "cli", 10_000_000.)).await);
    for _ in 0..2 {
        assert!(send(&active(5, "cli", 75.25)).await);
        assert!(send(&active(3, "user", 23.5)).await);
    }
    let body = server
        .expect(&[
            r#"ai_active_time_seconds_total{agent="claude",type="cli"} 65.25"#,
            r#"ai_active_time_seconds_total{agent="claude",type="user"} 3.5"#,
            r#"ai_otlp_duplicate_points_total{transport="http"} 2"#,
        ])
        .await;
    assert!(!body.contains("PRIVATE"));
    assert!(!body.contains("ai_tokens_total{"));
    assert!(!body.contains(r#"ai_collector_feature_up{agent="claude",feature="tokens"} 1"#));
}

#[tokio::test]
async fn native_writer_authenticated_replay_and_overlap() {
    use opentelemetry_proto::tonic::collector::metrics::v1::metrics_service_client::MetricsServiceClient;
    let dir = tempdir().unwrap();
    let path = dir.path().join("claude");
    fs::write(&path, "").unwrap();
    let token = receiver_token(dir.path());
    let (server, hp, gp) = Server::native(dir.path(), &["--claude", "claude"], true);
    let gp = gp.unwrap();
    server.expect(&[UP]).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    check_native_http_requests(&client, &hp, &token).await;
    let send = async |batch: Batch| post_native(&client, &hp, &token, &batch).await;
    let mut rpc = MetricsServiceClient::connect(format!("http://127.0.0.1:{gp}"))
        .await
        .unwrap();
    assert_eq!(
        rpc.export(Batch::default()).await.unwrap_err().code(),
        tonic::Code::Unauthenticated
    );
    let start = now_nanos();
    let cumulative = |end, value| {
        native(
            start,
            start + end,
            value,
            AggregationTemporality::Cumulative,
        )
    };
    assert!(send(cumulative(1, 120)).await.partial_success.is_none());
    append(&path, &row("matched", 80));
    let body = server
        .expect(&[
            r#"ai_collector_records_processed_total{agent="claude"} 1"#,
            r#"ai_tokens_total{agent="claude",model="demo",type="output"} 0"#,
        ])
        .await;
    assert!(!body.contains("PRIVATE"));
    let mut mixed = cumulative(2, 200);
    let metrics = &mut mixed.resource_metrics[0].scope_metrics[0].metrics;
    let mut other = metrics[0].clone();
    other.name = "PRIVATE.other".into();
    let Some(Data::Sum(sum)) = &mut other.data else {
        panic!()
    };
    sum.data_points.resize(3, sum.data_points[0].clone());
    metrics.push(other);
    let mut req = Request::new(mixed);
    req.metadata_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    assert_eq!(
        rpc.export(req)
            .await
            .unwrap()
            .into_inner()
            .partial_success
            .unwrap()
            .rejected_data_points,
        3
    );
    server
        .expect(&[
            EIGHTY,
            r#"ai_collector_feature_up{agent="claude",feature="tokens"} 1"#,
            r#"ai_exporter_metrics_rejected_total{reason="unmapped",source="otlp"} 3"#,
            r#"ai_exporter_metrics_rejected_total{reason="invalid",source="otlp"} 0"#,
        ])
        .await;
    assert!(send(cumulative(2, 200)).await.partial_success.is_none());
    assert_eq!(
        send(cumulative(1, 120))
            .await
            .partial_success
            .unwrap()
            .rejected_data_points,
        1
    );
    check_native_delta_replay(&server, start, send).await;
}

#[tokio::test]
async fn native_cumulative_baselines_preserve_small_increments() {
    use AggregationTemporality::{Cumulative, Delta};
    use Value::{AsDouble, AsInt};
    let dir = tempdir().unwrap();
    let token = receiver_token(dir.path());
    let (server, port, _) = Server::native(dir.path(), &[], false);
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let start = now_nanos();
    let send = async |a, b, value, temp| {
        let mut batch = native(start + a, start + b, 0, temp);
        let Some(Data::Sum(s)) = &mut batch.resource_metrics[0].scope_metrics[0].metrics[0].data
        else {
            panic!("expected the synthetic Claude sum")
        };
        s.data_points[0].value = Some(value);
        post_native(&client, &port, &token, &batch)
            .await
            .partial_success
            .is_none()
    };
    assert!(!send(0, 0, AsInt(100), Delta).await);
    assert!(send(0, 0, AsInt(100), Cumulative).await);
    assert!(send(0, 0, AsInt(100), Cumulative).await);
    // A lower value sharing the marker's start is a regression, not a new baseline.
    assert!(!send(0, 1, AsInt(90), Cumulative).await);
    assert!(send(0, 1, AsInt(180), Cumulative).await);
    server.expect(&[EIGHTY]).await;
    let big = 1_i64 << 32;
    let big_float = 2_f64.powi(32);
    assert!(send(1, 2, AsInt(big), Cumulative).await);
    assert!(!send(1, 3, AsInt(2 * big), Cumulative).await);
    assert!(send(1, 4, AsInt(big + 80), Cumulative).await);
    assert!(send(4, 4, AsDouble(big_float), Cumulative).await);
    assert!(!send(4, 4, AsDouble(100.), Cumulative).await);
    assert!(send(4, 6, AsDouble(big_float + 80.), Cumulative).await);
    assert!(!send(6, 7, AsInt(big), Delta).await);
    assert!(!send(6, 7, AsDouble(2_f64.powi(53)), Cumulative).await);
    assert!(!send(6, 7, AsInt(-1), Cumulative).await);
    server
        .expect(&[r#"ai_tokens_total{agent="claude",model="demo",type="output"} 240"#])
        .await;
}

#[tokio::test]
async fn rotated_codex_missing_intermediate_snapshot() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let base = format!(
        "{}{}",
        r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
"#,
        codex(120, 10)
    );
    fs::write(&path, &base).unwrap();
    let server = Server::start(dir.path(), &["--codex", "session"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    append(&path, &codex(200, 10));
    server
        .expect(&[r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 80"#])
        .await;
    fs::rename(&path, dir.path().join("previous")).unwrap();
    fs::write(&path, &base).unwrap();
    server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 5"#])
        .await;
    append(&path, &codex(280, 10));
    server
        .expect(&[r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 160"#])
        .await;
}

#[tokio::test]
async fn codex_total_only_gap_survives_restart_and_regression() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let args = ["--codex", "session"];
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let counts = |input, output, total| {
        snapshot(
            &serde_json::json!({"input_tokens":input,"output_tokens":output,"total_tokens":total}),
        )
    };
    fs::write(
        &path,
        format!(
            "{}{}",
            r#"{"type":"session_meta","payload":{"id":"gap"}}
"#,
            counts(1000, 80, 1080)
        ),
    )
    .unwrap();
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    let gap = snapshot(&serde_json::json!({"total_tokens":1117}));
    append(&path, &gap);
    let body = server
        .expect(&[r#"ai_unclassified_tokens_total{agent="codex",model="unknown"} 37"#])
        .await;
    assert!(!body.contains("ai_tokens_total{"));
    drop(server);
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    // A total-only gap must not let an older output value become the new baseline.
    append(&path, &counts(1100, 20, 1120));
    append(&path, &counts(1050, 100, 1150));
    let body = server
        .expect(&[
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 1"#,
            r#"ai_reported_tokens_total{agent="codex",model="unknown"} 33"#,
            r#"ai_unclassified_tokens_total{agent="codex",model="unknown"} 33"#,
        ])
        .await;
    assert!(!body.contains("ai_tokens_total{"));
    // Input-only activity is valid even though output is unchanged.
    append(&path, &counts(1150, 100, 1250));
    let body = server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="unknown",type="input_inclusive"} 100"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="output_inclusive"} 0"#,
            r#"ai_reported_tokens_total{agent="codex",model="unknown"} 133"#,
            r#"ai_unclassified_tokens_total{agent="codex",model="unknown"} 33"#,
        ])
        .await;
    assert!(!body.contains("type=\"cache_read\""));
}

#[tokio::test]
async fn codex_rejects_impossible_deltas_and_preserves_zero() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let counts = |input, cached, total| {
        snapshot(
            &serde_json::json!({"input_tokens":input,"cached_input_tokens":cached,"output_tokens":80,"total_tokens":total}),
        )
    };
    fs::write(
        &path,
        format!(
            "{}{}",
            r#"{"type":"session_meta","payload":{"id":"conflict"}}
"#,
            counts(100, 0, 200)
        ),
    )
    .unwrap();
    let server = Server::start(dir.path(), &["--codex", "session"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    // Both snapshots look plausible in isolation. The first has 15 cached in
    // 10 new inputs. The second has 20 new inputs in just 10 reported tokens.
    append(&path, &counts(110, 15, 210));
    append(&path, &counts(120, 0, 210));
    append(&path, &counts(130, 0, 235));
    server
        .expect(&[
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 2"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="input"} 30"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="cache_read"} 0"#,
            r#"ai_reported_tokens_total{agent="codex",model="unknown"} 35"#,
            r#"ai_unclassified_tokens_total{agent="codex",model="unknown"} 5"#,
        ])
        .await;
}

fn check_snapshot_points(first: &Batch, next: &Batch) {
    // The exporter observes a snapshot after collection, so the next
    // snapshot must report the point count we actually received.
    let first_count: usize = first
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .flat_map(|s| &s.metrics)
        .map(|m| match &m.data {
            Some(Data::Gauge(g)) => g.data_points.len(),
            Some(Data::Sum(s)) => s.data_points.len(),
            _ => panic!("unexpected idle instrument"),
        })
        .sum();
    let size = next
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .flat_map(|s| &s.metrics)
        .find(|m| m.name == "ai_exporter_snapshot_points")
        .unwrap();
    let Some(Data::Gauge(g)) = &size.data else {
        panic!()
    };
    assert_eq!(size.unit, "{point}");
    assert_eq!(
        g.data_points[0].value,
        Some(Value::AsInt(i64::try_from(first_count).unwrap()))
    );
}

#[tokio::test]
async fn grpc_throttling_requires_recovery_signal_and_respects_delay() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tonic::Code;
    use tonic_types::{ErrorDetails, StatusExt};
    struct Throttle {
        attempt: AtomicUsize,
        tx: mpsc::Sender<(Instant, Batch)>,
    }
    #[tonic::async_trait]
    impl MetricsService for Throttle {
        async fn export(&self, request: Request<Batch>) -> Result<Response<Ack>, Status> {
            self.tx
                .send((Instant::now(), request.into_inner()))
                .await
                .unwrap();
            let throttle = |code, ms| {
                Status::with_error_details(
                    code,
                    "PRIVATE",
                    ErrorDetails::with_retry_info(Some(Duration::from_millis(ms))),
                )
            };
            match self.attempt.fetch_add(1, Ordering::SeqCst) {
                0 => Err(Status::resource_exhausted("PRIVATE")),
                1 => Err(throttle(Code::ResourceExhausted, 300)),
                2 => Err(throttle(Code::Unavailable, 300)),
                4 => Err(throttle(Code::ResourceExhausted, 61_000)),
                _ => Ok(Response::new(Ack::default())),
            }
        }
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let (tx, mut rx) = mpsc::channel(64);
    let relay = tokio::spawn(async move {
        tonic::transport::Server::builder()
            .add_service(MetricsServiceServer::new(Throttle {
                attempt: AtomicUsize::new(0),
                tx,
            }))
            .serve_with_incoming(TcpListenerStream::new(listener))
            .await
            .unwrap();
    });
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("source"), "").unwrap();
    let server = Server::start(
        dir.path(),
        &[
            "--claude",
            "source",
            "--otlp-grpc",
            &port,
            "--export-ms",
            "100",
        ],
    );
    let mut calls = Vec::new();
    for _ in 0..6 {
        calls.push(
            timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap(),
        );
    }
    assert_ne!(calls[0].1, calls[1].1);
    check_snapshot_points(&calls[0].1, &calls[1].1);
    for i in [1, 2] {
        assert_eq!(calls[i].1, calls[i + 1].1);
        assert!(calls[i + 1].0.duration_since(calls[i].0) >= Duration::from_millis(i as u64 * 300));
    }
    assert_ne!(calls[4].1, calls[5].1);
    server
        .expect(&[
            r#"ai_exporter_export_retries_total{destination="grpc"} 2"#,
            r#"ai_exporter_metrics_dropped_total{destination="grpc",reason="rejected"} >0"#,
            r#"ai_exporter_metrics_dropped_total{destination="grpc",reason="retry_exhausted"} >0"#,
        ])
        .await;
    relay.abort();
}

#[tokio::test]
async fn oversized_snapshot_is_distinct_from_queue_pressure() {
    use std::fmt::Write as _;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let dir = tempdir().unwrap();
    let mut rows = String::new();
    for model in [
        "demo",
        "claude-sonnet-4-6",
        "claude-opus-4-6",
        "gpt-5",
        "gpt-5.4",
        "claude-fable-5-2",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "gpt-6.2-astra",
    ] {
        let mut event: serde_json::Value = serde_json::from_str(&row(model, 80)).unwrap();
        event["message"]["model"] = model.into();
        event["message"]["usage"] = serde_json::json!({"input_tokens":5,"output_tokens":80,"cache_read_input_tokens":5,"cache_creation_input_tokens":10});
        writeln!(rows, "{event}").unwrap();
    }
    fs::write(dir.path().join("source"), rows).unwrap();
    let server = Server::start(
        dir.path(),
        &[
            "--claude",
            "source",
            "--otlp-http",
            &port,
            "--export-ms",
            "200",
            "--queue-points",
            "64",
        ],
    );
    let body = server.expect(&[
        r#"ai_exporter_metrics_dropped_total{destination="http",reason="snapshot_too_large"} >0"#,
        r#"ai_exporter_metrics_dropped_total{destination="http",reason="queue_full"} 0"#,
    ]).await;
    let size = body
        .lines()
        .find_map(|line| line.strip_prefix(r#"ai_exporter_snapshot_points{destination="http"} "#))
        .unwrap()
        .parse::<u64>()
        .unwrap();
    assert!(size > 64);
    let schema = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .arg("config-schema")
        .output()
        .unwrap();
    let schema: serde_json::Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(schema["properties"]["queue_points"]["minimum"], 64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn blocked_destination_retries_identical_snapshot_and_bounds_queue() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let (tx, mut rx) = mpsc::channel(64);
    let count = Arc::new(AtomicUsize::new(0));
    let app = Router::new().route(
        "/v1/metrics",
        post(move |body: Bytes| async move {
            let attempt = count.fetch_add(1, Ordering::SeqCst);
            tx.send((Instant::now(), body)).await.unwrap();
            if attempt == 0 {
                (
                    axum::http::StatusCode::SERVICE_UNAVAILABLE,
                    [("retry-after", "1")],
                    vec![],
                )
            } else if attempt == 2 {
                (
                    axum::http::StatusCode::BAD_REQUEST,
                    [("content-type", "application/x-protobuf")],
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
    let path = dir.path().join("source");
    fs::write(&path, row("old", 10)).unwrap();
    let server = Server::start(
        dir.path(),
        &[
            "--claude",
            "source",
            "--otlp-http",
            &port,
            "--export-ms",
            "100",
            "--queue-points",
            "64",
        ],
    );
    let (started, first) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    append(&path, &row("live", 80));
    server
        .expect(&[
            EIGHTY,
            r#"ai_exporter_queue_capacity{destination="http"} 64"#,
            r#"ai_exporter_queue_size{destination="http"} >0"#,
            r#"ai_exporter_metrics_dropped_total{destination="http",reason="queue_full"} >0"#,
        ])
        .await;
    let (retried, second) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(retried.duration_since(started) >= Duration::from_millis(950));
    assert_eq!(
        Batch::decode(first).unwrap(),
        Batch::decode(second).unwrap()
    );
    // An invalid request is terminal. The following queued snapshot is different.
    let (_, third) = rx.recv().await.unwrap();
    let (_, fourth) = rx.recv().await.unwrap();
    assert_ne!(third, fourth);
    server
        .expect(&[
            EIGHTY,
            r#"ai_exporter_export_retries_total{destination="http"} 1"#,
            r#"ai_exporter_metrics_dropped_total{destination="http",reason="rejected"} >0"#,
            r#"ai_exporter_metrics_sent_total{destination="http"} >0"#,
            r#"ai_exporter_last_success_timestamp_seconds{destination="http"} >0"#,
        ])
        .await;
    task.abort();
}

fn limits(timestamp: i64, pool: &str, primary: u32, secondary: u32, reset: i64) -> String {
    let timestamp = time::OffsetDateTime::from_unix_timestamp(timestamp)
        .unwrap()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    format!(
        "{}\n",
        serde_json::json!({"type":"event_msg","timestamp":timestamp,
        "payload":{"type":"token_count","rate_limits":{"limit_id":pool,"limit_name":"PRIVATE",
          "primary":{"window_minutes":10080,"used_percent":primary,"resets_at":reset},
          "secondary":{"window_minutes":300,"used_percent":secondary,"resets_at":reset}
        }}})
    )
}

#[tokio::test]
async fn independent_quota_slots_expire_and_lifecycle_replay_is_suppressed() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    fs::write(&path, "").unwrap();
    let server = Server::start(
        dir.path(),
        &["--codex", "session", "--codex-quota", "--quota-ttl", "15"],
    );
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let header = r#"{"type":"session_meta","payload":{"id":"PRIVATE","cli_version":"0.177.3","creator_user_id":"PRIVATE"}}
{"type":"event_msg","payload":{"type":"task_complete","turn_id":"PRIVATE","last_agent_message":"PRIVATE"}}
"#;
    append(&path, &header.repeat(2));
    append(&path, &limits(now - 3, "codex", 65, 110, now + 2));
    append(&path, &limits(now - 3, "codex_spark", 50, 5, now + 80));
    let first=server.expect(&[
        r#"ai_agent_build_info{agent="codex",version="0.177.3"} 1"#,
        r#"ai_sessions_started_total{agent="codex"} 1"#,
        r#"ai_turns_total{agent="codex"} 1"#,
        r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.35"#,
        r#"ai_quota_remaining_ratio{agent="codex",bucket="secondary",scope="local",window="five_hour"} 0"#,
        r#"ai_quota_exhausted{agent="codex",bucket="secondary",scope="local",window="five_hour"} 1"#,
        r#"ai_quota_remaining_ratio{agent="codex",bucket="spark_primary",scope="local",window="weekly"} 0.5"#,
        r#"ai_quota_remaining_ratio{agent="codex",bucket="spark_secondary",scope="local",window="five_hour"} 0.95"#,
    ]).await;
    assert_eq!(
        first
            .lines()
            .filter(|s| s.starts_with("ai_quota_available{"))
            .count(),
        4
    );
    append(&path, &limits(now - 2, "codex", 55, 100, now + 2));
    append(&path, &limits(now - 4, "codex", 90, 95, now + 2));
    server.expect(&[
        r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.45"#,
        r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#]).await;
    let expired=server.expect(&[
        r#"ai_quota_available{agent="codex",bucket="primary",scope="local",window="weekly"} 0"#,
        r#"ai_quota_available{agent="codex",bucket="spark_primary",scope="local",window="weekly"} 1"#]).await;
    assert!(!expired.contains(r#"ai_quota_remaining_ratio{agent="codex",bucket="primary""#));
    assert!(!expired.contains(r#"ai_quota_exhausted{agent="codex",bucket="secondary""#));
    append(&path, &limits(now + 2, "codex", 0, 0, now + 5000));
    server.expect(&[r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 1"#]).await;
    drop(server);
    let server = Server::start(dir.path(), &["--codex", "session"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    append(
        &path,
        &format!("{header}{}", limits(now, "PRIVATE", 0, 0, now + 5000)),
    );
    let body = server
        .expect(&[
            r#"ai_sessions_started_total{agent="codex"} 0"#,
            r#"ai_turns_total{agent="codex"} 0"#,
            r#"ai_collector_duplicates_suppressed_total{agent="codex"} 1"#,
        ])
        .await;
    assert!(!body.contains("ai_quota_"));
}

#[tokio::test]
async fn malformed_quota_does_not_hide_valid_tokens() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    fs::write(
        &path,
        format!(
            "{}{}",
            r#"{"type":"session_meta","payload":{"id":"private","cli_version":"0.1.0-PRIVATE"}}
"#,
            codex(20, 0)
        ),
    )
    .unwrap();
    let server = Server::start(dir.path(), &["--codex", "session", "--codex-quota"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    append(
        &path,
        &codex(100, 0).replace("\"info\"", r#""rate_limits":{"limit_id":"PRIVATE"},"info""#),
    );
    let body = server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 80"#,
            r#"ai_collector_feature_enabled{agent="codex",feature="quota"} 1"#,
            r#"ai_collector_feature_enabled{agent="codex",feature="account_attribution"} 0"#,
            r#"ai_collector_quota_rejections_total{agent="codex",reason="unknown_bucket"} 1"#,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 0"#,
            r#"ai_collector_feature_up{agent="codex",feature="tokens"} 1"#,
            r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#,
        ])
        .await;
    assert!(!body.contains("ai_agent_build_info") && !body.contains("ai_quota_"));
}

fn unmapped_batch(start: u64) -> Batch {
    use opentelemetry_proto::tonic::{
        common::v1::{ArrayValue, any_value::Value::ArrayValue as Array},
        resource::v1::Resource,
    };
    let mut batch = native(start, start + 1, 80, AggregationTemporality::Delta);
    batch.resource_metrics[0].resource = Some(Resource {
        attributes: vec![KeyValue {
            key: "service.name".into(),
            value: Some(AnyValue {
                value: Some(Array(ArrayValue {
                    values: vec![AnyValue {
                        value: Some(StringValue("PRIVATE".into())),
                    }],
                })),
            }),
            ..Default::default()
        }],
        ..Default::default()
    });
    batch
}

fn apply_mapping(batch: &mut Batch, mapping: &str, start: u64) -> &'static str {
    use opentelemetry_proto::tonic::metrics::v1::{Histogram, HistogramDataPoint};
    let metric = &mut batch.resource_metrics[0].scope_metrics[0].metrics[0];
    let Some(Data::Sum(sum)) = &mut metric.data else {
        panic!()
    };
    let point = &mut sum.data_points[0];
    if mapping == "codex" {
        metric.name = "codex.turn.token_usage".into();
        point.attributes[2].key = "token_type".into();
        metric.data = Some(Data::Histogram(Histogram {
            data_points: vec![HistogramDataPoint {
                attributes: point.attributes.clone(),
                start_time_unix_nano: start,
                time_unix_nano: start + 1,
                count: 2,
                sum: Some(80.),
                bucket_counts: vec![1, 1],
                explicit_bounds: vec![35.],
                ..Default::default()
            }],
            aggregation_temporality: AggregationTemporality::Delta as i32,
        }));
        r#"ai_tokens_total{agent="codex",model="demo",type="output_inclusive"} 80"#
    } else {
        metric.name = "gen_ai.client.inference.usage.output_tokens".into();
        point.attributes[1].key = "gen_ai.response.model".into();
        point.attributes[2].key = "agent".into();
        r#"ai_tokens_total{agent="agy",model="demo",type="output_inclusive"} 80"#
    }
}

async fn check_codex_mapping_health(
    server: &Server,
    batch: &Batch,
    start: u64,
    send: impl AsyncFn(&Batch) -> bool,
) {
    use opentelemetry_proto::tonic::metrics::v1::HistogramDataPoint;
    let healthy = [
        r#"ai_collector_feature_up{agent="codex",feature="tokens"} 1"#,
        r#"ai_collector_feature_up{agent="codex",feature="native_otlp"} 1"#,
    ];
    let degraded = [
        r#"ai_collector_feature_up{agent="codex",feature="tokens"} 0"#,
        r#"ai_collector_feature_up{agent="codex",feature="native_otlp"} 0"#,
        r#"ai_collector_capability{agent="codex",feature="tokens"} 1"#,
        r#"ai_collector_capability{agent="codex",feature="native_otlp"} 1"#,
    ];
    let mut unrelated = batch.clone();
    unrelated.resource_metrics[0].scope_metrics[0].metrics[0].name = "codex.turn.duration".into();
    assert!(!send(&unrelated).await);
    server.expect(&healthy).await;

    let turns = |points: &[(u64, Option<f64>)]| {
        let mut next = batch.clone();
        let Some(Data::Histogram(h)) =
            &mut next.resource_metrics[0].scope_metrics[0].metrics[0].data
        else {
            panic!()
        };
        h.data_points = points
            .iter()
            .map(|&(offset, sum)| HistogramDataPoint {
                start_time_unix_nano: start + offset,
                time_unix_nano: start + offset + 1,
                sum,
                ..h.data_points[0].clone()
            })
            .collect();
        next
    };
    assert!(!send(&turns(&[(1, None)])).await);
    server.expect(&degraded).await;
    assert!(send(batch).await);
    server.expect(&degraded).await;
    assert!(!send(&turns(&[(1, None), (1, Some(80.))])).await);
    server.expect(&degraded).await;
    assert!(send(&turns(&[(2, Some(80.))])).await);
    server.expect(&healthy).await;
    server
        .expect(&[r#"ai_tokens_total{agent="codex",model="demo",type="output_inclusive"} 240"#])
        .await;
}

#[tokio::test]
async fn explicit_native_mappings_require_matching_shape_and_unit() {
    for mapping in ["codex", "genai-agy"] {
        let dir = tempdir().unwrap();
        let token = receiver_token(dir.path());
        let Capture {
            port: output,
            batches: mut rx,
            task: relay,
        } = grpc_collector().await;
        let (server, port, _) = Server::native(
            dir.path(),
            &[
                "--otlp-grpc",
                &output,
                "--export-ms",
                "100",
                "--native-mapping",
                mapping,
            ],
            false,
        );
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for signal in ["logs", "traces"] {
            let response = client
                .post(format!("http://127.0.0.1:{port}/v1/{signal}"))
                .bearer_auth(&token)
                .body("PRIVATE")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 404);
            assert!(!response.text().await.unwrap().contains("PRIVATE"));
        }
        let send = async |batch: &Batch| {
            post_native(&client, &port, &token, batch)
                .await
                .partial_success
                .is_none()
        };
        let start = now_nanos();
        let mut batch = unmapped_batch(start);
        assert!(!send(&batch).await);
        let expected = apply_mapping(&mut batch, mapping, start);
        assert!(!send(&batch).await);
        let agent = if mapping == "codex" { "codex" } else { "agy" };
        let body = server
            .expect(&[&format!(
                r#"ai_collector_feature_up{{agent="{agent}",feature="tokens"}} 0"#
            )])
            .await;
        assert!(!body.contains("ai_collector_capability{"));
        batch.resource_metrics[0].scope_metrics[0].metrics[0].unit = if mapping == "codex" {
            String::new()
        } else {
            "{token}".into()
        };
        if mapping == "codex" {
            for malformed in 0..4 {
                let mut bad = batch.clone();
                let Some(Data::Histogram(h)) =
                    &mut bad.resource_metrics[0].scope_metrics[0].metrics[0].data
                else {
                    panic!()
                };
                let p = &mut h.data_points[0];
                match malformed {
                    0 => p.sum = None,
                    1 => p.count = 1,
                    2 => p.sum = Some(80.5),
                    _ => p.attributes.push(p.attributes[2].clone()),
                }
                assert!(!send(&bad).await);
            }
        }
        assert!(send(&batch).await && send(&batch).await);
        let body = server
            .expect(&[
                expected,
                r#"ai_otlp_duplicate_points_total{transport="http"} 1"#,
            ])
            .await;
        assert!(!body.contains("ai_turns_total{"));
        tokens(
            &mut rx,
            &[("ai_tokens", agent, "demo", "output_inclusive", 80)],
        )
        .await;
        if mapping == "codex" {
            check_codex_mapping_health(&server, &batch, start, send).await;
        }
        relay.abort();
        drop(server);
        assert!(
            !fs::read(dir.path().join("state/live.sqlite"))
                .unwrap()
                .windows(7)
                .any(|w| w == b"PRIVATE")
        );
    }
}

#[tokio::test]
async fn late_rows_never_turn_back_freshness_and_unknown_time_stays_absent() {
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let dir = tempdir().unwrap();
    let path = dir.path().join("source");
    fs::write(&path, "").unwrap();
    let server = Server::start(dir.path(), &["--claude", "source"]);
    let body = server.expect(&[UP]).await;
    assert!(!body.contains("ai_collector_last_event_timestamp_seconds"));
    let t = OffsetDateTime::now_utc().unix_timestamp();
    let mut rows = String::new();
    for (id, seconds) in [
        ("later", t + 2),
        ("earlier", t + 1),
        ("old", t - 86400 * 90),
    ] {
        let stamp = OffsetDateTime::from_unix_timestamp(seconds)
            .unwrap()
            .format(&Rfc3339)
            .unwrap();
        rows.push_str(&row(id, 40).replacen('{', &format!(r#"{{"timestamp":"{stamp}","#), 1));
    }
    append(&path, &rows);
    let body = server
        .expect(&[
            UP,
            EIGHTY,
            r#"ai_collector_records_processed_total{agent="claude"} 3"#,
        ])
        .await;
    let expected = format!(
        r#"ai_collector_last_event_timestamp_seconds{{agent="claude"}} {}"#,
        t + 2
    );
    assert!(
        body.lines().any(|s| s == expected),
        "latest source timestamp regressed"
    );
}

#[tokio::test]
async fn headless_result_excludes_checkpoints_retries_and_ambiguous_resumes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("PRIVATE");
    fs::write(&path, "").unwrap();
    let server = Server::start(dir.path(), &["--agy-headless", "PRIVATE"]);
    let up = r#"ai_collector_up{agent="agy"} 1"#;
    server.expect(&[up]).await;
    let row = serde_json::json!({"conversation_id":"PRIVATE","status":"SUCCESS","response":"PRIVATE",
        "usage":{"input_tokens":1000,"output_tokens":80,"cache_read_tokens":600,"thinking_tokens":30,"total_tokens":1080}});
    let step = serde_json::json!({"event":"step_update","step_update":{"usage":row["usage"]}});
    let result = serde_json::json!({"event":"result","result":row});
    let resume = row
        .to_string()
        .replace("1080", "1090")
        .replace(":80", ":90");
    append(&path, &format!("{step}\n{result}\n{row}\n{resume}\n"));
    let body = server
        .expect(&[
            up,
            r#"ai_tokens_total{agent="agy",model="unknown",type="input"} 1000"#,
            r#"ai_tokens_total{agent="agy",model="unknown",type="cache_read"} 600"#,
            r#"ai_tokens_total{agent="agy",model="unknown",type="output"} 50"#,
            r#"ai_tokens_total{agent="agy",model="unknown",type="reasoning"} 30"#,
            r#"ai_reported_tokens_total{agent="agy",model="unknown"} 1080"#,
            r#"ai_collector_duplicates_suppressed_total{agent="agy"} 1"#,
            r#"ai_collector_accounting_discrepancies_total{agent="agy"} 1"#,
        ])
        .await;
    assert_eq!(
        body.lines()
            .filter(|s| s.starts_with("ai_tokens_total{"))
            .count(),
        4
    );
}

#[tokio::test]
async fn watched_roots_find_new_sessions_without_replaying_the_baseline() {
    use std::os::unix::fs::symlink;
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for path in ["claude/old", "codex", "brain/one/.system_generated/logs"] {
        fs::create_dir_all(root.join(path)).unwrap();
    }
    fs::write(root.join("claude/old/start.jsonl"), row("old", 999)).unwrap();
    let args = [
        "--claude-root",
        "claude",
        "--codex-root",
        "codex",
        "--agy-root",
        "brain",
    ];
    let server = Server::start(root, &args);
    server
        .expect(&[
            UP,
            r#"ai_collector_up{agent="codex"} 1"#,
            r#"ai_tokens_total{agent="claude",model="demo",type="output"} 0"#,
        ])
        .await;
    let stamp = (OffsetDateTime::now_utc() + time::Duration::seconds(2))
        .format(&Rfc3339)
        .unwrap();
    let timed = |r: String| r.replacen('{', &format!(r#"{{"timestamp":"{stamp}","#), 1);
    fs::create_dir_all(root.join("claude/PRIVATE/child")).unwrap();
    let live = timed(row("fresh", 80)).replace("demo", "claude-opus-5-5");
    fs::write(
        root.join("claude/PRIVATE/child/task.jsonl"),
        format!(
            "{live}{}{}",
            row("undated", 300),
            timed(row("past", 500)).replace(&stamp, "2020-01-01T00:00:00Z")
        ),
    )
    .unwrap();
    fs::write(root.join("outside"), timed(row("outside", 50))).unwrap();
    symlink(root.join("outside"), root.join("claude/link.jsonl")).unwrap();
    fs::write(
        root.join("codex/fresh.jsonl"),
        format!(
            "{}{}{}{}",
            timed("{\"type\":\"session_meta\",\"payload\":{\"id\":\"PRIVATE\"}}\n".into()),
            timed("{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-6.3-astra\"}}\n".into()),
            timed(codex(100, 0)),
            timed(codex(180, 0))
        ),
    )
    .unwrap();
    let transcript=timed(r#"{"type":"PLANNER_RESPONSE","step_index":1,"source":"MODEL","status":"DONE","output_tokens":31}
"#.into());
    for name in ["one", "two"] {
        let logs = root.join(format!("brain/{name}/.system_generated/logs"));
        fs::create_dir_all(&logs).unwrap();
        fs::write(logs.join("transcript.jsonl"), &transcript).unwrap();
        fs::write(logs.join("unrelated.jsonl"), transcript.replace("31", "99")).unwrap();
    }
    let claude = r#"ai_tokens_total{agent="claude",model="claude-opus-5-5",type="output"} 80"#;
    server
        .expect(&[
            claude,
            r#"ai_tokens_total{agent="codex",model="gpt-6.3-astra",type="output"} 80"#,
            r#"ai_tokens_total{agent="agy",model="unknown",type="output_inclusive"} 62"#,
            r#"ai_collector_files_tracked{agent="claude"} 2"#,
            r#"ai_collector_files_tracked{agent="agy"} 2"#,
        ])
        .await;
    fs::write(root.join("claude/copy.jsonl"), &live).unwrap();
    server
        .expect(&[
            claude,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
        ])
        .await;
    fs::rename(root.join("codex"), root.join("hidden")).unwrap();
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 0"#, UP])
        .await;
    fs::rename(root.join("hidden"), root.join("codex")).unwrap();
    drop(server);
    let resumed = Server::start(root, &args);
    let body = resumed
        .expect(&[
            UP,
            r#"ai_collector_up{agent="codex"} 1"#,
            r#"ai_collector_files_tracked{agent="agy"} 2"#,
        ])
        .await;
    assert!(
        !body
            .lines()
            .any(|l| l.starts_with("ai_tokens_total{") && !l.ends_with(" 0"))
    );
}

#[tokio::test]
async fn watched_quota_uses_observation_time_even_if_reset_moves_earlier() {
    let dir = tempdir().unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let path = dir.path().join("a.jsonl");
    fs::write(&path, limits(now - 400, "codex", 5, 6, now + 900)).unwrap();
    fs::write(
        dir.path().join("b.jsonl"),
        limits(now - 3, "codex", 9, 10, now + 898),
    )
    .unwrap();
    fs::write(
        dir.path().join("c.jsonl"),
        limits(now - 600, "codex", 2, 3, now + 905),
    )
    .unwrap();
    let server = Server::start(dir.path(), &["--codex-root", ".", "--codex-quota"]);
    let body = server.expect(&[
        r#"ai_collector_up{agent="codex"} 1"#,
        r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.91"#,
    ]).await;
    assert!(!body.contains(r#"reason="out_of_order""#));
    append(&path, &limits(now - 1, "codex", 15, 20, now + 897));
    server.expect(&[r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.85"#]).await;
}

#[tokio::test]
async fn quota_orders_snapshots_within_one_second() {
    let dir = tempdir().unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp() - 1;
    let snapshot = |fraction: &str, used| {
        limits(now, "codex", used, 10, now + 500).replace("Z\"", &format!(".{fraction}Z\""))
    };
    fs::write(
        dir.path().join("session"),
        format!(
            "{}{}{}{}",
            snapshot("100", 20),
            snapshot("900", 100),
            snapshot("900", 100),
            snapshot("400", 30)
        ),
    )
    .unwrap();
    let server = Server::start(dir.path(), &["--codex", "session", "--codex-quota"]);
    server.expect(&[
        r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0"#,
        r#"ai_quota_exhausted{agent="codex",bucket="primary",scope="local",window="weekly"} 1"#,
        &format!(r#"ai_quota_last_observation_timestamp_seconds{{agent="codex",bucket="primary",scope="local",window="weekly"}} {now}"#),
    ]).await;
}

#[tokio::test]
async fn oversized_codex_content_does_not_mask_usage_failures() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let header = r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}"#;
    let large = |kind: &str, payload: &str| {
        format!(
            r#"{{"timestamp":"2026-01-01T00:00:00Z","ordinal":1,"type":"{kind}","payload":{{"type":"{payload}","content":"{}"}}}}
"#,
            "PRIVATE".repeat(310_000)
        )
    };
    fs::write(&path, format!("{header}\n{}", codex(120, 0))).unwrap();
    let server = Server::start(dir.path(), &["--codex", "session"]);
    server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 2"#])
        .await;
    append(&path, &large("response_item", "message"));
    append(&path, &large("event_msg", "item_completed"));
    let valid = r#"ai_collector_feature_up{agent="codex",feature="tokens"} 1"#;
    server
        .expect(&[
            r#"ai_collector_records_processed_total{agent="codex"} 4"#,
            r#"ai_collector_parse_errors_total{agent="codex",reason="oversize"} 0"#,
            valid,
        ])
        .await;
    append(&path, &large("event_msg", "token_count"));
    append(&path, &large("event_msg", "new_event"));
    server
        .expect(&[
            r#"ai_collector_parse_errors_total{agent="codex",reason="oversize"} 2"#,
            r#"ai_collector_feature_up{agent="codex",feature="tokens"} 0"#,
        ])
        .await;
    append(&path, &codex(200, 0));
    server
        .expect(&[
            valid,
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 80"#,
        ])
        .await;
}

#[tokio::test]
async fn idle_codex_features_recover_without_hiding_a_bad_quota() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let away = dir.path().join("away");
    fs::write(&path, "").unwrap();
    let server = Server::start(dir.path(), &["--codex", "session", "--codex-quota"]);
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let sessions = r#"ai_collector_feature_up{agent="codex",feature="sessions"} 1"#;
    let turns = r#"ai_collector_feature_up{agent="codex",feature="turns"} 1"#;
    let valid = r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#;
    let invalid = r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#;
    server.expect(&[up]).await;
    let t = time::OffsetDateTime::now_utc().unix_timestamp();
    append(
        &path,
        r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
{"type":"event_msg","payload":{"type":"task_complete","turn_id":"PRIVATE"}}
"#,
    );
    append(&path, &limits(t, "codex", 20, 5, t + 120));
    server.expect(&[up, sessions, turns, valid]).await;
    for quota in [valid, invalid] {
        if quota == invalid {
            append(&path, &limits(t, "PRIVATE", 20, 5, t + 120));
            server.expect(&[up, invalid]).await;
        }
        fs::rename(&path, &away).unwrap();
        server
            .expect(&[
                r#"ai_collector_up{agent="codex"} 0"#,
                r#"ai_collector_feature_up{agent="codex",feature="sessions"} 0"#,
                r#"ai_collector_feature_up{agent="codex",feature="turns"} 0"#,
                invalid,
            ])
            .await;
        fs::rename(&away, &path).unwrap();
        server
            .expect(&[
                up,
                sessions,
                turns,
                quota,
                r#"ai_sessions_started_total{agent="codex"} 1"#,
                r#"ai_turns_total{agent="codex"} 1"#,
            ])
            .await;
    }
}

#[tokio::test]
async fn future_codex_samples_never_advance_the_live_watermark() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let args = ["--codex", "session"];
    let future = |n| codex(n, 0).replacen('{', r#"{"timestamp":"2099-01-01T00:00:00Z","#, 1);
    let current = |n| {
        codex(n, 0).replacen(
            '{',
            &format!(
                r#"{{"timestamp":"{}","#,
                time::OffsetDateTime::now_utc()
                    .format(&time::format_description::well_known::Rfc3339)
                    .unwrap()
            ),
            1,
        )
    };
    let meta = r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
"#;
    fs::write(&path, format!("{meta}{}{}", future(800), current(100))).unwrap();
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    append(
        &path,
        &format!("{}{}{}", future(100), future(900), current(180)),
    );
    server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 80"#,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 3"#,
        ])
        .await;
    drop(server);
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    append(&path, &current(210));
    server
        .expect(&[r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 30"#])
        .await;
}

#[tokio::test]
async fn verified_codex_child_counts_usage_without_a_new_session_start() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("child");
    fs::write(&path, "").unwrap();
    let server = Server::start(dir.path(), &["--codex", "child"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    let header = serde_json::json!({"type":"session_meta","ordinal":41,"payload":{"id":"child","history_mode":"paginated","forked_from_id":"parent","forked_from_ordinal_exclusive":41,"history_base":{"thread_id":"parent","end_ordinal_exclusive":41}}});
    let token = |ord, n| codex(n, 0).replacen('{', &format!(r#"{{"ordinal":{ord},"#), 1);
    append(
        &path,
        &format!("{header}\n{}{}", token(42, 120), token(43, 200)),
    );
    server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 80"#,
            r#"ai_sessions_started_total{agent="codex"} 0"#,
        ])
        .await;
}

#[path = "live/recovery.rs"]
mod recovery;

#[path = "live/agy_quota.rs"]
mod agy_quota;
#[path = "live/claude_quota.rs"]
mod claude_quota;

#[path = "live/opencode.rs"]
mod opencode;

#[tokio::test]
async fn codex_routes_distinguish_absent_unknown_and_conflicting_headers() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("session");
    let header = |id: &str, route: serde_json::Value| {
        format!(
            "{}\n",
            serde_json::json!({"type":"session_meta","payload":{"id":id,"model_provider":route}})
        )
    };
    let start = |id: &str, route| {
        format!(
            "{}{}{}",
            header(id, route),
            "{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5\"}}\n",
            codex(10, 0)
        )
    };
    fs::write(&path, start("a", serde_json::Value::Null)).unwrap();
    let server = Server::start(tmp.path(), &["--codex", "session"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    append(&path, &codex(20, 0));
    let body = server
        .expect(&[r#"ai_tokens_total{agent="codex",model="gpt-5",type="output"} 10"#])
        .await;
    assert!(!body.contains("ai_provider_tokens_total{"));
    let sample = |route: &str, n: u32| {
        format!(
            r#"ai_provider_tokens_total{{agent="codex",model="gpt-5",provider="{route}",type="output"}} {n}"#
        )
    };
    append(
        &path,
        &(header("a", "openai".into())
            + &header("a", serde_json::Value::Null)
            + &header("a", "openai".into())
            + &codex(40, 0)),
    );
    server.expect(&[&sample("openai", 20)]).await;
    append(&path, &(header("a", "openrouter".into()) + &codex(70, 0)));
    server
        .expect(&[&sample("openai", 20), &sample("unknown", 30)])
        .await;
    for value in ["PRIVATE".into(), serde_json::json!({"PRIVATE":true})] {
        let source = tempdir().unwrap();
        let file = source.path().join("session");
        fs::write(&file, start("b", value)).unwrap();
        let custom = Server::start(source.path(), &["--codex", "session"]);
        custom
            .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
            .await;
        append(&file, &codex(20, 0));
        custom.expect(&[&sample("unknown", 10)]).await;
    }
}

#[tokio::test]
async fn quota_health_follows_the_last_eligible_row_across_poll_boundaries() {
    for split in [false, true] {
        let dir = tempdir().unwrap();
        let path = dir.path().join("session");
        fs::write(&path, "").unwrap();
        let server = Server::start(dir.path(), &["--codex", "session", "--codex-quota"]);
        server
            .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
            .await;
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        let up = r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#;
        let down = r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#;
        let rejected =
            r#"ai_collector_quota_rejections_total{agent="codex",reason="unknown_bucket"} 1"#;
        let regression =
            r#"ai_collector_quota_rejections_total{agent="codex",reason="out_of_order"} 2"#;
        let line = |offset, pool, used| limits(now - offset, pool, used, 5, now + 1600);
        append(&path, &line(10, "codex", 30));
        server.expect(&[up]).await;
        let bad = line(9, "PRIVATE", 50);
        let good = line(8, "codex", 24);
        if split {
            append(&path, &bad);
            server.expect(&[rejected, down]).await;
            append(&path, &good);
        } else {
            append(&path, &(bad + &good));
        }
        let first=server.expect(&[rejected,r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.76"#]).await;
        assert!(first.contains(up), "split {split}");
        append(&path, &(line(11, "codex", 30) + &line(7, "codex", 20)));
        server.expect(&[up,regression,r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.8"#]).await;
        // Reversing the rows leaves the final check down. An exact repeat
        // is neutral and cannot repair a failed validation.
        append(
            &path,
            &(line(6, "codex", 10) + &line(5, "PRIVATE", 10) + &line(6, "codex", 10)),
        );
        server
            .expect(&[
                down,
                r#"ai_collector_quota_rejections_total{agent="codex",reason="unknown_bucket"} 2"#,
            ])
            .await;
    }
}

fn gemini_batch(start: u64, end: u64, live: bool) -> Batch {
    let mut batch = native(start, start + end, 0, AggregationTemporality::Cumulative);
    let metric = &mut batch.resource_metrics[0].scope_metrics[0].metrics[0];
    metric.name = "gemini_cli.token.usage".into();
    metric.unit.clear();
    let Some(Data::Sum(sum)) = &mut metric.data else {
        panic!()
    };
    let template = sum.data_points.pop().unwrap();
    for (kind, increment) in [
        ("input", 1000),
        ("cache", 600),
        ("thought", 30),
        ("output", 50),
        ("tool", 7),
    ] {
        let mut point = template.clone();
        point.value = Some(Value::AsInt(if live { 120 + increment } else { 120 }));
        point.attributes = native_attributes(&[
            ("type", kind),
            ("model", "gemini-2.5-pro"),
            ("session.id", "PRIVATE-session"),
            ("installation.id", "PRIVATE-machine"),
            ("user.email", "PRIVATE-email"),
        ]);
        sum.data_points.push(point);
    }
    batch
}

#[tokio::test]
async fn gemini_cli_counts_only_disjoint_categories_across_cumulative_retries() {
    let dir = tempdir().unwrap();
    let auth = receiver_token(dir.path());
    let Capture {
        port: output,
        batches: mut rx,
        task: relay,
    } = grpc_collector().await;
    let (server, port, _) = Server::native(
        dir.path(),
        &[
            "--native-mapping",
            "gemini",
            "--otlp-grpc",
            &output,
            "--export-ms",
            "100",
        ],
        false,
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let send = async |batch: &Batch| {
        post_native(&client, &port, &auth, batch)
            .await
            .partial_success
            .is_none()
    };
    let start = now_nanos();
    let usage = |end, live| gemini_batch(start, end, live);
    let mut bad = usage(1, false);
    let metric = &mut bad.resource_metrics[0].scope_metrics[0].metrics[0];
    metric.unit = "bytes".into();
    assert!(!send(&bad).await);
    let metric = &mut bad.resource_metrics[0].scope_metrics[0].metrics[0];
    metric.unit.clear();
    let Some(Data::Sum(points)) = &mut metric.data else {
        panic!()
    };
    for p in &mut points.data_points {
        p.attributes.retain(|a| a.key != "session.id");
    }
    assert!(!send(&bad).await);
    assert!(send(&usage(2, false)).await);
    let live = usage(3, true);
    assert!(send(&live).await && send(&live).await);
    let body=server.expect(&[
        r#"ai_tokens_total{agent="gemini",model="gemini-2.5-pro",type="input_inclusive"} 1000"#,
        r#"ai_included_tokens_total{agent="gemini",model="gemini-2.5-pro",type="cache_read"} 600"#,
        r#"ai_tokens_total{agent="gemini",model="gemini-2.5-pro",type="reasoning"} 30"#,
        r#"ai_tokens_total{agent="gemini",model="gemini-2.5-pro",type="tool_input"} 7"#,
        r#"ai_tokens_total{agent="gemini",model="gemini-2.5-pro",type="output"} 50"#,
        r#"ai_otlp_duplicate_points_total{transport="http"} 5"#,
    ]).await;
    assert!(!body.contains("PRIVATE"));
    assert_eq!(
        body.lines()
            .filter(|s| s.starts_with("ai_tokens_total{"))
            .count(),
        4
    );
    tokens(
        &mut rx,
        &[
            (
                "ai_tokens",
                "gemini",
                "gemini-2.5-pro",
                "input_inclusive",
                1000,
            ),
            ("ai_tokens", "gemini", "gemini-2.5-pro", "output", 50),
            ("ai_tokens", "gemini", "gemini-2.5-pro", "reasoning", 30),
            ("ai_tokens", "gemini", "gemini-2.5-pro", "tool_input", 7),
        ],
    )
    .await;
    relay.abort();
}
