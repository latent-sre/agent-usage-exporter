use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
fn forecast(root: &Path, rows: &[Value], at: u64) -> Value {
    let path = root.join("observations.jsonl");
    fs::write(
        &path,
        rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(root)
        .args(["forecast", "--directory", ".", "--as-of", &at.to_string()])
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    serde_json::from_slice(&result.stdout).unwrap()
}
fn sample(at: u64, reset: u64, left: f64) -> Value {
    json!({"agent":"codex","bucket":"primary","window":"weekly","at":at,"reset":reset,"remaining":left})
}
#[test]
fn shared_readings_use_percentage_points_per_hour_and_expire() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![
        sample(6400, 46000, 0.40),
        sample(8200, 46000, 0.375),
        sample(10000, 46000, 0.35),
    ];
    rows.push(rows[2].clone());
    rows.push(sample(10500, 46000, 0.1));
    let value = forecast(dir.path(), &rows, 10000);
    let r = &value["meters"][0];
    assert_eq!(r["observed_remaining_percent"], 35.0);
    assert_eq!(r["projection"]["sustainable_points_per_hour"], 3.5);
    assert_eq!(r["projection"]["exhaustion_at"], 35200);
    assert_eq!(r["projection"]["unused_percent"], 0.0);
    assert_eq!(r["independent_windows"], 1);
    assert_eq!(
        forecast(dir.path(), &rows, 10300)["meters"][0]["withheld"],
        "stale"
    );
    for (left, reason) in [(0.45, "discontinuous"), (0.35, "sparse")] {
        let mut weak = rows[..3].to_vec();
        weak[2]["remaining"] = json!(left);
        if reason == "sparse" {
            weak.remove(1);
        }
        assert_eq!(
            forecast(dir.path(), &weak, 10000)["meters"][0]["withheld"],
            reason
        );
    }
    let steady = [
        sample(6400, 46000, 0.5),
        sample(8200, 46000, 0.5),
        sample(10000, 46000, 0.5),
    ];
    let value = forecast(dir.path(), &steady, 10000);
    assert!(value["meters"][0]["projection"]["exhaustion_at"].is_null());
    assert_eq!(value["meters"][0]["projection"]["unused_percent"], 50.0);
}

#[test]
fn backtest_uses_one_prediction_per_completed_window_and_no_future_consumption() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![];
    for i in 0..5 {
        let t = 10000 + i * 604800;
        // 10 points per hour. At the third reading 10 points remain, with
        // 2h to reset. In the fourth window consumption stops instead.
        for (delta, left) in [(0, 0.2), (1800, 0.15), (3600, 0.10)] {
            rows.push(sample(t + delta, t + 10800, left));
        }
        if i < 4 {
            let end = if i == 3 {
                sample(t + 10799, t + 10800, 0.1)
            } else {
                sample(t + 7260, t + 10800, 0.0)
            };
            rows.push(end);
        }
    }
    let v = forecast(dir.path(), &rows, 10000 + 4 * 604800 + 3600);
    let score = &v["meters"][0]["backtest"];
    assert_eq!(score["recent"]["windows"], 4);
    assert_eq!(score["recent"]["timed"], 3);
    assert_eq!(score["recent"]["absolute_error_seconds"], 180);
    assert_eq!(score["recent"]["false_warnings"], 1);
    assert_eq!(score["same_weekday_utc"]["withheld"], 2);
    assert_eq!(score["same_weekday_utc"]["timed"], 1);
}

