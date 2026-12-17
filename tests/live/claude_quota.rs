use super::*;
use serde_json::json;
use std::os::unix::fs::{MetadataExt, symlink};

fn send(dir: &Path, data: &[u8], success: bool) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(dir)
        .args(["claude-quota", "--directory", "quota"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(data).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.stdout.is_empty() && !String::from_utf8_lossy(&output.stderr).contains("PRIVATE")
    );
    assert_eq!(output.status.success(), success);
}
fn limits(dir: &Path, windows: serde_json::Value, success: bool) {
    let input = json!({"cwd":"PRIVATE","session_id":"PRIVATE","rate_limits":windows});
    send(dir, input.to_string().as_bytes(), success);
}
fn reset() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600
}

#[test]
fn status_line_keeps_only_valid_bounded_snapshots() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let file = root.join("quota/claude-quota.json");
    send(root, br#"{"session_id":"PRIVATE"}"#, true);
    limits(root, json!({"spend_limit":{"used_usd":99}}), true);
    assert!(!file.exists());
    let next = reset();
    let window = json!({"used_percentage":23.5,"resets_at":next,"account":"PRIVATE"});
    limits(
        root,
        json!({"five_hour":window,"spend_limit":{"period":"PRIVATE"}}),
        true,
    );
    let original = fs::read_to_string(&file).unwrap();
    assert!(!original.contains("PRIVATE") && !original.contains("spend"));
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        file.parent().unwrap().metadata().unwrap().mode() & 0o777,
        0o700
    );
    for bad in [json!(-0.1), json!(101), json!("PRIVATE")] {
        limits(
            root,
            json!({"five_hour":{"used_percentage":bad,"resets_at":next}}),
            false,
        );
    }
    for bad in [1, next + 18000, u64::MAX] {
        limits(
            root,
            json!({"five_hour":{"used_percentage":5,"resets_at":bad}}),
            false,
        );
    }
    send(root, &vec![b' '; 1024 * 1024 + 1], false);
    limits(root, json!({"five_hour":window}), true);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let foreign = root.join("quota/live.sqlite");
    fs::write(&foreign, "PRIVATE").unwrap();
    limits(root, json!({"seven_day":window}), false);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    fs::remove_file(foreign).unwrap();
    fs::rename(&file, root.join("other")).unwrap();
    symlink(root.join("other"), &file).unwrap();
    limits(root, json!({"seven_day":window}), false);
    assert!(file.is_symlink());
}

#[tokio::test]
async fn claude_quota_is_independent_of_tokens_codex_and_polling() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("claude"), "").unwrap();
    fs::write(root.join("codex"), "").unwrap();
    let args = [
        "--claude",
        "claude",
        "--codex",
        "codex",
        "--claude-quota-dir",
        "quota",
        "--quota-ttl",
        "3",
    ];
    let server = Server::start(root, &args);
    let down = r#"ai_collector_feature_up{agent="claude",feature="quota"} 0"#;
    let up = r#"ai_collector_feature_up{agent="claude",feature="quota"} 1"#;
    let body = server
        .expect(&[
            UP,
            down,
            r#"ai_collector_feature_enabled{agent="codex",feature="quota"} 0"#,
        ])
        .await;
    assert!(!body.contains("ai_quota_"));
    let next = reset();
    let first = json!({"used_percentage":23.5,"resets_at":next});
    limits(root, json!({"five_hour":first}), true);
    limits(
        root,
        json!({"seven_day":{"used_percentage":100,"resets_at":next}}),
        true,
    );
    append(&root.join("claude"), &row("ok", 80));
    let ratio = r#"ai_quota_remaining_ratio{agent="claude",bucket="five_hour",scope="local",window="five_hour"} 0.765"#;
    let exhausted =
        r#"ai_quota_exhausted{agent="claude",bucket="seven_day",scope="local",window="weekly"} 1"#;
    server.expect(&[up, EIGHTY, ratio, exhausted]).await;
    drop(server);
    let server = Server::start(root, &args);
    server.expect(&[up, ratio, exhausted]).await;
    let body = server.expect(&[
        r#"ai_quota_available{agent="claude",bucket="five_hour",scope="local",window="five_hour"} 0"#,
        r#"ai_quota_available{agent="claude",bucket="seven_day",scope="local",window="weekly"} 0"#,
    ]).await;
    assert!(!body.contains("ai_quota_remaining_ratio{") && !body.contains("ai_quota_exhausted{"));
    let file = root.join("quota/claude-quota.json");
    let saved = fs::read(&file).unwrap();
    replace_quota_snapshot(&file, b"PRIVATE");
    let rejection = r#"ai_collector_quota_rejections_total{agent="claude",reason="schema"} 1"#;
    server.expect(&[UP, down, rejection]).await;
    tokio::time::sleep(Duration::from_millis(1150)).await;
    server.expect(&[down, rejection]).await;
    replace_quota_snapshot(&file, &saved);
    limits(
        root,
        json!({"five_hour":{"used_percentage":0,"resets_at":next}}),
        true,
    );
    let full = r#"ai_quota_remaining_ratio{agent="claude",bucket="five_hour",scope="local",window="five_hour"} 1"#;
    let body = server.expect(&[up, rejection, full]).await;
    assert!(!body.contains(exhausted));
}

#[tokio::test]
async fn reset_expires_only_one_claude_window_even_after_restart() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("claude"), "").unwrap();
    let next = reset();
    limits(
        root,
        json!({
            "five_hour":{"used_percentage":40,"resets_at":next},
            "seven_day":{"used_percentage":50,"resets_at":next}
        }),
        true,
    );
    // Simulate a snapshot captured just before a reset, still within the TTL.
    let path = root.join("quota/claude-quota.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["five_hour"]["observed_ns"] = json!((next - 3610) * 1_000_000_000);
    saved["five_hour"]["resets_at"] = json!(next - 3601);
    fs::write(path, saved.to_string()).unwrap();
    let server = Server::start(root, &["--claude", "claude", "--claude-quota-dir", "quota"]);
    let body=server.expect(&[
        r#"ai_quota_available{agent="claude",bucket="five_hour",scope="local",window="five_hour"} 0"#,
        r#"ai_quota_remaining_ratio{agent="claude",bucket="seven_day",scope="local",window="weekly"} 0.5"#,
    ]).await;
    assert!(!body.contains(r#"ai_quota_remaining_ratio{agent="claude",bucket="five_hour""#));
}
