use super::*;
use serde_json::{Value, json};
use std::os::unix::fs::{MetadataExt, symlink};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn capture(root: &Path, quota: Value, success: bool) {
    let mut input = json!({"session_id":"PRIVATE","cwd":"PRIVATE","model":{"id":"PRIVATE"},
        "context_window":{"remaining_percentage":88}});
    input["quota"] = quota;
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .args(["agy-quota", "--directory", "limits"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.stdout.is_empty() && !String::from_utf8_lossy(&output.stderr).contains("PRIVATE")
    );
    assert_eq!(output.status.success(), success);
}

fn reset() -> String {
    (OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&Rfc3339)
        .unwrap()
}

#[test]
fn status_line_filters_and_validates_before_replacing_private_state() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join("limits/agy-quota.json");
    capture(root, json!({"PRIVATE":{"remaining_fraction":0.5}}), true);
    assert!(!path.exists());
    let next = reset();
    let mut input = json!({"gemini-weekly":{"remaining_fraction":0.9378,"reset_time":next,"reset_in_seconds":3600,"extra":"PRIVATE"},"PRIVATE":{"disabled":true}});
    capture(root, input.clone(), true);
    let saved = fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("PRIVATE") && !saved.contains("context_window"));
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o600);
    assert_eq!(
        path.parent().unwrap().metadata().unwrap().mode() & 0o777,
        0o700
    );
    input["gemini-weekly"]["reset_in_seconds"] = json!(3599);
    capture(root, input.clone(), true);
    for bad in [
        json!({"remaining_fraction":1.1}),
        json!({"remaining_amount":-1}),
        json!({"remaining_fraction":0.5,"remaining_amount":70}),
        json!({"remaining_fraction":"PRIVATE"}),
        json!({"remaining_fraction":0.5,"reset_time":"PRIVATE"}),
    ] {
        capture(root, json!({"gemini-weekly":bad}), false);
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    fs::rename(&path, root.join("other")).unwrap();
    symlink(root.join("other"), &path).unwrap();
    capture(root, input, false);
    assert!(path.is_symlink());
}