#[tokio::test]
async fn opted_in_live_capture_is_private_and_scoped() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let token = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    fs::write(root.join("auth"), &token).unwrap();
    fs::set_permissions(root.join("auth"), fs::Permissions::from_mode(0o600)).unwrap();
    let now = time::OffsetDateTime::now_utc();
    let stamp = now
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let reset = now.unix_timestamp() + 3600;
    let row = json!({"type":"event_msg","timestamp":stamp,"payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"resets_at":reset,"used_percent":65},"account":"PRIVATE"}}});
    fs::write(
        root.join("source"),
        format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"PRIVATE\"}}}}\n{row}\n"),
    )
    .unwrap();
    struct Server(std::process::Child);
    impl Drop for Server {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let trend = root.join("trend");
    fs::create_dir(&trend).unwrap();
    fs::set_permissions(&trend, fs::Permissions::from_mode(0o700)).unwrap();
    let log = trend.join("observations.jsonl");
    fs::write(&log, "{\"agent\":\"cod").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    let mut server = Server(
        Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(root)
            .args([
                "serve",
                "--port",
                "0",
                "--codex",
                "source",
                "--codex-quota",
                "--forecast-dir",
                "trend",
                "--scrape-token-file",
                "auth",
            ])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let url = url.trim().replace("/metrics", "/api/v1/forecast");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
    for _ in 0..100 {
        let text = client
            .get(&url)
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        if text.contains("observed_remaining_percent") {
            let result: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(result["invalid_rows"], 0);
            assert_eq!(result["incomplete_tail"], false);
            let metrics = client
                .get(url.replace("/api/v1/forecast", "/metrics"))
                .bearer_auth(&token)
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap();
            assert!(metrics.contains("ai_forecast_recorder_up 1"));
            assert_eq!(result["meters"][0]["observed_remaining_percent"], 35.0);
            assert_eq!(result["meters"][0]["observed_subsec_ns"], now.nanosecond());
            assert_eq!(result["meters"][0]["withheld"], "sparse");
            assert!(
                !fs::read_to_string(root.join("trend/observations.jsonl"))
                    .unwrap()
                    .contains("PRIVATE")
            );
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no observation")
}

#[test]
fn elapsed_agy_reset_is_scoped_to_one_meter() {
    let dir = tempfile::tempdir().unwrap();
    let ended = json!({"agent":"agy","bucket":"gemini-5h","window":"five_hour","at":9999,"reset":9900,"remaining":0.3});
    let result = forecast(
        dir.path(),
        &[
            sample(6400, 46000, 0.4),
            sample(8200, 46000, 0.375),
            sample(10000, 46000, 0.35),
            ended,
        ],
        10000,
    );
    assert_eq!(result["meters"][0]["withheld"], "stale");
    assert_eq!(result["meters"][0]["backtest"]["recent"]["windows"], 0);
    assert_eq!(result["meters"][1]["projection"]["exhaustion_at"], 35200);
}

#[test]
fn fractional_observations_survive_out_of_order_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let mut early = sample(6400, 46000, 0.40);
    early["subsec_ns"] = json!(100_000_000);
    let mut later = sample(6400, 46000, 0.39);
    later["subsec_ns"] = json!(200_000_000);
    let mut final_read = sample(10000, 46000, 0.35);
    final_read["subsec_ns"] = json!(100_000_000);
    let result = forecast(dir.path(), &[later, early, final_read], 10000);
    assert_eq!(result["meters"][0]["projection"]["exhaustion_at"], 35200);
}

#[test]
fn recovery_after_a_gap_or_changed_reset_uses_only_the_clean_suffix() {
    let dir = tempfile::tempdir().unwrap();
    for (at, reset, left) in [
        (5400, 18000, 0.60),
        (1800, 18000, 0.99),
        (1800, 19000, 0.60),
    ] {
        let mut rows = vec![
            sample(0, 18000, 0.9),
            sample(600, 18000, 0.8),
            sample(1200, 18000, 0.7),
            sample(at, reset, left),
            sample(at + 300, reset, left - 0.01),
        ];
        assert_eq!(
            forecast(dir.path(), &rows, at + 300)["meters"][0]["withheld"],
            "discontinuous"
        );
        rows.push(sample(at + 600, reset, left - 0.02));
        assert_eq!(
            forecast(dir.path(), &rows, at + 600)["meters"][0]["projection"]["points_per_hour"],
            12.0
        );
    }
}

#[test]
fn incomplete_append_does_not_disable_other_forecasts() {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let expected = forecast(
        dir.path(),
        &[
            sample(1000, 18000, 0.8),
            sample(1300, 18000, 0.7),
            sample(1600, 18000, 0.6),
        ],
        1600,
    );
    let path = dir.path().join("observations.jsonl");
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(b"{\"agent\":\"cod").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(dir.path())
        .args(["forecast", "--directory", ".", "--as-of", "1600"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let parsed: Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(parsed["meters"], expected["meters"]);
    assert_eq!(parsed["incomplete_tail"], true);
}
