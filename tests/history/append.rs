//! Fresh CLI processes, shared SQLite scope and disposable ordered evidence.
use super::*;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

fn seed(root: &Path, name: &str) {
    let mut file = fs::File::create(root.join(name)).unwrap();
    let header = json!({"type":"session_meta","payload":{"id":name}});
    writeln!(file, "{header}").unwrap();
    for (second, input, output) in [(1, 0, 0), (2, 15, 5), (3, 30, 5), (4, 45, 15)] {
        writeln!(file, "{}", input_output(second, input, output)).unwrap();
    }
    assert_eq!(run(root, &[], &["import", "--codex", name])["accepted"], 3);
}

fn append(root: &Path, name: &str) {
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(root.join(name))
        .unwrap();
    writeln!(file, "{}", input_output(5, 60, 20)).unwrap();
    let cmd = ["import", "--codex", name];
    assert_eq!(run(root, &[], &cmd)["accepted"], 1);
    assert_eq!(run(root, &[], &cmd)["rows"], 0);
}

async fn connection(root: &Path) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap()
}

async fn cached(root: &Path) -> Value {
    let mut db = connection(root).await;
    let raw: String = sqlx::query_scalar("SELECT payload FROM aue_append_cache")
        .fetch_one(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    assert!(!raw.contains("PRIVATE"));
    serde_json::from_str(&raw).unwrap()
}

#[tokio::test]
async fn alternating_sessions_reuse_each_others_untouched_evidence() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    seed(root, "PRIVATE-a");
    seed(root, "PRIVATE-b");
    let initial = cached(root).await;
    let both = initial["sessions"]
        .as_array()
        .expect("two independent proofs");
    assert_eq!(both.len(), 2);
    append(root, "PRIVATE-a");
    let first = cached(root).await;
    assert_eq!(first["sessions"][1], both[0], "untouched session B");
    assert_ne!(first["sessions"][0], both[1], "session A advanced");
    append(root, "PRIVATE-b");
    let second = cached(root).await;
    assert_eq!(
        second["sessions"][1], first["sessions"][0],
        "untouched session A"
    );
    assert_ne!(second["sessions"][0], both[0], "session B advanced");
    assert_eq!(run(root, &[], &["verify"])["tokens"], 160);
}

#[tokio::test]
async fn unrelated_new_events_preserve_codex_evidence_under_the_writer_lock() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    seed(root, "PRIVATE-rollout");
    let initial = cached(root).await;
    fs::write(root.join("claude"), row("other", START, 80)).unwrap();
    assert_eq!(
        run(root, &[], &["import", "--claude", "claude"])["accepted"],
        1
    );
    assert_eq!(cached(root).await, initial);
    append(root, "PRIVATE-rollout");
    assert_eq!(run(root, &[], &["verify"])["tokens"], 1080 + 80);
}

#[tokio::test]
async fn malformed_cache_bytes_cannot_block_a_valid_ledger() {
    for damage in [
        "UPDATE aue_append_cache SET payload=CAST(x'80' AS TEXT)",
        "UPDATE aue_append_cache SET digest=CAST(x'80' AS TEXT)",
        "UPDATE aue_append_cache SET payload=x'FE'",
        "UPDATE aue_append_cache SET digest=x'FE'",
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        seed(root, "source");
        let mut db = connection(root).await;
        assert_eq!(
            sqlx::query(damage)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
        db.close().await.unwrap();
        assert_eq!(run(root, &[], &["verify"])["tokens"], 60);
        append(root, "source");
        assert_eq!(run(root, &[], &["verify"])["tokens"], 80);
        assert!(cached(root).await["sessions"].is_array());
    }
}

#[tokio::test]
async fn eviction_keeps_the_most_recent_session_and_refills_from_the_ledger() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    seed(root, "a");
    seed(root, "b");
    let start = cached(root).await;
    let a = &start["sessions"][1]["id"];
    let b = &start["sessions"][0]["id"];
    assert!(a.is_array() && b.is_array() && a != b);
    for i in 2..16 {
        seed(root, &format!("session-{i}"));
    }
    append(root, "a");
    seed(root, "another");
    let full = cached(root).await;
    let sessions = full["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 16);
    assert!(sessions.iter().any(|s| s["id"] == *a));
    assert!(!sessions.iter().any(|s| s["id"] == *b));
    append(root, "b");
    assert_eq!(cached(root).await["sessions"][0]["id"], *b);
    let verified = run(root, &[], &["verify"]);
    assert_eq!(verified["tokens"], 17 * 60 + 2 * 20);
    assert_eq!(verified["conflicts"], 0);
}

#[tokio::test]
async fn failed_cache_write_rolls_back_the_projection_and_checkpoint() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    seed(root, "a");
    seed(root, "b");
    let initial = cached(root).await;
    let mut db = connection(root).await;
    sqlx::query(
        "CREATE TRIGGER fail_cache BEFORE INSERT ON aue_append_cache
                 BEGIN SELECT RAISE(ABORT,'simulated write failure'); END",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(root.join("a"))
        .unwrap();
    writeln!(file, "{}", input_output(5, 60, 20)).unwrap();
    let cmd = ["import", "--codex", "a"];
    assert!(!command(root, &[], &cmd).status.success());
    assert_eq!(cached(root).await, initial);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 120);
    sqlx::query("DROP TRIGGER fail_cache")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    assert_eq!(run(root, &[], &cmd)["accepted"], 1);
    assert_eq!(run(root, &[], &cmd)["accepted"], 0);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 140);
}
