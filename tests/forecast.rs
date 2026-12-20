use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};
#[path = "common/process.rs"]
mod guard;
use guard::Process;

fn forecast(root: &Path, rows: &[Value], at: u64) -> Value {
    use std::fmt::Write;
    let mut text = String::new();
    for row in rows {
        writeln!(text, "{row}").unwrap();
    }
    forecast_text(root, &text, at)
}

fn forecast_text(root: &Path, text: &str, at: u64) -> Value {
    let path = root.join("observations.jsonl");
    fs::write(&path, text).unwrap();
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
fn a_warning_needs_an_outcome_beyond_the_prediction_prefix() {
    let dir = tempfile::tempdir().unwrap();
    // Consuming 29 points in 600 s with 1 point left predicts zero
    // at 600 + 600/29, or second 621. The third sample is itself within
    // five minutes of reset. It cannot prove this warning false.
    for (outcome, eligible, false_warnings, timed) in [
        (None, 0, 0, 0),
        (Some((610, 0.01)), 0, 0, 0),
        (Some((800, 0.01)), 1, 1, 0),
        (Some((650, 0.0)), 1, 0, 1),
    ] {
        let mut rows = vec![
            sample(0, 900, 0.30),
            sample(300, 900, 0.20),
            sample(600, 900, 0.01),
        ];
        if let Some((at, balance)) = outcome {
            rows.push(sample(at, 900, balance));
        }
        let week = 7 * 86400;
        for (offset, left) in [(0, 0.8), (300, 0.7), (600, 0.6)] {
            rows.push(sample(week + offset, week + 900, left));
        }
        let value = forecast(dir.path(), &rows, week + 600);
        let meter = &value["meters"][0];
        let score = &meter["backtest"];
        assert_eq!(score["recent"]["false_warnings"], false_warnings);
        assert_eq!(score["recent"]["timed"], timed);
        assert_eq!(score["recent"]["absolute_error_seconds"], timed * 29);
        assert_eq!(score["recent"]["windows"], eligible);
        assert_eq!(score["same_weekday_utc"]["windows"], eligible);
        assert_eq!(score["excluded"]["outcome_unknown"], 1 - eligible);
        assert_eq!(
            meter["projection"]["same_weekday_utc"]["support_windows"],
            eligible
        );
    }
}

#[test]
fn malformed_later_measurements_cannot_change_an_earlier_forecast() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![
        sample(0, 3600, 0.8),
        sample(300, 3600, 0.7),
        sample(600, 3600, 0.6),
    ];
    let before = forecast(dir.path(), &rows, 600);
    let mut malformed = sample(601, 3600, 0.5);
    malformed["remaining"] = json!("invalid");
    rows.push(malformed);
    let replay = forecast(dir.path(), &rows, 600);
    assert_eq!(replay["invalid_rows"], 0);
    assert_eq!(replay, before);
    let after = forecast(dir.path(), &rows, 601);
    assert_eq!(after["invalid_rows"], 1);
    assert_eq!(after["meters"], json!([]));
}

