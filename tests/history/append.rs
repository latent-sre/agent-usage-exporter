//! Fresh CLI processes, shared SQLite scope and disposable ordered evidence.
use super::*;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

fn write_seed(root: &Path, name: &str) {
    let mut file = fs::File::create(root.join(name)).unwrap();
    let header = json!({"type":"session_meta","payload":{"id":name}});
    writeln!(file, "{header}").unwrap();
    for (second, input, output) in [(1, 0, 0), (2, 15, 5), (3, 30, 5), (4, 45, 15)] {
        writeln!(file, "{}", input_output(second, input, output)).unwrap();
    }
}

fn seed(root: &Path, name: &str) {
    write_seed(root, name);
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

// Separate windows leave cross-file checks to the ledger. The first three
// reach 45 input including 15 cached. The fourth shows only output.
fn write_windows(root: &Path, mixed: bool, returning: (u64, u64)) {
    for index in 0..5 {
        let snapshot = |offset: u8| {
            let step = u64::from(index + offset);
            let mut value = input_output(2 * index + offset, 15 * step, 5 * step);
            let counts = &mut value["payload"]["info"]["total_token_usage"];
            if mixed && index == 0 {
                counts["total_tokens"] = json!(20 * step);
            }
            match (index, offset) {
                (3, _) => counts["input_tokens"] = Value::Null,
                (4, 0) => {
                    counts["input_tokens"] = json!(returning.0);
                    counts["cached_input_tokens"] = json!(returning.1);
                }
                _ => counts["cached_input_tokens"] = json!(5 * step),
            }
            value
        };
        segment(root, &format!("part-{index}"), &[snapshot(0), snapshot(1)]);
    }
}

async fn discard_cache(root: &Path) -> u64 {
    let mut db = connection(root).await;
    let deleted = sqlx::query("DELETE FROM aue_append_cache")
        .execute(&mut db)
        .await
        .unwrap()
        .rows_affected();
    db.close().await.unwrap();
    deleted
}

async fn compare_ledgers(order: [u8; 3], mixed: bool, returning: (u64, u64), credit: Option<u64>) {
    let trial = tempdir().unwrap();
    let reference = tempdir().unwrap();
    let root = trial.path();
    let directory = reference.path().join("history");
    // The first import creates a disposable key. Share it so even the
    // complete verification manifests must agree across fresh processes.
    let control = [
        "--history-dir",
        directory.to_str().unwrap(),
        "--key-file",
        "history/local.key",
    ];
    let now = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    };
    let started = now();
    let compare = |args: &[&str]| {
        let mut actual = run(root, &[], args);
        let mut rebuilt = run(root, &control, args);
        if args == ["report"] {
            // Separate imports can commit on opposite sides of a second.
            // Validate their observation times independently of accounting.
            let window = started..=now();
            for report in [&mut actual, &mut rebuilt] {
                let last = report["source_lifetime"]["last_import"].take();
                assert!(last.as_u64().is_some_and(|t| window.contains(&t)));
            }
        }
        assert!(
            actual == rebuilt,
            "mismatch for {args:?}, order {order:?}, mixed {mixed}, returning {returning:?}"
        );
        actual
    };
    write_windows(root, mixed, returning);
    let import = |index: u8| {
        let name = format!("part-{index}");
        let since = format!("2025-12-0{}", index + 1);
        compare(&["import", "--codex", &name, "--since", &since])
    };
    for index in order.into_iter().chain([3]) {
        assert_eq!(import(index)["accepted"], 1);
        discard_cache(reference.path()).await;
    }

    // A different Codex session and then a fresh Claude credit exercise
    // the reuse of unaffected evidence under the lock.
    write_seed(root, "other");
    assert_eq!(compare(&["import", "--codex", "other"])["accepted"], 3);
    fs::write(root.join("request"), row("new", START, 80)).unwrap();
    assert_eq!(compare(&["import", "--claude", "request"])["accepted"], 1);
    assert_eq!(cached(root).await["sessions"].as_array().unwrap().len(), 2);
    assert_eq!(discard_cache(reference.path()).await, 1);
    let result = import(4);
    assert_eq!(result["conflicts"], u64::from(credit.is_none()));
    assert_eq!(result["accepted"], u64::from(credit.is_some()));
    assert_eq!(import(4)["rows"], 0);

    // Three 20-token spans, five output-only tokens, 60 from the other
    // session and 1,080 from Claude. Only a consistent tail adds tokens.
    let expected = 65 + 60 + 1080 + credit.unwrap_or(0);
    assert_eq!(compare(&["verify"])["tokens"], expected);
    let report = compare(&["report"]);
    assert_eq!(report["total"]["tokens"], expected);
    let coverage = if credit.is_some() {
        "selected_inputs"
    } else {
        "partial"
    };
    assert_eq!(report["coverage"], coverage);
}

#[tokio::test]
async fn cached_imports_match_rebuilt_ledgers_after_other_writes() {
    for mixed in [false, true] {
        for order in [[0, 1, 2], [1, 0, 2], [2, 1, 0]] {
            // The final window ends with 75 input and adds five output.
            // Check a gap, an exact join, and two kinds of overlap.
            for (returning, credit) in [
                ((60, 20), Some(20)),
                ((45, 15), Some(35)),
                ((44, 15), None),
                ((45, 16), None), // 29 uncached would reuse one of the prior 30.
            ] {
                compare_ledgers(order, mixed, returning, credit).await;
            }
        }
    }
}
