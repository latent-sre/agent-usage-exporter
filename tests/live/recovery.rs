//! Recovery belongs to a resumed file checkpoint. Only aggregate counts leave the reader.
use super::{Server, UP, append, codex, fs, row, tempdir};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn dated(value: &str) -> String {
    let stamp = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    value.replacen('{', &format!(r#"{{"timestamp":"{stamp}","#), 1)
}

const CLAUDE: &str = r#"ai_recovered_tokens_total{agent="claude"} 80"#;
const NO_LIVE: &str = r#"ai_tokens_total{agent="claude",model="demo",type="output"} 0"#;

#[tokio::test]
async fn only_new_complete_dated_appends_recover_once() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("original");
    fs::write(&path, dated(&row("baseline", 999))).unwrap();
    let args = ["--claude", "original"];
    let before = Server::start(dir.path(), &args);
    before.expect(&[UP, NO_LIVE]).await;
    drop(before);
    let increment = dated(&row("offline", 80));
    let stale = row("older", 70).replacen('{', r#"{"timestamp":"2001-01-01T00:00:00Z","#, 1);
    let partial = dated(&row("partial", 20));
    append(
        &path,
        &format!(
            "{increment}{increment}{}{stale}{}",
            row("undated", 40),
            partial.trim_end()
        ),
    );
    let resumed = Server::start(dir.path(), &args);
    let body = resumed
        .expect(&[
            UP,
            NO_LIVE,
            CLAUDE,
            r#"ai_collector_recovery_records_total{agent="claude",result="recovered"} 1"#,
            r#"ai_collector_recovery_records_total{agent="claude",result="undated"} 1"#,
            r#"ai_collector_recovery_records_total{agent="claude",result="outside_window"} 1"#,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
        ])
        .await;
    assert!(!body.contains("ai_collector_last_event_timestamp_seconds{"));
    append(&path, &format!("\n{}", row("live", 13)));
    resumed
        .expect(&[
            CLAUDE,
            r#"ai_tokens_total{agent="claude",model="demo",type="output"} 13"#,
        ])
        .await;
    drop(resumed);
    let replay = Server::start(dir.path(), &args);
    let body = replay.expect(&[UP]).await;
    assert!(
        !body
            .lines()
            .any(|line| line.starts_with("ai_recovered_tokens_total{") && !line.ends_with(" 0"))
    );
}

#[tokio::test]
async fn watched_cumulative_resume_precedes_cold_copy_and_excludes_replacement() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("z.jsonl");
    let header = r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
"#;
    fs::write(&path, format!("{header}{}", dated(&codex(120, 0)))).unwrap();
    let args = ["--codex-root", "."];
    let up = r#"ai_collector_up{agent="codex"} 1"#;
    let before = Server::start(dir.path(), &args);
    before
        .expect(&[
            up,
            r#"ai_collector_records_processed_total{agent="codex"} 2"#,
        ])
        .await;
    drop(before);
    let total = dated(&codex(200, 0));
    append(
        &path,
        &format!("{}{total}", "{\"type\":\"ignored\"}\n".repeat(600)),
    );
    let copy = dir.path().join("a.jsonl");
    fs::write(&copy, format!("{header}{total}")).unwrap();
    let resumed = Server::start(dir.path(), &args);
    let expected = r#"ai_recovered_tokens_total{agent="codex"} 80"#;
    resumed
        .expect(&[
            up,
            expected,
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 0"#,
        ])
        .await;
    append(&path, &dated(&codex(211, 0)));
    resumed
        .expect(&[
            expected,
            r#"ai_tokens_total{agent="codex",model="unknown",type="output"} 11"#,
        ])
        .await;
    drop(resumed);
    fs::rename(&path, dir.path().join("rotated")).unwrap();
    fs::write(&path, format!("{header}{}", dated(&codex(500, 0)))).unwrap();
    let after = Server::start(dir.path(), &args);
    let body = after
        .expect(&[
            up,
            r#"ai_collector_records_processed_total{agent="codex"} 2"#,
        ])
        .await;
    assert!(
        !body
            .lines()
            .any(|line| line.starts_with("ai_recovered_tokens_total{") && !line.ends_with(" 0"))
    );
}

#[tokio::test]
async fn a_replaced_copy_does_not_consume_recovery_from_the_original() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("z");
    let copy = dir.path().join("a");
    fs::write(&path, row("a", 500)).unwrap();
    fs::write(&copy, row("b", 500)).unwrap();
    let args = ["--claude", "a", "--claude", "z"];
    let before = Server::start(dir.path(), &args);
    before.expect(&[UP, NO_LIVE]).await;
    drop(before);
    append(&path, &dated(&row("offline", 80)));
    fs::rename(&copy, dir.path().join("older")).unwrap();
    fs::copy(&path, &copy).unwrap();
    let after = Server::start(dir.path(), &args);
    after.expect(&[UP, NO_LIVE, CLAUDE]).await;
}

#[tokio::test]
async fn unmarked_cursor_and_native_writer_do_not_claim_recovery() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let dir = tempdir().unwrap();
    let path = dir.path().join("a");
    fs::write(&path, row("first", 100)).unwrap();
    let args = ["--claude", "a"];
    let before = Server::start(dir.path(), &args);
    before.expect(&[UP, NO_LIVE]).await;
    drop(before);
    // The original cursor shape did not prove the first baseline finished.
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(dir.path().join("state/live.sqlite")),
    )
    .await
    .unwrap();
    let saved: String = sqlx::query_scalar("SELECT cursor FROM cursors")
        .fetch_one(&mut db)
        .await
        .unwrap();
    let mut saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert!(
        saved
            .as_object_mut()
            .unwrap()
            .remove("recover_after")
            .is_some()
    );
    sqlx::query("UPDATE cursors SET cursor=?")
        .bind(saved.to_string())
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    append(&path, &dated(&row("legacy", 80)));
    let after = Server::start(dir.path(), &args);
    after
        .expect(&[
            UP,
            NO_LIVE,
            r#"ai_recovered_tokens_total{agent="claude"} 0"#,
        ])
        .await;
    drop(after);
    append(&path, &dated(&row("covered-by-native", 80)));
    super::receiver_token(dir.path());
    let listener = super::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    drop(listener);
    let native = Server::start(
        dir.path(),
        &[
            "--claude",
            "a",
            "--receive-http",
            &port,
            "--receiver-token-file",
            "auth",
        ],
    );
    let body = native
        .expect(&[
            UP,
            r#"ai_collector_records_processed_total{agent="claude"} 1"#,
        ])
        .await;
    assert!(!body.contains("ai_recovered_tokens_total{"));
    drop(native);
    append(&path, &dated(&row("ambiguous-switch", 80)));
    let resumed = Server::start(dir.path(), &args);
    resumed
        .expect(&[
            UP,
            NO_LIVE,
            r#"ai_recovered_tokens_total{agent="claude"} 0"#,
        ])
        .await;
}
