use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    os::unix::fs::MetadataExt,
    path::Path,
    process::{Command, Stdio},
};

fn sample(version: &str, elapsed: u64, api: Option<u64>) -> Value {
    json!({"session_id":"PRIVATE-session","version":version,"model":{"id":"demo"},
           "cwd":"PRIVATE","cost":{"total_duration_ms":elapsed,"total_api_duration_ms":api},
           "context_window":{"total_input_tokens":65000,"context_window_size":100_000,"used_percentage":78,
           "current_usage":{"input_tokens":10000,"cache_read_input_tokens":50000,"cache_creation_input_tokens":5000,"output_tokens":900}}})
}

fn capture(dir: &Path, work: &str, data: &Value, expected: bool) {
    let mut proc = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(dir)
        .args([
            "claude-session",
            "--directory",
            "sessions",
            "--workload",
            work,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    writeln!(proc.stdin.take().unwrap(), "{data}").unwrap();
    let output = proc.wait_with_output().unwrap();
    assert_eq!(output.status.success(), expected);
    assert!(
        output.stdout.is_empty() && !String::from_utf8_lossy(&output.stderr).contains("PRIVATE")
    );
}

fn report(dir: &Path) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(dir)
        .args(["sessions", "--directory", "sessions"])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("PRIVATE"));
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn resumed_sessions_never_reassign_elapsed_time_at_a_version_or_workload_change() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let path = root.join("sessions/sessions.json");
    let a = sample("2.1.90", 1000, Some(150));
    capture(root, "coding", &a, true);
    let initial = fs::read(&path).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().mode() & 0o077, 0);
    assert!(!String::from_utf8_lossy(&initial).contains("PRIVATE"));
    capture(root, "coding", &a, true);
    assert_eq!(fs::read(&path).unwrap(), initial);
    capture(root, "coding", &sample("2.1.90", 41000, Some(2150)), true);
    capture(root, "coding", &sample("2.1.346", 51000, Some(9150)), true);
    capture(root, "coding", &sample("2.1.346", 81000, Some(10150)), true);
    capture(root, "review", &sample("2.1.346", 101_000, None), true);
    capture(root, "review", &sample("2.1.346", 111_000, None), true);
    let view = report(root);
    assert_eq!(
        view["sessions"][0]["context"],
        json!({"used":65000,"limit":100_000})
    );
    assert_eq!(view["sessions"][0]["elapsed_ms"], 111_000);
    assert_eq!(view["samples"], 6);
    assert_eq!(view["excluded_intervals"], 2);
    for (v, work, elapsed, api) in [
        ("2.1.90", "coding", 40000, json!(2000)),
        ("2.1.346", "coding", 30000, json!(1000)),
        ("2.1.346", "review", 10000, Value::Null),
    ] {
        let current = view["comparisons"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["version"] == v && r["workload"] == work)
            .unwrap();
        assert_eq!(current["totals"]["elapsed_ms"], elapsed);
        assert_eq!(current["totals"]["api_ms"], api);
        assert_eq!(current["totals"]["intervals"], 1);
    }
    let final_state = fs::read(&path).unwrap();
    capture(root, "review", &a, false);
    capture(root, "review", &sample("PRIVATE", 200_000, None), false);
    assert_eq!(fs::read(&path).unwrap(), final_state);
}

#[test]
fn context_excludes_output_preserves_zero_and_rejects_inconsistent_components() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut a = sample("2.1.346", 0, Some(0));
    a["context_window"]["total_input_tokens"] = json!(64000);
    capture(root, "tests", &a, false);
    a["context_window"]["total_input_tokens"] = Value::Null;
    capture(root, "tests", &a, true);
    assert_eq!(report(root)["sessions"][0]["context"]["used"], 65000);
    a["context_window"] = json!({"context_window_size":50000,"total_input_tokens":0});
    capture(root, "tests", &a, true);
    assert_eq!(report(root)["sessions"][0]["context"]["used"], 0);
    a["context_window"] = Value::Null;
    capture(root, "tests", &a, true);
    assert!(report(root)["sessions"][0]["context"].is_null());
}

#[path = "common/process.rs"]
mod guard;

#[tokio::test]
async fn busiest_context_expires_as_a_unit_without_writing_token_metrics() {
    use std::io::{BufRead, BufReader};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let mut first = sample("2.1.90", 100, Some(80));
    capture(root, "coding", &first, true);
    first["session_id"] = json!("PRIVATE-other");
    first["context_window"] = json!({"context_window_size":200_000,"total_input_tokens":80000});
    capture(root, "coding", &first, true);
    let mut service = guard::Process(
        Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(root)
            .args([
                "serve",
                "--port",
                "0",
                "--claude-session-dir",
                "sessions",
                "--poll-ms",
                "50",
                "--session-ttl",
                "300",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(service.0.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let wait = async |expected: &str| {
        tokio::time::timeout(std::time::Duration::from_secs(8), async {
            loop {
                let body = client
                    .get(url.trim())
                    .send()
                    .await
                    .unwrap()
                    .text()
                    .await
                    .unwrap();
                assert!(!body.contains("PRIVATE") && !body.contains("ai_tokens_total{"));
                if body.contains(expected) {
                    return body;
                }
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            }
        })
        .await
        .unwrap()
    };
    let used = r#"ai_context_used_tokens{agent="claude",model="demo"} 65000"#;
    let fresh = wait(used).await;
    assert!(fresh.contains(r#"ai_context_remaining_tokens{agent="claude",model="demo"} 35000"#));
    assert!(fresh.contains(r#"ai_context_utilization_ratio{agent="claude",model="demo"} 0.65"#));
    let path = root.join("sessions/sessions.json");
    let mut data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for entry in data["latest"].as_object_mut().unwrap().values_mut() {
        entry["at"] = json!(0);
    }
    fs::write(&path, data.to_string()).unwrap();
    let old = report(root);
    assert!(
        old["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["context"].is_null())
    );
    tokio::time::timeout(std::time::Duration::from_secs(6), async {
        loop {
            let body = client
                .get(url.trim())
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            if !body.lines().any(|l| l.starts_with("ai_context_")) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    fs::remove_file(path).unwrap();
    wait(r#"ai_collector_feature_up{agent="claude",feature="context"} 0"#).await;
}
