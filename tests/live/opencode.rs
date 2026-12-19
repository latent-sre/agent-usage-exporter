use super::*;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
#[path = "../common/opencode.rs"]
mod fixture;
use fixture::{database, row_in};

const UP_OC: &str = r#"ai_collector_up{agent="opencode"} 1"#;
const SOURCE: &str = "PRIVATE.db";
fn millis() -> i64 {
    i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap()
}

fn sample(provider: &str, kind: &str, value: u64) -> String {
    format!(
        r#"ai_provider_tokens_total{{agent="opencode",model="gpt-5",provider="{provider}",type="{kind}"}} {value}"#
    )
}

#[tokio::test]
async fn live_wal_same_timestamp_completion_forks_and_restart() {
    let dir = tempdir().unwrap();
    let mut db = database(&dir.path().join(SOURCE)).await;
    row_in(&mut db, "PRIVATE-base", "other", 2000, "openai", Some(2100)).await;
    row_in(
        &mut db,
        "PRIVATE-pending",
        "PRIVATE-child",
        2100,
        "openai",
        None,
    )
    .await;
    let args = ["--opencode-db", SOURCE];
    let server = Server::start(dir.path(), &args);
    server
        .expect(&[UP_OC, &sample("openai", "output", 0)])
        .await;
    let stamp = millis();
    row_in(
        &mut db,
        "copied",
        "PRIVATE-child",
        1999,
        "openai",
        Some(1999),
    )
    .await;
    row_in(&mut db, "routed", "other", 2200, "openrouter", Some(stamp)).await;
    server
        .expect(&[
            &sample("openrouter", "input", 400),
            &sample("openai", "output", 0),
        ])
        .await;
    // A settled envelope can be written in place without advancing time_updated.
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.time.completed',?) WHERE id='PRIVATE-pending'")
        .bind(stamp).execute(&mut db).await.unwrap();
    let body = server
        .expect(&[
            &sample("openai", "input", 400),
            &sample("openai", "cache_read", 600),
            &sample("openai", "output", 50),
            &sample("openai", "cache_write", 0),
            &sample("openai", "reasoning", 30),
            &sample("openrouter", "reasoning", 30),
        ])
        .await;
    let total: u64 = body
        .lines()
        .filter(|l| l.starts_with("ai_tokens_total{"))
        .map(|l| l.split_whitespace().last().unwrap().parse::<u64>().unwrap())
        .sum();
    assert_eq!(total, 2160);
    assert!(body.contains(r#"ai_tokens_total{agent="opencode",model="gpt-5",type="input"} 800"#));
    // Separate primary keys are independent even with the same route, completion,
    // model, creation time and token counts, and no message ID inside the JSON.
    let mut tx = db.begin().await.unwrap();
    for id in ["parallel-1", "parallel-2"] {
        row_in(&mut tx, id, "other", 2200, "openrouter", Some(stamp)).await;
    }
    tx.commit().await.unwrap();
    server
        .expect(&[
            &sample("openrouter", "input", 1200),
            r#"ai_tokens_total{agent="opencode",model="gpt-5",type="input"} 1600"#,
        ])
        .await;
    drop(server);
    check_wal_restarts(dir.path(), &args, &mut db).await;
}

async fn check_wal_restarts(root: &Path, args: &[&str], db: &mut SqliteConnection) {
    tokio::time::sleep(Duration::from_millis(20)).await;
    row_in(db, "during-outage", "other", 2300, "openai", Some(millis())).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    let server = Server::start(root, args);
    server
        .expect(&[
            UP_OC,
            r#"ai_recovered_tokens_total{agent="opencode"} 1080"#,
            &sample("openai", "input", 0),
        ])
        .await;
    row_in(
        db,
        "PRIVATE-other",
        "other",
        2500,
        "PRIVATE-other",
        Some(millis()),
    )
    .await;
    server
        .expect(&[
            &sample("unknown", "input", 400),
            &sample("openai", "input", 0),
        ])
        .await;
    drop(server);
    let server = Server::start(root, args);
    server
        .expect(&[
            UP_OC,
            r#"ai_recovered_tokens_total{agent="opencode"} 0"#,
            &sample("unknown", "input", 0),
        ])
        .await;
    drop(server);
    assert!(
        !fs::read(root.join("state/live.sqlite"))
            .unwrap()
            .windows(7)
            .any(|s| s == b"PRIVATE")
    );
}

#[tokio::test]
async fn explicit_unknown_and_absent_services_have_separate_coverage() {
    let dir = tempdir().unwrap();
    let mut db = database(&dir.path().join(SOURCE)).await;
    let server = Server::start(dir.path(), &["--opencode-db", SOURCE]);
    server.expect(&[UP_OC]).await;
    let mut tx = db.begin().await.unwrap();
    for id in ["none", "custom"] {
        row_in(&mut tx, id, "other", 2000, "PRIVATE", Some(millis())).await;
    }
    sqlx::query(
        "UPDATE session_message SET data=json_remove(data,'$.model.providerID') WHERE id='none'",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let body = server
        .expect(&[r#"ai_tokens_total{agent="opencode",model="gpt-5",type="output"} 100"#])
        .await;
    assert!(body.contains(&sample("unknown", "output", 50)));
}

#[tokio::test]
async fn unsupported_and_replaced_source_do_not_block_claude() {
    let dir = tempdir().unwrap();
    let file = dir.path().join(SOURCE);
    let mut old = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&file)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::query("CREATE TABLE other(id TEXT)")
        .execute(&mut old)
        .await
        .unwrap();
    old.close().await.unwrap();
    fs::write(dir.path().join("claude"), "").unwrap();
    let server = Server::start(dir.path(), &["--opencode-db", SOURCE, "--claude", "claude"]);
    server
        .expect(&[
            UP,
            r#"ai_collector_up{agent="opencode"} 0"#,
            r#"ai_collector_feature_up{agent="opencode",feature="schema"} 0"#,
        ])
        .await;
    fs::remove_file(&file).unwrap();
    let mut db = database(&file).await;
    row_in(
        &mut db,
        "historical",
        "other",
        2200,
        "openai",
        Some(millis()),
    )
    .await;
    server
        .expect(&[
            UP_OC,
            r#"ai_collector_feature_up{agent="opencode",feature="schema"} 1"#,
            &sample("openai", "input", 0),
        ])
        .await;
    row_in(&mut db, "fresh", "other", 2200, "openai", Some(millis())).await;
    server.expect(&[&sample("openai", "input", 400)]).await;
}

#[tokio::test]
async fn closed_snapshot_and_overlapping_wal_writes_are_credited_once() {
    let dir = tempdir().unwrap();
    let file = dir.path().join(SOURCE);
    let writer = database(&file).await;
    writer.close().await.unwrap();
    let check = || {
        for suffix in ["-wal", "-shm"] {
            assert!(!dir.path().join(format!("{SOURCE}{suffix}")).exists());
        }
    };
    check();
    let server = Server::start(dir.path(), &["--opencode-db", SOURCE]);
    server.expect(&[UP_OC]).await;
    check();
    // The closed-to-closed transition must fit entirely between polls.
    // Pause only our disposable exporter and wait for the stop to take effect.
    server.pause();
    let mut writer = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&file))
        .await
        .unwrap();
    row_in(&mut writer, "new", "other", 3000, "openai", Some(millis())).await;
    writer.close().await.unwrap();
    check();
    server.resume();
    server.expect(&[&sample("openai", "output", 50)]).await;
    check();

    // Now force an overlapping WAL read. Only the last writable connection
    // can clean up its own sidecars, so release the reader first.
    let mut writer = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&file))
        .await
        .unwrap();
    row_in(
        &mut writer,
        "overlap",
        "other",
        3000,
        "openai",
        Some(millis()),
    )
    .await;
    server.expect(&[&sample("openai", "output", 100)]).await;
    drop(server);
    writer.close().await.unwrap();
    check();
}