#[test]
fn backtest_uses_one_prediction_per_completed_window_and_no_future_consumption() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![];
    for i in 0..5 {
        let t = 10000 + i * 604_800;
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
    let v = forecast(dir.path(), &rows, 10000 + 4 * 604_800 + 3600);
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
    let marker = format!("PRIVATE-{}", getrandom::u64().unwrap());
    let row = json!({"type":"event_msg","timestamp":stamp,"payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"resets_at":reset,"used_percent":65},"account":marker}}});
    fs::write(
        root.join("source"),
        format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"PRIVATE\"}}}}\n{row}\n"),
    )
    .unwrap();
    let trend = root.join("trend");
    fs::create_dir(&trend).unwrap();
    fs::set_permissions(&trend, fs::Permissions::from_mode(0o700)).unwrap();
    let log = trend.join("observations.jsonl");
    fs::write(&log, "{\"agent\":\"cod").unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    let mut server = Process(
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
        assert!(!text.contains(&marker) && !text.contains(&token));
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
            assert!(!metrics.contains(&marker) && !metrics.contains(&token));
            assert!(metrics.contains("ai_forecast_recorder_up 1"));
            assert_eq!(result["meters"][0]["observed_remaining_percent"], 35.0);
            assert_eq!(result["meters"][0]["observed_subsec_ns"], now.nanosecond());
            assert_eq!(result["meters"][0]["withheld"], "sparse");
            assert!(
                !fs::read_to_string(root.join("trend/observations.jsonl"))
                    .unwrap()
                    .contains(&marker)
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

#[test]
fn scenario_rates_come_from_one_window_and_preserve_missing_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![
        sample(6400, 46000, 0.4),
        sample(8200, 46000, 0.375),
        sample(10000, 46000, 0.35),
    ];
    let value = forecast(dir.path(), &rows, 10000);
    let p = &value["meters"][0]["projection"];
    assert_eq!(p["support_windows"], 1);
    assert_eq!(p["observations"], 3);
    assert_eq!(p["same_weekday_utc"]["support_windows"], 0);
    assert_eq!(
        p["scenarios"],
        json!([
            {"multiplier":0.5,"points_per_hour":2.5,"exhaustion_at":null,"unused_percent":10.0},
            {"multiplier":1.0,"points_per_hour":5.0,"exhaustion_at":35200,"unused_percent":0.0},
            {"multiplier":1.5,"points_per_hour":7.5,"exhaustion_at":26800,"unused_percent":0.0}
        ])
    );
    for (key, reason) in [("remaining", "missing_ratio"), ("reset", "missing_reset")] {
        rows[2] = sample(10000, 46000, 0.35);
        rows[2][key] = Value::Null;
        let v = forecast(dir.path(), &rows, 10000);
        assert_eq!(v["meters"][0]["withheld"], reason);
        assert!(v["meters"][0]["projection"].is_null());
    }
}

#[test]
fn weekday_comparison_excludes_other_days_and_the_current_window() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![];
    // Days 0 and 7 consumed 5 and 7 points per hour. The intervening
    // day consumed 30. The next same-day prediction uses only (5+7)/2.
    for (day, delta) in [(0, 0.05), (1, 0.30), (7, 0.07), (14, 0.09)] {
        let t = 10000 + day * 86400;
        // On day 14, 20 points remain with two hours to go. Pooling
        // all weekdays predicts 28 points of use and a false warning.
        let initial = if day == 14 { 0.29 } else { 0.8 };
        for (seconds, left) in [
            (0, initial),
            (1800, initial - delta / 2.0),
            (3600, initial - delta),
            (10799, initial - delta),
        ] {
            let mut observation = sample(t + seconds, t + 10800, left);
            observation["window"] = json!("five_hour");
            rows.push(observation);
        }
    }
    let result = forecast(dir.path(), &rows, 10000 + 14 * 86400 + 3600);
    let m = &result["meters"][0];
    assert_eq!(m["independent_windows"], 4);
    assert_eq!(m["backtest"]["same_weekday_utc"]["withheld"], 3);
    let weekday = &m["projection"]["same_weekday_utc"];
    assert_eq!(weekday["support_windows"], 2);
    assert_eq!(weekday["points_per_hour"], 6.0);
    assert_eq!(weekday["above_historical_range"], true);
    let next = forecast(dir.path(), &rows, 10000 + 14 * 86400 + 10800);
    let scores = &next["meters"][0]["backtest"]["same_weekday_utc"];
    assert_eq!(scores["withheld"], 3);
    assert_eq!(scores["windows"], 4);
    assert_eq!(scores["support_windows"], 2);
    assert_eq!(scores["false_warnings"], 0);
}

#[test]
fn an_explicit_profile_cannot_be_switched_or_removed_in_place() {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("source"), "").unwrap();
    let open = |name: Option<&str>, state: &str, forecast: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"));
        command.current_dir(dir.path()).args([
            "serve",
            "--port",
            "0",
            "--codex",
            "source",
            "--codex-quota",
            "--forecast-dir",
            forecast,
            "--state-dir",
            state,
        ]);
        if let Some(name) = name {
            command.args(["--forecast-profile", name]);
        }
        command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let profile = format!("PRIVATE-{}", getrandom::u64().unwrap());
    let doctor = |alias: Option<&str>, state: &str, expected: bool| {
        let config = dir.path().join("config.toml");
        let option = alias.map_or_default(|a| format!("forecast_profile='{a}'"));
        fs::write(&config, format!("state_dir='{state}'\nforecast_dir='forecast'\ncodex_quota=true\n{option}\n[sources]\ncodex='source'")).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(dir.path())
            .args(["doctor", "--config", "config.toml"])
            .output()
            .unwrap();
        for data in [&output.stdout, &output.stderr] {
            assert!(!String::from_utf8_lossy(data).contains("PRIVATE"));
        }
        assert_eq!(output.status.success(), expected);
    };
    doctor(Some(&profile), "state", true);
    assert!(!dir.path().join("forecast").exists());
    assert!(!dir.path().join("state").exists());
    for (state, forecast) in [
        ("state", "forecast"),
        ("state", "forecast"),
        ("other", "other-trend"),
    ] {
        let mut writer = open(Some(&profile), state, forecast);
        let mut url = String::new();
        BufReader::new(writer.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        let _ = writer.kill();
        writer.wait().unwrap();
        assert!(url.starts_with("http://127.0.0.1:"));
    }
    let binding = dir.path().join("forecast/profile.keyed");
    let original = fs::read(&binding).unwrap();
    doctor(Some(&profile), "state", true);
    doctor(Some(&profile), "new-state", false);
    assert!(!dir.path().join("new-state").exists());
    doctor(Some(&profile), "other", false);
    for alias in [None, Some("PRIVATE-second")] {
        doctor(alias, "state", false);
        assert_eq!(fs::read(&binding).unwrap(), original);
        let mut writer = open(alias, "state", "forecast");
        let mut url = String::new();
        BufReader::new(writer.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        if !url.is_empty() {
            let _ = writer.kill();
        }
        let result = writer.wait_with_output().unwrap();
        assert!(url.is_empty() && !result.status.success());
        assert!(!String::from_utf8_lossy(&result.stderr).contains("PRIVATE"));
    }
    for entry in fs::read_dir(dir.path().join("forecast")).unwrap() {
        assert!(
            !fs::read_to_string(entry.unwrap().path())
                .unwrap()
                .contains(&profile)
        );
    }
}

#[test]
fn contradictory_instants_neither_score_nor_train_weekday_estimates() {
    let dir = tempfile::tempdir().unwrap();
    let start = 10_000;
    let reset = start + 10_800;
    let next = start + 604_800;
    let closed = [
        sample(start, reset, 0.20),
        sample(start + 1800, reset, 0.15),
        sample(start + 3600, reset, 0.10),
        sample(reset - 1, reset, 0.10),
    ];
    let current = [
        sample(next, next + 10_800, 0.5),
        sample(next + 1800, next + 10_800, 0.4),
        sample(next + 3600, next + 10_800, 0.3),
    ];
    // Exact duplicate receipts are harmless. Neither order of contradictory
    // terminal balances or third observations can establish a score.
    for (index, other, accepted) in [(2, 0.10, 1), (3, 0.10, 1), (2, 0.08, 0), (3, 0.0, 0)] {
        for offset in [0, 1] {
            let mut rows = closed.to_vec();
            let mut second = rows[index].clone();
            second["remaining"] = json!(other);
            rows.insert(index + offset, second);
            rows.extend_from_slice(&current);
            let value = forecast(dir.path(), &rows, next + 3600);
            let meter = &value["meters"][0];
            assert_eq!(meter["independent_windows"], 2);
            assert_eq!(
                meter["backtest"]["recent"]["windows"], accepted,
                "index={index} offset={offset}"
            );
            assert_eq!(meter["backtest"]["same_weekday_utc"]["windows"], accepted);
            assert_eq!(
                meter["backtest"]["excluded"]["conflicting_observations"],
                1 - accepted
            );
            assert_eq!(
                meter["projection"]["same_weekday_utc"]["support_windows"],
                accepted
            );
        }
    }
}

#[test]
fn simultaneous_conflicts_do_not_select_a_balance_or_reset_by_file_order() {
    let dir = tempfile::tempdir().unwrap();
    for reset in [18000, 19000] {
        let mut rows = vec![
            sample(0, 18000, 0.9),
            sample(600, 18000, 0.8),
            sample(1200, 18000, 0.7),
            sample(1200, reset, 0.3),
        ];
        let first = forecast(dir.path(), &rows, 1200);
        rows.swap(2, 3);
        assert_eq!(first, forecast(dir.path(), &rows, 1200));
        let meter = &first["meters"][0];
        assert!(meter["observed_remaining_percent"].is_null());
        assert_eq!(meter["reset"], json!((reset == 18000).then_some(reset)));
        assert_eq!(meter["withheld"], "conflicting_observations");
        rows.extend([sample(1500, 18000, 0.5), sample(1800, 18000, 0.48)]);
        assert!(forecast(dir.path(), &rows, 1800)["meters"][0]["projection"].is_null());
        rows.push(sample(2100, 18000, 0.46));
        assert_eq!(
            forecast(dir.path(), &rows, 2100)["meters"][0]["projection"]["observations"],
            3
        );
    }
}

#[test]
fn disputed_terminal_reset_preserves_clean_windows_in_all_twelve_orders() {
    let dir = tempfile::tempdir().unwrap();
    // Place the two distinct receipts in any two of four positions. The
    // other two are exact duplicates, so this generates 4 * 3 unique orders.
    for first in 0..4 {
        for last in (0..4).filter(|i| *i != first) {
            let mut deadlines = [20_900; 4];
            deadlines[first] = 20_800;
            deadlines[last] = 20_950;
            let mut rows = vec![
                sample(10_000, 20_800, 0.30),
                sample(11_800, 20_800, 0.20),
                sample(13_600, 20_800, 0.10),
            ];
            rows.extend(deadlines.map(|reset| sample(20_799, reset, 0.05)));
            let disputed = forecast(dir.path(), &rows, 20_949);
            let meter = &disputed["meters"][0];
            assert_eq!(meter["withheld"], "conflicting_observations");
            assert!(meter["reset"].is_null() && meter["observed_remaining_percent"].is_null());
            assert!(meter.get("disputed_until").is_none());
            assert_eq!(meter["backtest"]["excluded"]["conflicting_observations"], 0);
            assert_eq!(
                forecast(dir.path(), &rows, 20_950)["meters"][0]["backtest"]["excluded"]["conflicting_observations"],
                1
            );
            let mut early = rows.clone();
            early.push(sample(20_949, 30_000, 0.6));
            assert_eq!(
                forecast(dir.path(), &early, 20_949)["meters"][0]["independent_windows"],
                1
            );
            for t in [20_950, 614_800] {
                let mut trial = rows.clone();
                let next = t + 604_800;
                for start in [t, next] {
                    let reset = start + 10_800;
                    trial.extend([
                        sample(start, reset, 0.20),
                        sample(start + 1800, reset, 0.15),
                        sample(start + 3600, reset, 0.10),
                    ]);
                    if start == t {
                        trial.push(sample(start + 7260, reset, 0.0));
                    }
                }
                let result = forecast(dir.path(), &trial, next + 3600);
                let meter = &result["meters"][0];
                assert_eq!(meter["independent_windows"], 3, "{deadlines:?} at {t}");
                assert_eq!(meter["backtest"]["excluded"]["conflicting_observations"], 1);
                let recent = &meter["backtest"]["recent"];
                assert_eq!(recent["windows"], 1);
                assert_eq!(recent["timed"], 1);
                assert_eq!(recent["absolute_error_seconds"], 60);
                assert_eq!(
                    meter["projection"]["same_weekday_utc"]["support_windows"],
                    1
                );
            }
        }
    }
}

#[test]
fn missing_deadline_in_a_tie_cannot_establish_a_new_period() {
    let dir = tempfile::tempdir().unwrap();
    let mut missing = sample(10_000, 20_800, 0.1);
    missing["reset"] = Value::Null;
    let mut tied = [
        sample(10_000, 20_800, 0.1),
        missing,
        sample(10_000, 20_900, 0.1),
    ];
    for _ in 0..3 {
        let mut rows = tied.to_vec();
        rows.push(sample(614_800, 625_600, 0.2));
        let report = forecast(dir.path(), &rows, 614_800);
        assert_eq!(report["meters"][0]["independent_windows"], 1);
        tied.rotate_left(1);
    }
}

#[test]
fn exhausted_then_refilled_before_reset_cannot_validate_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![
        sample(0, 10800, 0.2),
        sample(1800, 10800, 0.15),
        sample(3600, 10800, 0.1),
        sample(7200, 10800, 0.0),
        sample(10799, 10800, 0.8),
    ];
    for i in 1..=2 {
        let t = i * 604_800;
        rows.extend([
            sample(t, t + 10800, 0.2),
            sample(t + 1800, t + 10800, 0.15),
            sample(t + 3600, t + 10800, 0.1),
        ]);
    }
    let report = forecast(dir.path(), &rows, 2 * 604_800 + 3600);
    let meter = &report["meters"][0];
    assert_eq!(meter["backtest"]["recent"]["windows"], 0);
    assert_eq!(meter["backtest"]["excluded"]["balance_increased"], 1);
    assert_eq!(meter["backtest"]["excluded"]["outcome_unknown"], 1);
    assert_eq!(
        meter["projection"]["same_weekday_utc"]["support_windows"],
        0
    );
}

#[test]
fn exactly_sustainable_consumption_does_not_raise_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    for (initial, above) in [(0.45, false), (0.46, true)] {
        let rows = [
            sample(6400, 17200, initial),
            sample(8200, 17200, 0.38),
            sample(10000, 17200, 0.30),
        ];
        let value = forecast(dir.path(), &rows, 10000);
        let estimate = &value["meters"][0]["projection"];
        assert_eq!(estimate["sustainable_points_per_hour"], 15.0);
        assert_eq!(estimate["points_per_hour"], if above { 16.0 } else { 15.0 });
        assert_eq!(estimate["exhaustion_at"].is_u64(), above);
        assert_eq!(estimate["above_sustainable_rate"], above);
    }
}

fn invalid_profile(settings: &str, expected: &str) {
    use std::{
        io::{BufRead, BufReader},
        process::Stdio,
    };
    for action in ["doctor", "serve"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let config = root.join("profile.toml");
        fs::write(root.join("source"), "").unwrap();
        fs::write(&config, format!("port=0\n{settings}")).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
        let mut process = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(root)
            .args([action, "--config", "profile.toml"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A regression can start a long-lived server. The first stdout line
        // indicates a bind so it can be stopped before asserting failure.
        let mut startup = String::new();
        BufReader::new(process.stdout.take().unwrap())
            .read_line(&mut startup)
            .unwrap();
        if action == "serve" && !startup.is_empty() {
            let _ = process.kill();
        }
        let output = process.wait_with_output().unwrap();
        assert!(
            !output.status.success() && startup.is_empty(),
            "{action} accepted {settings}"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(expected),
            "{action} missed validation"
        );
        assert_eq!(
            fs::read_dir(root).unwrap().count(),
            2,
            "unexpected writer side effect"
        );
    }
}

#[test]
fn forecast_needs_a_quota_feed_before_doctor_or_serve() {
    invalid_profile(
        "forecast_dir='trend'\n[sources]\nclaude=['source']",
        "Select a quota feed",
    );
}

#[test]
fn forecast_rejects_overlapping_helper_directories_before_creation() {
    invalid_profile(
        "forecast_dir='state'\ncodex_quota=true\n[sources]\ncodex='source'",
        "separate forecast",
    );
    for (provider, source) in [
        ("claude", "claude=['source']"),
        ("agy", "agy_headless='source'"),
        ("opencode", ""),
    ] {
        for (trend, feed) in [
            ("trend", "trend"),
            ("./trend", "trend"),
            ("trend", "trend/feed"),
            ("trend/observations", "trend"),
        ] {
            invalid_profile(
                &format!(
                    "forecast_dir='{trend}'\n{provider}_quota_dir='{feed}'\n[sources]\n{source}"
                ),
                "separate forecast",
            );
        }
    }
}

#[test]
fn damaged_meter_identity_never_depends_on_duplicate_field_order() {
    use std::fmt::Write;
    let tmp = tempfile::tempdir().unwrap();
    let mut prefix = String::new();
    let mut suffix = String::new();
    for bucket in ["primary", "secondary"] {
        for at in [1000, 1300, 1600] {
            let mut point = sample(at, 10_000, 0.8);
            point["bucket"] = json!(bucket);
            let target = if at == 1600 { &mut suffix } else { &mut prefix };
            writeln!(target, "{point}").unwrap();
        }
    }
    for (fields, intact) in [
        (
            r#""agent":"codex","bucket":"primary","window":"weekly""#,
            true,
        ),
        (
            r#""agent":"codex","bucket":"primary","bucket":"secondary","window":"weekly""#,
            false,
        ),
        (
            r#""agent":"codex","bucket":"secondary","bucket":"primary","window":"weekly""#,
            false,
        ),
        (
            r#""agent":"claude","agent":"codex","bucket":"primary","window":"weekly""#,
            false,
        ),
        (
            r#""agent":"codex","bucket":"primary","window":"daily","window":"weekly""#,
            false,
        ),
        (r#""agent":"codex","bucket":"","window":"weekly""#, false),
        (
            r#""agent":"codex","bucket":"primary","window":"monthly""#,
            false,
        ),
    ] {
        let damaged = format!(r#"{{{fields},"at":1450,"reset":10000,"remaining":"PRIVATE"}}"#);
        let text = format!("{prefix}{damaged}\n{suffix}");
        let report = forecast_text(tmp.path(), &text, 1600);
        assert_eq!(report["invalid_rows"], 1);
        let meters = report["meters"].as_array().unwrap();
        assert_eq!(meters.len(), 2);
        for meter in meters {
            let eligible = intact && meter["bucket"] == "secondary";
            assert_eq!(meter["projection"].is_object(), eligible, "{fields}");
            if !eligible {
                assert_eq!(meter["withheld"], "sparse");
            }
        }
        assert_eq!(
            forecast_text(tmp.path(), &text, 1300),
            forecast_text(tmp.path(), &prefix, 1300)
        );
    }
}

#[test]
fn positional_arrays_cannot_supply_a_timestamp_meter_or_sample() {
    let dir = tempfile::tempdir().unwrap();
    let observations = |at| {
        ["primary", "secondary"].map(|bucket| {
            let mut point = sample(at, 10_000, 0.8);
            point["bucket"] = json!(bucket);
            point
        })
    };
    for (damage, invalid, eligible) in [
        (json!({"at":1800}), 0, 2),
        (json!([1800]), 1, 0),
        (json!(["codex", "primary", "weekly"]), 1, 0),
        (
            json!(["codex", "primary", "weekly", 1450, 0, 10000, 0.8]),
            1,
            0,
        ),
    ] {
        let rows = [
            observations(1000).as_slice(),
            &observations(1300),
            std::slice::from_ref(&damage),
            &observations(1600),
        ]
        .concat();
        let report = forecast(dir.path(), &rows, 1600);
        assert_eq!(report["invalid_rows"], invalid, "{damage}");
        let meters = report["meters"].as_array().unwrap();
        assert_eq!(meters.len(), 2);
        assert_eq!(
            meters
                .iter()
                .filter(|m| m["projection"].is_object())
                .count(),
            eligible,
            "{damage}"
        );
    }
}

#[test]
fn calibration_scores_before_learning_and_keeps_outcomes_separate() {
    let dir = tempfile::tempdir().unwrap();
    let mut rows = vec![];
    let mut cutoff = 0;
    for (index, (warn, zero)) in [(true, true), (true, false), (false, false), (false, true)]
        .into_iter()
        .enumerate()
    {
        let start = 10000 + u64::try_from(index).unwrap() * 604_800;
        cutoff = start + 10800;
        for (offset, left) in [(0, 0.2), (1800, 0.15), (3600, 0.10)] {
            let row = sample(start + offset, cutoff, if warn { left } else { 0.5 });
            rows.extend([row.clone(), row]);
        }
        rows.push(sample(
            if zero { start + 7300 } else { cutoff - 1 },
            cutoff,
            if zero {
                0.0
            } else if warn {
                0.1
            } else {
                0.5
            },
        ));
    }
    let calibration =
        |at| forecast(dir.path(), &rows, at)["meters"][0]["backtest"]["calibration"].clone();
    let first = calibration(20800);
    assert_eq!(first["recent"]["tested"], 0);
    assert!(first["recent"]["brier"].is_null());
    assert_eq!(first["recent"]["warning"]["next_probability"], 0.666_667);
    assert!(first["recent"]["no_warning"]["next_probability"].is_null());
    assert_eq!(first["same_weekday_utc"]["warning"]["windows"], 0);
    let partial = calibration(cutoff - 1);
    assert_eq!(partial["recent"]["no_warning"]["windows"], 1);
    let all = calibration(cutoff);
    let recent = &all["recent"];
    for class in ["warning", "no_warning"] {
        assert_eq!(recent[class]["windows"], 2);
        assert_eq!(recent[class]["exhausted"], 1);
        assert_eq!(recent[class]["rate"], 0.5);
        assert_eq!(recent[class]["wilson_95"], json!([0.094_531, 0.905_469]));
    }
    // The two eligible predictions use 2/3 before a non-event and 1/3
    // before exhaustion. Neither has seen the second label in its class.
    assert_eq!(recent["tested"], 2);
    assert_eq!(recent["brier"], 0.444_444);
    assert_eq!(recent["binary_brier"], 1.0);
    assert_eq!(all["same_weekday_utc"]["tested"], 1);
}