#[tokio::test]
async fn agy_quota_preserves_units_unavailability_and_zero() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("steps"), "").unwrap();
    let args = [
        "--agy",
        "steps",
        "--conversation",
        "PRIVATE",
        "--agy-quota-dir",
        "limits",
    ];
    let server = Server::start(root, &args);
    let up = r#"ai_collector_feature_up{agent="agy",feature="quota"} 1"#;
    let down = r#"ai_collector_feature_up{agent="agy",feature="quota"} 0"#;
    server
        .expect(&[down, r#"ai_collector_up{agent="agy"} 1"#])
        .await;
    let next = reset();
    capture(
        root,
        json!({
            "gemini-5h":{"remaining_fraction":0,"reset_time":next},
            "gemini-weekly":{"remaining_fraction":0.35,"reset_time":next},
            "3p-5h":{"disabled":true,"remaining_fraction":0},
            "3p-weekly":{"remaining_amount":12.5,"reset_time":next}
        }),
        true,
    );
    let ratio = r#"ai_quota_remaining_ratio{agent="agy",bucket="gemini-weekly",scope="local",window="weekly"} 0.35"#;
    let amount = r#"ai_quota_remaining_units{agent="agy",bucket="3p-weekly",scope="local",unit="unspecified",window="weekly"} 12.5"#;
    let body = server.expect(&[
        up,
        ratio,
        amount,
        r#"ai_quota_exhausted{agent="agy",bucket="gemini-5h",scope="local",window="five_hour"} 1"#,
        r#"ai_quota_available{agent="agy",bucket="3p-5h",scope="local",window="five_hour"} 0"#,
        r#"ai_quota_disabled{agent="agy",bucket="3p-5h",scope="local",window="five_hour"} 1"#,
    ]).await;
    assert_eq!(
        body.lines()
            .filter(|l| l.starts_with("ai_quota_remaining_ratio{"))
            .count(),
        2
    );
    assert!(!body.contains(r#"ai_quota_exhausted{agent="agy",bucket="3p-5h""#));
    drop(server);
    let server = Server::start(root, &args);
    server.expect(&[up, ratio, amount]).await;
    capture(
        root,
        json!({"gemini-weekly":{"reset_time":next},"3p-weekly":{"disabled":true}}),
        true,
    );
    let body = server.expect(&[
        up,
        r#"ai_quota_available{agent="agy",bucket="gemini-weekly",scope="local",window="weekly"} 0"#,
        r#"ai_quota_disabled{agent="agy",bucket="3p-weekly",scope="local",window="weekly"} 1"#,
    ]).await;
    assert!(!body.contains(r#"ai_quota_remaining_ratio{agent="agy",bucket="gemini-weekly""#));
    assert!(!body.contains("ai_quota_remaining_units{"));
    replace_quota_snapshot(&root.join("limits/agy-quota.json"), b"PRIVATE");
    append(
        &root.join("steps"),
        r#"{"type":"PLANNER_RESPONSE","source":"MODEL","status":"DONE","step_index":1,"output_tokens":9}
"#,
    );
    server
        .expect(&[
            down,
            r#"ai_collector_quota_rejections_total{agent="agy",reason="schema"} 1"#,
            r#"ai_tokens_total{agent="agy",model="unknown",type="output_inclusive"} 9"#,
        ])
        .await;
}

#[tokio::test]
async fn countdown_repaints_do_not_renew_or_expire_other_buckets() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("steps"), "").unwrap();
    let path = root.join("limits/agy-quota.json");
    capture(
        root,
        json!({
            "gemini-5h":{"remaining_fraction":0.2,"reset_in_seconds":3},
            "3p-weekly":{"remaining_amount":0}
        }),
        true,
    );
    let before = fs::read(&path).unwrap();
    capture(
        root,
        json!({"gemini-5h":{"remaining_fraction":0.2,"reset_in_seconds":2}}),
        true,
    );
    assert_eq!(fs::read(&path).unwrap(), before);
    let server = Server::start(
        root,
        &["--agy-headless", "steps", "--agy-quota-dir", "limits"],
    );
    let units = r#"ai_quota_remaining_units{agent="agy",bucket="3p-weekly",scope="local",unit="unspecified",window="weekly"} 0"#;
    let expired =
        r#"ai_quota_available{agent="agy",bucket="gemini-5h",scope="local",window="five_hour"} 0"#;
    let body=server.expect(&[units,
        r#"ai_quota_remaining_ratio{agent="agy",bucket="gemini-5h",scope="local",window="five_hour"} 0.2"#,
        r#"ai_quota_exhausted{agent="agy",bucket="3p-weekly",scope="local",window="weekly"} 1"#,
    ]).await;
    assert!(!body.contains(r#"ai_quota_reset_timestamp_seconds{agent="agy",bucket="3p-weekly""#));
    let body = server.expect(&[units, expired]).await;
    assert!(!body.contains("ai_quota_remaining_ratio{"));
    assert!(!body.contains("ai_quota_reset_timestamp_seconds{"));
    capture(
        root,
        json!({"gemini-5h":{"remaining_fraction":0.2,"reset_time":reset()}}),
        true,
    );
    server.expect(&[units,r#"ai_quota_available{agent="agy",bucket="gemini-5h",scope="local",window="five_hour"} 1"#,
    ]).await;
}

#[tokio::test]
async fn elapsed_resets_withdraw_only_the_affected_balances() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("steps"), "").unwrap();
    capture(
        root,
        json!({
            "gemini-5h":{"remaining_fraction":0.7,"reset_in_seconds":3600},
            "3p-5h":{"remaining_amount":9,"reset_time":reset()}
        }),
        true,
    );
    let args = ["--agy-headless", "steps", "--agy-quota-dir", "limits"];
    let server = Server::start(root, &args);
    server.expect(&[
        r#"ai_quota_remaining_ratio{agent="agy",bucket="gemini-5h",scope="local",window="five_hour"} 0.7"#,
        r#"ai_quota_remaining_units{agent="agy",bucket="3p-5h",scope="local",unit="unspecified",window="five_hour"} 9"#,
    ]).await;
    let elapsed = (OffsetDateTime::now_utc() - time::Duration::seconds(5))
        .format(&Rfc3339)
        .unwrap();
    capture(
        root,
        json!({
            "gemini-5h":{"remaining_fraction":0.7,"reset_in_seconds":0},
            "3p-5h":{"remaining_amount":9,"reset_time":elapsed},
            "gemini-weekly":{"remaining_fraction":0.6,"reset_time":reset(),"reset_in_seconds":0}
        }),
        true,
    );
    let expected = [
        r#"ai_quota_available{agent="agy",bucket="gemini-5h",scope="local",window="five_hour"} 0"#,
        r#"ai_quota_available{agent="agy",bucket="3p-5h",scope="local",window="five_hour"} 0"#,
        r#"ai_quota_remaining_ratio{agent="agy",bucket="gemini-weekly",scope="local",window="weekly"} 0.6"#,
    ];
    let body = server.expect(&expected).await;
    assert!(!body.contains("ai_quota_remaining_units{"));
    assert!(!body.contains(r#"ai_quota_remaining_ratio{agent="agy",bucket="gemini-5h""#));
    drop(server);
    capture(
        root,
        json!({"gemini-5h":{"remaining_fraction":0.7,"reset_in_seconds":3600}}),
        true,
    );
    Server::start(root, &args).expect(&expected).await;
}

#[tokio::test]
async fn missing_reset_replaces_known_deadline_once_at_unchanged_balance() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("steps"), "").unwrap();
    let path = root.join("limits/agy-quota.json");
    let no_reset = json!({"3p-5h":{"remaining_fraction":1.0}});
    for countdown in [120, 0] {
        capture(
            root,
            json!({"3p-5h":{"remaining_fraction":1.0,"reset_in_seconds":countdown}}),
            true,
        );
        capture(root, no_reset.clone(), true);
        let saved = fs::read(&path).unwrap();
        capture(root, no_reset.clone(), true);
        assert_eq!(fs::read(&path).unwrap(), saved);
        let server = Server::start(
            root,
            &["--agy-headless", "steps", "--agy-quota-dir", "limits"],
        );
        let body = server.expect(&[r#"ai_quota_remaining_ratio{agent="agy",bucket="3p-5h",scope="local",window="five_hour"} 1"#]).await;
        assert!(!body.contains("ai_quota_reset_timestamp_seconds{"));
    }
}