#[tokio::test]
async fn no_symlinks_and_no_partial_credit_for_invalid_breakdowns() {
    let dir = tempdir().unwrap();
    let file = dir.path().join(SOURCE);
    let mut db = database(&file).await;
    std::os::unix::fs::symlink(&file, dir.path().join("link")).unwrap();
    let server = Server::start(dir.path(), &["--opencode-db", "link"]);
    server
        .expect(&[r#"ai_collector_up{agent="opencode"} 0"#])
        .await;
    drop(server);
    let server = Server::start(dir.path(), &["--opencode-db", SOURCE]);
    server.expect(&[UP_OC]).await;
    let mut tx = db.begin().await.unwrap();
    for (id, bad) in [("bool", "true"), ("negative", "-1"), ("absent", "null")] {
        row_in(&mut tx, id, "other", 3000, "openai", Some(millis())).await;
        sqlx::query(
            "UPDATE session_message SET data=json_set(data,'$.tokens.output',json(?)) WHERE id=?",
        )
        .bind(bad)
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    for id in ["", " \t "] {
        row_in(&mut tx, id, "other", 3000, "openai", Some(millis())).await;
    }
    tx.commit().await.unwrap();
    let body = server
        .expect(&[
            r#"ai_collector_parse_errors_total{agent="opencode",reason="schema"} 5"#,
            r#"ai_collector_feature_up{agent="opencode",feature="tokens"} 0"#,
        ])
        .await;
    assert!(!body.contains("ai_tokens_total{"));
    row_in(&mut db, "verified", "other", 4000, "openai", Some(millis())).await;
    server
        .expect(&[
            &sample("openai", "output", 50),
            r#"ai_collector_feature_up{agent="opencode",feature="tokens"} 1"#,
        ])
        .await;
}

#[tokio::test]
async fn large_baseline_does_not_replay_on_idle_or_tail_replacement() {
    let dir = tempdir().unwrap();
    let mut db = database(&dir.path().join(SOURCE)).await;
    let mut tx = db.begin().await.unwrap();
    for n in 0..300 {
        row_in(
            &mut tx,
            &format!("PRIVATE-{n}"),
            "other",
            2500,
            "openai",
            Some(3000),
        )
        .await;
    }
    tx.commit().await.unwrap();
    let server = Server::start(dir.path(), &["--opencode-db", SOURCE]);
    server
        .expect(&[
            UP_OC,
            r#"ai_collector_records_processed_total{agent="opencode"} 300"#,
            &sample("openai", "input", 0),
        ])
        .await;
    tokio::time::sleep(Duration::from_millis(650)).await;
    server
        .expect(&[r#"ai_collector_records_processed_total{agent="opencode"} 300"#])
        .await;
    row_in(&mut db, "new", "other", 2500, "openai", Some(millis())).await;
    server
        .expect(&[
            r#"ai_collector_records_processed_total{agent="opencode"} 301"#,
            &sample("openai", "input", 400),
        ])
        .await;
    let mut tx = db.begin().await.unwrap();
    sqlx::query("DELETE FROM session_message WHERE id='new'")
        .execute(&mut *tx)
        .await
        .unwrap();
    row_in(
        &mut tx,
        "replacement",
        "other",
        2500,
        "openai",
        Some(millis()),
    )
    .await;
    tx.commit().await.unwrap();
    server.expect(&[&sample("openai", "input", 800)]).await;
}

async fn ready(server: &Server, status: u16) {
    let url = server.1.replace("/metrics", "/readyz");
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    while client.get(&url).send().await.unwrap().status() != status {
        assert!(Instant::now() < until, "expected readiness {status}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn feed_go(root: &Path, input: &serde_json::Value, ok: bool, options: &[&str]) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(root)
        .args(["opencode-quota", "--directory", "go"])
        .args(options)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(input.to_string().as_bytes());
    let result = child.wait_with_output().unwrap();
    assert_eq!(result.status.success(), ok);
    assert!(
        result.stdout.is_empty() && !String::from_utf8_lossy(&result.stderr).contains("PRIVATE")
    );
}

async fn check_standalone_health(root: &Path, file: &Path) -> Server {
    let saved_feed = root.join("saved-go");
    fs::rename(root.join("go"), &saved_feed).unwrap();
    let standalone = Server::start(root, &["--opencode-quota-dir", "go"]);
    let down = r#"ai_collector_feature_up{agent="opencode",feature="quota"} 0"#;
    standalone.expect(&[down]).await;
    ready(&standalone, 503).await;
    fs::rename(saved_feed, root.join("go")).unwrap();
    let body=standalone.expect(&[r#"ai_quota_remaining_ratio{agent="opencode",bucket="go_weekly",scope="local",window="weekly"} 0.01"#]).await;
    assert!(!body.contains(r#"ai_tokens_total{agent="opencode""#));
    ready(&standalone, 200).await;
    let snapshot = fs::read(file).unwrap();
    replace_quota_snapshot(file, b"{} invalid");
    standalone.expect(&[down]).await;
    ready(&standalone, 503).await;
    // An unchanged invalid snapshot must remain unhealthy on subsequent polls.
    tokio::time::sleep(Duration::from_millis(1150)).await;
    ready(&standalone, 503).await;
    replace_quota_snapshot(file, &snapshot);
    ready(&standalone, 200).await;
    standalone
}

#[tokio::test]
async fn go_quota_has_three_independent_meters_and_no_assumed_month_length() {
    use serde_json::json;
    let dir = tempdir().unwrap();
    let root = dir.path();
    let _db = database(&root.join(SOURCE)).await;
    let at = (time::OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let base = time::OffsetDateTime::now_utc();
    let observed = base
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let expiry = |days| {
        (base + time::Duration::days(days))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let capture = |data, ok| feed_go(root, &data, ok, &["--observed-at", &observed]);
    let mut response = json!({"PRIVATE":true,"usage":{
        "rolling":{"status":"ok","percent":30,"resetsAt":at},
        "weekly":{"status":"rate-limited","percent":100,"resetsAt":expiry(2)},
        "monthly":{"status":"ok","percent":50,"resetsAt":expiry(12)}}});
    feed_go(root, &response, false, &[]);
    assert!(!root.join("go").exists());
    capture(response.clone(), true);
    let file = root.join("go/opencode-quota.json");
    let original = fs::read_to_string(&file).unwrap();
    assert!(!original.contains("PRIVATE"));
    capture(response.clone(), true);
    for invalid in [
        json!(101),
        json!(-1),
        json!("PRIVATE"),
        json!(99.5),
        json!(100),
    ] {
        response["usage"]["rolling"]["percent"] = invalid;
        capture(response.clone(), false);
    }
    capture(json!({"error":{"message":"PRIVATE"}}), false);
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    let args = [
        "--opencode-db",
        SOURCE,
        "--opencode-quota-dir",
        "go",
        "--quota-ttl",
        "3",
    ];
    let server = Server::start(root, &args);
    let body=server.expect(&[UP_OC,
        r#"ai_quota_remaining_ratio{agent="opencode",bucket="go_rolling",scope="local",window="five_hour"} 0.7"#,
        r#"ai_quota_remaining_ratio{agent="opencode",bucket="go_weekly",scope="local",window="weekly"} 0"#,
        r#"ai_quota_remaining_ratio{agent="opencode",bucket="go_monthly",scope="local",window="monthly"} 0.5"#,
    ]).await;
    assert!(
        !body.contains(r#"ai_quota_window_duration_seconds{agent="opencode",bucket="go_monthly""#)
    );
    let expired=server.expect(&[UP_OC,r#"ai_quota_available{agent="opencode",bucket="go_weekly",scope="local",window="weekly"} 0"#]).await;
    assert!(!expired.contains("ai_quota_remaining_ratio{"));
    ready(&server, 200).await;
    let now = || {
        time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap()
    };
    let stamp = now();
    response["usage"]["rolling"]["percent"] = json!(100);
    feed_go(root, &response, false, &["--observed-at", &stamp]);
    let body=server.expect(&[r#"ai_quota_exhausted{agent="opencode",bucket="go_weekly",scope="local",window="weekly"} 1"#]).await;
    assert!(!body.contains(r#"ai_quota_remaining_ratio{agent="opencode",bucket="go_rolling""#));
    let saved = fs::read_to_string(&file).unwrap();
    response["usage"]["rolling"]["percent"] = json!(30);
    response["usage"]["weekly"]["percent"] = json!(99);
    response["usage"]["weekly"]["status"] = json!("ok");
    for invalid in [&at[..], "2000-01-01T00:00:00Z", "PRIVATE"] {
        feed_go(root, &response, false, &["--observed-at", invalid]);
    }
    assert_eq!(saved, fs::read_to_string(&file).unwrap());
    feed_go(root, &response, true, &["--observed-at", &now()]);
    drop(server);
    let standalone = check_standalone_health(root, &file).await;
    response["usage"]["weekly"]["percent"] = json!(0);
    response["usage"]["weekly"]["resetsAt"] = json!(expiry(7));
    feed_go(root, &response, true, &["--observed-at", &now()]);
    standalone.expect(&[
        r#"ai_quota_remaining_ratio{agent="opencode",bucket="go_weekly",scope="local",window="weekly"} 1"#,
        &format!(r#"ai_quota_reset_timestamp_seconds{{agent="opencode",bucket="go_weekly",scope="local",window="weekly"}} {}"#,base.unix_timestamp()+7*86400),
        &format!(r#"ai_quota_reset_timestamp_seconds{{agent="opencode",bucket="go_monthly",scope="local",window="monthly"}} {}"#,base.unix_timestamp()+12*86400)
    ]).await;
    response["usage"]["weekly"]["percent"] = json!(99);
    capture(response, false);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&file).unwrap()).unwrap()["slots"]
            [1]["used"],
        0
    );
}

#[tokio::test]
async fn stale_completion_waits_for_the_restarted_step_without_reserving_it() {
    let dir = tempdir().unwrap();
    let mut db = database(&dir.path().join(SOURCE)).await;
    let server = Server::start(dir.path(), &["--opencode-db", SOURCE]);
    server.expect(&[UP_OC]).await;
    // Both sides of the invalid interval fall within one wall-clock second.
    let created = millis() + 5;
    let created = created + i64::from(created % 1_000 == 0);
    let mut tx = db.begin().await.unwrap();
    row_in(
        &mut tx,
        "restart",
        "other",
        created,
        "openai",
        Some(created - 1),
    )
    .await;
    row_in(
        &mut tx,
        "equal",
        "other",
        created,
        "openrouter",
        Some(created),
    )
    .await;
    tx.commit().await.unwrap();
    let body = server.expect(&[&sample("openrouter", "output", 50)]).await;
    assert!(!body.contains(&sample("openai", "output", 50)));
    assert!(
        body.contains(r#"ai_collector_parse_errors_total{agent="opencode",reason="schema"} 1"#)
    );
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.time.completed',?,'$.tokens.output',80) WHERE id='restart'")
        .bind(created+1).execute(&mut db).await.unwrap();
    server
        .expect(&[
            &sample("openai", "output", 80),
            &sample("openrouter", "output", 50),
        ])
        .await;
    row_in(
        &mut db,
        "next",
        "other",
        created + 2,
        "openrouter",
        Some(created + 2),
    )
    .await;
    server
        .expect(&[
            &sample("openai", "output", 80),
            &sample("openrouter", "output", 100),
        ])
        .await;
}
