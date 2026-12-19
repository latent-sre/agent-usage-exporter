//! Recovery belongs to a resumed file checkpoint. Only aggregate counts leave the reader.
use super::{EIGHTY, Server, UP, append, codex, fs, row, tempdir};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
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
    let (native, _, _) = Server::native(dir.path(), &["--claude", "a"], false);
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

async fn reject_checkpoint(root: &std::path::Path) -> SqliteConnection {
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("state/live.sqlite")),
    )
    .await
    .unwrap();
    // Inject failure after insertion of the new identity, before cursor commit.
    sqlx::raw_sql(
        "CREATE TRIGGER fail_checkpoint BEFORE INSERT ON cursors
                   BEGIN SELECT RAISE(ABORT, 'PRIVATE'); END;",
    )
    .execute(&mut db)
    .await
    .unwrap();
    db
}

async fn restore_checkpoint(mut db: SqliteConnection) {
    sqlx::query("DROP TRIGGER fail_checkpoint")
        .execute(&mut db)
        .await
        .unwrap();
}

#[tokio::test]
async fn rejected_checkpoint_rolls_back_identity_and_live_credit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("claude");
    fs::write(&path, row("old", 500)).unwrap();
    let server = Server::start(dir.path(), &["--claude", "claude"]);
    server.expect(&[UP, NO_LIVE]).await;
    let mut db = reject_checkpoint(dir.path()).await;
    append(&path, &row("new", 80));
    server
        .expect(&[r#"ai_collector_up{agent="claude"} 0"#, NO_LIVE])
        .await;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM seen")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(count, 1);
    restore_checkpoint(db).await;
    server
        .expect(&[
            UP,
            EIGHTY,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 0"#,
        ])
        .await;
}

#[tokio::test]
async fn crash_after_a_rejected_append_recovers_once_without_live_credit() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    fs::write(&path, row("original", 500)).unwrap();
    let args = ["--claude", "session"];
    let server = Server::start(dir.path(), &args);
    server.expect(&[UP, NO_LIVE]).await;
    let db = reject_checkpoint(dir.path()).await;
    append(&path, &dated(&row("new", 80)).repeat(2));
    server
        .expect(&[r#"ai_collector_up{agent="claude"} 0"#, NO_LIVE])
        .await;
    // SIGKILL while the failed write still cannot be retried.
    drop(server);
    restore_checkpoint(db).await;
    let retry = Server::start(dir.path(), &args);
    retry
        .expect(&[
            UP,
            NO_LIVE,
            CLAUDE,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
        ])
        .await;
    drop(retry);
    let restart = Server::start(dir.path(), &args);
    let body = restart
        .expect(&[UP, r#"ai_recovered_tokens_total{agent="claude"} 0"#])
        .await;
    assert!(!body.contains("ai_tokens_total{"));
}

#[tokio::test]
async fn failed_rotation_checkpoint_keeps_only_the_original_prefix_out_of_live_usage() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("session");
    fs::write(&path, row("original", 500)).unwrap();
    let server = Server::start(dir.path(), &["--claude", "session"]);
    server.expect(&[UP, NO_LIVE]).await;
    let db = reject_checkpoint(dir.path()).await;

    // Keep a complete historical record and part of a second at the boundary.
    let replacement = dir.path().join("new");
    fs::write(
        &replacement,
        format!("{}{}", row("old", 700), row("partial", 600).trim_end()),
    )
    .unwrap();
    fs::rename(replacement, &path).unwrap();
    server
        .expect(&[r#"ai_collector_up{agent="claude"} 0"#, NO_LIVE])
        .await;
    let fresh = row("live", 80);
    append(&path, &format!("\n{fresh}{fresh}"));
    restore_checkpoint(db).await;
    let scrape = server
        .expect(&[
            UP,
            r#"ai_collector_records_processed_total{agent="claude"} 5"#,
            r#"ai_collector_duplicates_suppressed_total{agent="claude"} 1"#,
        ])
        .await;
    assert!(
        scrape.lines().any(|line| line == EIGHTY),
        "the committed retry must credit 80 once, got {:?}",
        scrape
            .lines()
            .find(|line| line.starts_with("ai_tokens_total{"))
    );
    drop(server);
    let resumed = Server::start(dir.path(), &["--claude", "session"]);
    let replay = resumed
        .expect(&[UP, r#"ai_recovered_tokens_total{agent="claude"} 0"#])
        .await;
    assert!(!replay.contains("ai_tokens_total{"));
}
