use super::{Server, append, codex, fs, limits, tempdir};
use std::fmt::Write as _;

#[tokio::test]
async fn stale_quota_slots_do_not_count_as_accounting_discrepancies() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    fs::write(&path, limits(now - 2, "codex", 25, 30, now + 900)).unwrap();
    let server = Server::start(dir.path(), &["--codex", "session", "--codex-quota"]);
    server
        .expect(&[r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#])
        .await;
    append(&path, &limits(now - 4, "codex", 10, 20, now + 900));
    let body = server
        .expect(&[
            r#"ai_collector_quota_rejections_total{agent="codex",reason="out_of_order"} 2"#,
            r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#,
        ])
        .await;
    assert!(body.contains(r#"ai_collector_accounting_discrepancies_total{agent="codex"} 0"#));
    assert!(!body.contains("ai_collector_accounting_exclusions_total{"));
}

#[tokio::test]
async fn exclusions_partition_accounting_failures_after_commit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let args = ["--codex", "session", "--codex-quota"];
    fs::write(&path, "").unwrap();
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    let stamped = |ts, n| codex(n, 0).replacen('{', &format!(r#"{{"timestamp":"{ts}","#), 1);
    let header = r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}"#;
    let mut rows = codex(10, 0); // No session yet.
    writeln!(rows, "{header}").unwrap();
    rows.push_str(&stamped("2026-01-01T00:00:02Z", 100));
    rows.push_str(&stamped("2026-01-01T00:00:01Z", 110));
    rows.push_str(&codex(90, 0));
    rows.push_str(&codex(110, 120));
    rows.push_str(&stamped("2099-01-01T00:00:00Z", 120));
    rows.push_str(&codex(100, 0));
    rows.push_str(&codex(180, 0));
    append(&path, &rows);
    let body = server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 80"#,
            r#"ai_collector_duplicates_suppressed_total{agent="codex"} 1"#,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 5"#,
        ])
        .await;
    for reason in [
        "missing_identity",
        "out_of_order",
        "counter_regression",
        "invalid_total",
        "future_timestamp",
    ] {
        assert!(
            body.contains(&format!(
                r#"ai_collector_accounting_exclusions_total{{agent="codex",reason="{reason}"}} 1"#
            )),
            "{reason}"
        );
    }
    drop(server);
    let restarted = Server::start(dir.path(), &args);
    let replay = restarted
        .expect(&[
            up,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 0"#,
        ])
        .await;
    assert!(!replay.contains("ai_collector_accounting_exclusions_total{"));
}

#[tokio::test]
async fn headless_status_never_becomes_a_metric_label() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("headless");
    fs::write(&path, "").unwrap();
    let server = Server::start(dir.path(), &["--agy-headless", "headless"]);
    server.expect(&[r#"ai_collector_up{agent="agy"} 1"#]).await;
    let row = r#"{"conversation_id":"PRIVATE","status":"PRIVATE","usage":{"input_tokens":1,"output_tokens":2,"total_tokens":3}}
"#;
    append(&path, row);
    let body=server.expect(&[
        r#"ai_collector_accounting_exclusions_total{agent="agy",reason="unsuccessful_result"} 1"#,
        r#"ai_collector_accounting_discrepancies_total{agent="agy"} 1"#,
    ]).await;
    assert!(!body.contains("ai_tokens_total{"));
}
