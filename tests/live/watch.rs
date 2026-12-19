use super::{EIGHTY, Server, UP, append, fs, limits, row, tempdir};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

#[tokio::test]
async fn initially_absent_root_credits_new_session_and_keeps_last_discovery_during_outage() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("logs");
    let server = Server::start(dir.path(), &["--claude-root", "logs"]);
    let down = r#"ai_collector_up{agent="claude"} 0"#;
    server.expect(&[down]).await;
    let stamp = (OffsetDateTime::now_utc() + time::Duration::seconds(2))
        .format(&Rfc3339)
        .unwrap();
    let dated = |name, n, t| row(name, n).replacen('{', &format!(r#"{{"timestamp":"{t}","#), 1);
    let staged = dir.path().join("staged");
    fs::create_dir(&staged).unwrap();
    fs::write(
        staged.join("session.jsonl"),
        format!(
            "{}{}{}",
            dated("old", 500, "2020-01-01T00:00:00Z"),
            row("undated", 300),
            dated("fresh", 80, &stamp),
        ),
    )
    .unwrap();
    fs::rename(&staged, &root).unwrap();
    server.expect(&[UP, EIGHTY]).await;
    fs::rename(&root, &staged).unwrap();
    server
        .expect(&[
            down,
            EIGHTY,
            r#"ai_collector_files_discovered{agent="claude"} 1"#,
            r#"ai_collector_files_tracked{agent="claude"} 1"#,
        ])
        .await;
}

#[tokio::test]
async fn copied_quota_prefix_neither_breaks_nor_repairs_live_health() {
    let dir = tempdir().unwrap();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let parent = dir.path().join("a.jsonl");
    let old = limits(now - 80, "codex", 5, 6, now + 900);
    fs::write(&parent, limits(now - 5, "codex", 20, 30, now + 900)).unwrap();
    let server = Server::start(dir.path(), &["--codex-root", ".", "--codex-quota"]);
    let good = r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#;
    let bad = r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#;
    let current = r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.8"#;
    server.expect(&[good, current]).await;
    fs::write(dir.path().join("b.jsonl"), &old).unwrap();
    let body = server
        .expect(&[
            good,
            current,
            r#"ai_collector_records_processed_total{agent="codex"} 2"#,
        ])
        .await;
    assert!(!body.contains(r#"reason="out_of_order""#));

    // A genuinely out-of-order append still fails validation for both slots.
    append(&parent, &old);
    let failed = r#"ai_collector_quota_rejections_total{agent="codex",reason="out_of_order"} 2"#;
    server.expect(&[bad, current, failed]).await;
    fs::write(dir.path().join("c.jsonl"), &old).unwrap();
    server
        .expect(&[
            bad,
            current,
            failed,
            r#"ai_collector_records_processed_total{agent="codex"} 4"#,
        ])
        .await;
    append(&parent, &limits(now, "codex", 12, 22, now + 900));
    server.expect(&[good, r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.88"#]).await;
}

#[tokio::test]
async fn quota_respects_codex_fork_and_subagent_boundaries() {
    let dir = tempdir().unwrap();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let unknown = r#"{"type":"session_meta","payload":{"id":"child","forked_from_id":"parent"}}"#;
    let paginated = r#"{"type":"session_meta","ordinal":41,"payload":{"id":"other","history_mode":"paginated","forked_from_id":"parent","forked_from_ordinal_exclusive":41,"history_base":{"thread_id":"parent","end_ordinal_exclusive":41}}}"#;
    let inherited = limits(now, "codex", 80, 90, now + 900);
    let point = |ordinal, used| {
        limits(now - 1, "codex", used, 40, now + 900).replacen(
            '{',
            &format!(r#"{{"ordinal":{ordinal},"#),
            1,
        )
    };
    fs::write(
        dir.path().join("first.jsonl"),
        format!("{unknown}\n{inherited}"),
    )
    .unwrap();
    let path = dir.path().join("qualified.jsonl");
    fs::write(&path, format!("{paginated}\n{}", point(40, 60))).unwrap();
    let mut child: serde_json::Value = serde_json::from_str(paginated).unwrap();
    child["payload"]["id"] = serde_json::json!("subagent");
    child["payload"]["subagent_history_start_ordinal"] = serde_json::json!(44);
    let subagent = dir.path().join("subagent.jsonl");
    fs::write(&subagent, format!("{child}\n{}", point(43, 50))).unwrap();
    let server = Server::start(dir.path(), &["--codex-root", ".", "--codex-quota"]);
    let body = server
        .expect(&[
            r#"ai_collector_records_processed_total{agent="codex"} 6"#,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 0"#,
        ])
        .await;
    assert!(!body.contains("ai_quota_remaining_ratio{"));
    append(&path, &point(42, 25));
    server.expect(&[
        r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#,
        r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.75"#,
    ]).await;
}

#[tokio::test]
async fn failed_initial_walk_still_baselines_existing_files() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("logs");
    // One branch exceeds the walk limit. The incomplete result cannot
    // establish that unseen files are new.
    let deep = root.join("d/".repeat(25));
    fs::create_dir_all(&deep).unwrap();
    let server = Server::start(dir.path(), &["--claude-root", "logs"]);
    server
        .expect(&[r#"ai_collector_up{agent="claude"} 0"#])
        .await;
    let stamp = (OffsetDateTime::now_utc() + time::Duration::seconds(2))
        .format(&Rfc3339)
        .unwrap();
    let log = row("baseline", 500).replacen('{', &format!(r#"{{"timestamp":"{stamp}","#), 1);
    fs::write(root.join("session.jsonl"), log).unwrap();
    fs::remove_dir(&deep).unwrap();
    server
        .expect(&[
            UP,
            r#"ai_tokens_total{agent="claude",model="demo",type="output"} 0"#,
        ])
        .await;
}

#[tokio::test]
async fn recovering_future_stream_uses_current_turn_model_before_rebaselining() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let args = ["--codex", "session"];
    let header = r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
{"type":"turn_context","payload":{"model":"gpt-5"}}
"#;
    fs::write(&path, format!("{header}{}", super::codex(100, 0))).unwrap();
    let server = Server::start(dir.path(), &args);
    server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 3"#])
        .await;
    drop(server);

    // Older exporters could persist a token timestamp in the distant future.
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(dir.path().join("state/live.sqlite")),
    )
    .await
    .unwrap();
    let saved: String = sqlx::query_scalar("SELECT totals FROM streams")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let mut data: serde_json::Value = serde_json::from_str(&saved).unwrap();
    data["observed"] = serde_json::json!(4_070_908_800_i64);
    sqlx::query("UPDATE streams SET totals=?")
        .bind(data.to_string())
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();

    let server = Server::start(dir.path(), &args);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    let stamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let model =
        serde_json::json!({"type":"turn_context","timestamp":stamp,"payload":{"model":"gpt-5.4"}});
    let timed = |n| super::codex(n, 0).replacen('{', &format!(r#"{{"timestamp":"{stamp}","#), 1);
    append(&path, &format!("{model}\n{}{}", timed(150), timed(230)));
    server
        .expect(&[
            r#"ai_tokens_total{agent="codex",model="gpt-5.4",type="output"} 80"#,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 0"#,
        ])
        .await;
}

#[tokio::test]
async fn watched_quota_prefix_can_refresh_values_without_overwriting_live_health() {
    let dir = tempdir().unwrap();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let live = dir.path().join("a.jsonl");
    let reading = |age, used| limits(now - age, "codex", used, 30, now + 900);
    fs::write(&live, reading(15_i64, 20)).unwrap();
    let server = Server::start(dir.path(), &["--codex-root", ".", "--codex-quota"]);
    let good = r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#;
    let bad = r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#;
    let ratio = |value| {
        format!(
            r#"ai_quota_remaining_ratio{{agent="codex",bucket="primary",scope="local",window="weekly"}} {value}"#
        )
    };
    server.expect(&[good, &ratio(0.8)]).await;

    let malformed = limits(now - 10, "PRIVATE", 10, 30, now + 900);
    fs::write(
        dir.path().join("b.jsonl"),
        format!("{}{malformed}", reading(15, 50)),
    )
    .unwrap();
    server
        .expect(&[
            good,
            &ratio(0.8),
            r#"ai_collector_records_processed_total{agent="codex"} 3"#,
        ])
        .await;

    append(&live, &malformed);
    server.expect(&[bad, &ratio(0.8)]).await;
    fs::write(dir.path().join("c.jsonl"), reading(5, 25)).unwrap();
    server.expect(&[bad, &ratio(0.75)]).await;
    append(&live, &reading(0, 35));
    server.expect(&[good, &ratio(0.65)]).await;
}

#[path = "../common/codex.rs"]
mod codex;

#[tokio::test]
async fn fresh_codex_root_credits_the_first_response_once() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("sessions");
    fs::create_dir(&root).unwrap();
    let args = ["--codex-root", "sessions"];
    let server = Server::start(dir.path(), &args);
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    server.expect(&[up]).await;
    let stamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    let [header, first] = codex::first_turn("PRIVATE-root", &stamp);
    let file = root.join("a.jsonl");
    fs::write(&file, format!("{header}\n{first}\n")).unwrap();
    let total = r#"ai_reported_tokens_total{agent="codex",model="unknown"} 80"#;
    server
        .expect(&[
            total,
            r#"ai_tokens_total{agent="codex",model="unknown",type="input"} 50"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="cache_read"} 20"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 7"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="reasoning"} 3"#,
        ])
        .await;
    fs::copy(&file, root.join("copy.jsonl")).unwrap();
    server
        .expect(&[
            total,
            r#"ai_collector_records_processed_total{agent="codex"} 4"#,
        ])
        .await;
    drop(server);
    let restarted = Server::start(dir.path(), &args);
    let body = restarted
        .expect(&[up, r#"ai_recovered_tokens_total{agent="codex"} 0"#])
        .await;
    assert!(!body.contains(total));
    let mut next = first;
    next["timestamp"] = serde_json::json!(OffsetDateTime::now_utc().format(&Rfc3339).unwrap());
    next["ordinal"] = serde_json::json!(22);
    let counts = &mut next["payload"]["info"]["total_token_usage"];
    counts["output_tokens"] = serde_json::json!(23);
    counts["total_tokens"] = serde_json::json!(93);
    append(&file, &format!("{next}\n"));
    restarted
        .expect(&[
            r#"ai_reported_tokens_total{agent="codex",model="unknown"} 13"#,
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 13"#,
        ])
        .await;
}

#[tokio::test]
async fn concurrent_quota_appends_follow_each_file_and_publish_the_newest_slot() {
    let dir = tempdir().unwrap();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let first = dir.path().join("a.jsonl");
    let other = dir.path().join("b.jsonl");
    let reading = |age: i64, used| limits(now - age, "codex", used, 20, now + 900);
    fs::write(&first, reading(30, 10)).unwrap();
    fs::write(&other, reading(25, 15)).unwrap();
    let server = Server::start(dir.path(), &["--codex-root", ".", "--codex-quota"]);
    let good = r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#;
    let bad = r#"ai_collector_feature_up{agent="codex",feature="quota"} 0"#;
    let current = r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.64"#;
    server
        .expect(&[good, r#"ai_collector_files_tracked{agent="codex"} 2"#])
        .await;
    append(&first, &reading(5, 36));
    server.expect(&[good, current]).await;

    // B advances by 15 seconds, but A already supplied a newer observation.
    append(&other, &reading(10, 35));
    let body = server
        .expect(&[
            current,
            r#"ai_collector_records_processed_total{agent="codex"} 4"#,
        ])
        .await;
    assert!(body.contains(good));
    assert!(!body.contains("ai_collector_quota_rejections_total{"));

    // Even a superseded observation must establish B's own ordering boundary.
    append(&other, &reading(11, 34));
    let rejected = r#"ai_collector_quota_rejections_total{agent="codex",reason="out_of_order"} 2"#;
    server.expect(&[bad, current, rejected]).await;
    append(&other, &reading(8, 35));
    server
        .expect(&[
            bad,
            current,
            rejected,
            r#"ai_collector_records_processed_total{agent="codex"} 6"#,
        ])
        .await;
    append(&other, &reading(2, 37));
    let latest = r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.63"#;
    server.expect(&[good, rejected, latest]).await;
    // An equal timestamp with different primary usage still conflicts.
    append(&first, &reading(2, 38));
    server
        .expect(&[
            bad,
            latest,
            r#"ai_collector_quota_rejections_total{agent="codex",reason="out_of_order"} 3"#,
        ])
        .await;
}

#[tokio::test]
async fn quota_order_resets_on_replacement_without_rewinding_the_account() {
    let dir = tempdir().unwrap();
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let file = dir.path().join("session.jsonl");
    let read = |age: i64, used| limits(now - age, "codex", used, 10, now + 900);
    fs::write(&file, read(5, 25)).unwrap();
    let server = Server::start(dir.path(), &["--codex-root", ".", "--codex-quota"]);
    let current = r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.75"#;
    server.expect(&[current]).await;
    let replacement = dir.path().join("replacement");
    fs::write(&replacement, read(20, 5)).unwrap();
    fs::rename(replacement, &file).unwrap();
    server
        .expect(&[
            current,
            r#"ai_collector_records_processed_total{agent="codex"} 2"#,
        ])
        .await;
    append(&file, &read(10, 15));
    // A different pool in the same file also has independent observation times.
    append(&file, &limits(now - 30, "codex_spark", 40, 10, now + 900));
    let spark = r#"ai_quota_remaining_ratio{agent="codex",bucket="spark_primary",scope="local",window="weekly"} 0.6"#;
    let body = server
        .expect(&[
            current,
            spark,
            r#"ai_collector_records_processed_total{agent="codex"} 4"#,
        ])
        .await;
    assert!(!body.contains("ai_collector_quota_rejections_total{"));
    assert!(body.contains(r#"ai_collector_feature_up{agent="codex",feature="quota"} 1"#));
}

#[tokio::test]
async fn incomplete_fork_blocks_usage_activity_and_quota_across_restart() {
    use serde_json::json;
    let dir = tempdir().unwrap();
    let file = dir.path().join("child");
    fs::write(&file, "").unwrap();
    let args = ["--codex", "child", "--codex-quota"];
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    let header = json!({"type":"session_meta","ordinal":30,"payload":{"id":"child",
        "history_mode":"paginated","forked_from_ordinal_exclusive":30,
        "history_base":{"thread_id":"parent","end_ordinal_exclusive":30}}});
    let point = |ordinal, total| {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let mut p: serde_json::Value =
            serde_json::from_str(&limits(now, "codex", 75, 50, now + 600)).unwrap();
        p["ordinal"] = json!(ordinal);
        p["timestamp"] = json!(OffsetDateTime::now_utc().format(&Rfc3339).unwrap());
        p["payload"]["info"] = json!({"total_token_usage":{"total_tokens":total}});
        p
    };
    let turn = json!({"type":"event_msg","ordinal":19,"payload":{"type":"turn_complete","turn_id":"PRIVATE"}});
    append(
        &file,
        &format!("{header}\n{}\n{}\n{turn}\n", point(16, 80), point(17, 100)),
    );
    let check = |body: String| {
        for name in [
            "ai_reported_tokens_total{",
            "ai_quota_remaining_ratio{",
            r#"ai_sessions_started_total{agent="codex"} 1"#,
            r#"ai_turns_total{agent="codex"} 1"#,
        ] {
            assert!(!body.contains(name), "inherited {name}");
        }
    };
    check(
        server
            .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 4"#])
            .await,
    );
    drop(server);
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    append(&file, &format!("{}\n", point(20, 115)));
    check(
        server
            .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 1"#])
            .await,
    );
}

#[tokio::test]
async fn truncated_codex_header_withdraws_ownership_before_next_quota_and_restart() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("session");
    let args = ["--codex", "session", "--codex-quota"];
    fs::write(
        &file,
        format!(
            "{}\n{}",
            r#"{"type":"session_meta","payload":{"id":"parent"}}"#,
            super::codex(80, 0)
        ),
    )
    .unwrap();
    let server = Server::start(dir.path(), &args);
    server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 2"#])
        .await;
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let truncated = r#"{"type":"session_meta","payload":{"id":"child","forked_from_id":"parent","#;
    append(
        &file,
        &format!(
            "{truncated}\n{}{}",
            super::codex(100, 0),
            limits(now, "codex", 25, 50, now + 300)
        ),
    );
    let check = |body: String| {
        assert!(!body.contains("ai_quota_remaining_ratio{"));
        assert!(!body.contains("ai_tokens_total{"));
    };
    check(
        server
            .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 5"#])
            .await,
    );
    drop(server);
    let server = Server::start(dir.path(), &args);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    append(
        &file,
        &format!(
            "{}{}",
            super::codex(115, 0),
            limits(now, "codex", 25, 50, now + 300)
        ),
    );
    check(
        server
            .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 2"#])
            .await,
    );
}

#[tokio::test]
async fn materialized_subagent_ignores_parent_quota_and_counts_the_child_once() {
    let dir = tempdir().unwrap();
    let file = dir.path().join("child");
    let args = ["--codex", "child", "--codex-quota"];
    let stamp = OffsetDateTime::now_utc();
    let mut rows = codex::spawn(&stamp.format(&Rfc3339).unwrap());
    let parent: serde_json::Value = serde_json::from_str(&limits(
        stamp.unix_timestamp(),
        "codex",
        80,
        90,
        stamp.unix_timestamp() + 900,
    ))
    .unwrap();
    rows[3]["payload"]["rate_limits"] = parent["payload"]["rate_limits"].clone();
    fs::write(&file, format!("{}\n{}\n", rows[0], rows[1])).unwrap();
    let server = Server::start(dir.path(), &args);
    server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 2"#])
        .await;
    drop(server);
    let server = Server::start(dir.path(), &args);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    let fresh = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    for row in &mut rows[5..] {
        row["timestamp"] = serde_json::json!(fresh);
    }
    for row in &rows[2..] {
        append(&file, &format!("{row}\n"));
    }
    let total = r#"ai_reported_tokens_total{agent="codex",model="unknown"} 93"#;
    let body = server
        .expect(&[
            total,
            r#"ai_collector_accounting_discrepancies_total{agent="codex"} 0"#,
        ])
        .await;
    assert!(!body.contains("ai_quota_remaining_ratio{"));
    assert!(!body.contains("openrouter"));
    let own = limits(
        stamp.unix_timestamp(),
        "codex",
        25,
        40,
        stamp.unix_timestamp() + 900,
    )
    .replacen('{', r#"{"ordinal":7,"#, 1);
    append(&file, &own);
    server.expect(&[total,r#"ai_quota_remaining_ratio{agent="codex",bucket="primary",scope="local",window="weekly"} 0.75"#]).await;
}

#[path = "../common/sparse.rs"]
mod sparse;

#[tokio::test]
async fn sparse_counter_rejection_preserves_the_live_baseline_after_restart() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    let rows = sparse::session();
    fs::write(&path, rows[..3].concat()).unwrap();
    let args = ["--codex", "session"];
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    drop(server);
    let server = Server::start(dir.path(), &args);
    server.expect(&[up]).await;
    append(&path, &rows[3..].concat());
    let scrape = server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 3"#])
        .await;
    for sample in [
        r#"ai_collector_accounting_exclusions_total{agent="codex",reason="invalid_total"} 1"#,
        r#"ai_unclassified_tokens_total{agent="codex",model="unknown"} 30"#,
        r#"ai_reported_tokens_total{agent="codex",model="unknown"} 110"#,
        r#"ai_tokens_total{agent="codex",model="unknown",type="output_inclusive"} 80"#,
    ] {
        assert!(
            scrape.lines().any(|line| line == sample),
            "missing {sample}"
        );
    }
}

#[tokio::test]
async fn interrupted_input_cannot_displace_the_live_baseline() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("source");
    let rows = sparse::interrupted();
    fs::write(&path, rows[..2].concat()).unwrap();
    let server = Server::start(tmp.path(), &["--codex", "source"]);
    server
        .expect(&[r#"ai_collector_up{agent="codex"} 1"#])
        .await;
    append(&path, &rows[2..].concat());
    let scrape = server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 9"#])
        .await;
    for line in [
        r#"ai_collector_accounting_exclusions_total{agent="codex",reason="invalid_total"} 1"#,
        r#"ai_tokens_total{agent="codex",model="unknown",type="input_inclusive"} 20"#,
        r#"ai_tokens_total{agent="codex",model="unknown",type="output_inclusive"} 40"#,
    ] {
        assert!(
            scrape.lines().any(|actual| actual == line),
            "missing {line}"
        );
    }
    assert!(!scrape.contains(r#"reason="counter_regression""#));
}

#[tokio::test]
async fn separate_component_bounds_survive_a_live_restart() {
    let tmp = tempdir().unwrap();
    let path = tmp.path().join("source");
    let rows = sparse::separate_components();
    fs::write(&path, rows[..4].concat()).unwrap();
    let args = ["--codex", "source"];
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let first = Server::start(tmp.path(), &args);
    first.expect(&[up]).await;
    drop(first);
    let server = Server::start(tmp.path(), &args);
    server.expect(&[up]).await;
    append(&path, &rows[4..].concat());
    let scrape = server
        .expect(&[r#"ai_collector_records_processed_total{agent="codex"} 3"#])
        .await;
    for sample in [
        r#"ai_collector_accounting_exclusions_total{agent="codex",reason="invalid_total"} 1"#,
        r#"ai_tokens_total{agent="codex",model="unknown",type="output_inclusive"} 30"#,
        r#"ai_reported_tokens_total{agent="codex",model="unknown"} 10"#,
    ] {
        assert!(
            scrape.lines().any(|line| line == sample),
            "missing {sample}"
        );
    }
    assert!(!scrape.contains(r#"reason="counter_regression""#));
}
