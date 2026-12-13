//! Reservation and suppression behavior across offline replicas and the fleet.
use super::*;
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

const PRUNE: &[&str] = &["retention", "--before", "2026-03-09", "--apply"];
const RESTORE: &[&str] = &["migrate", "--to", "sqlite", "--apply"];
const PUSH: &[&str] = &["migrate", "--to", "postgres", "--apply"];

fn correct(root: &Path, store: &[&str], deletion: bool) {
    let sample = run(root, store, &["explain"]);
    let event = sample["sample"][0]["event"].as_str().unwrap();
    let mut args = vec!["correct", "--event", event, "--revision", "1", "--apply"];
    if deletion {
        args.push("--delete");
    } else {
        args.extend(["--output", "90"]);
    }
    run(root, store, &args);
}

async fn db(root: &Path, dir: &str) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join(dir).join("ledger.sqlite")),
    )
    .await
    .unwrap()
}

async fn remove_guard(root: &Path, store: &[&str], basis: i64) {
    let mut db = db(root, store[9]).await;
    assert_eq!(
        sqlx::query("DELETE FROM aue_spans WHERE basis=$1")
            .bind(basis)
            .execute(&mut db)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    db.close().await.unwrap();
    for action in [&["verify"][..], &["backup", "--to", "saved"], PUSH] {
        assert!(!command(root, store, action).status.success());
    }
}

#[tokio::test]
async fn retention_prunes_deleted_usage_once_and_indexes_the_pending_check() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    run(
        root,
        &[],
        &["import", "--claude-root", "PRIVATE", "--project", "first"],
    );
    correct(root, &[], true);
    assert_eq!(run(root, &[], &["verify"])["revisions"], 2);
    let mut local = db(root, "history").await;
    sqlx::query("DROP INDEX IF EXISTS aue_outbox_event")
        .execute(&mut local)
        .await
        .unwrap();
    local.close().await.unwrap();
    assert_eq!(
        run(
            root,
            &[],
            &["retention", "--before", "2026-03-09", "--project", "other"]
        )["eligible"],
        0
    );
    assert_eq!(run(root, &[], PRUNE)["eligible"], 1);
    assert_eq!(run(root, &[], &["verify"])["revisions"], 1);
    assert_eq!(run(root, &[], PRUNE)["eligible"], 0);
    let mut local = db(root, "history").await;
    let (_, _, _, plan): (i64, i64, i64, String) = sqlx::query_as(
        "EXPLAIN QUERY PLAN SELECT COUNT(*) FROM aue_outbox WHERE scope='demo' AND event_id='demo'",
    )
    .fetch_one(&mut local)
    .await
    .unwrap();
    assert!(plan.contains("aue_outbox_event"), "{plan}");
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn correction_binds_the_reservation_on_the_previous_basis() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let a = replica(&uri, "a", "a");
    let b = replica(&uri, "b", "b");
    write_codex_interval(root, 100, 200);
    let file = root.join("interval");
    let lines = fs::read_to_string(&file).unwrap();
    fs::write(file, lines.replace(",\"total_tokens\":100", "")).unwrap();
    run(root, &a, &["import", "--codex", "interval"]);
    run(root, &a, &["sync"]);
    write_codex_interval(root, 150, 200);
    run(root, &b, &["import", "--codex", "interval"]);
    correct(root, &b, false);
    run(root, &b, &["sync"]);
    let copy = replica(&uri, "restore", "copy");
    run(root, &copy, RESTORE);
    assert_eq!(run(root, &copy, &["verify"])["tokens"], 90);
    remove_guard(root, &copy, 1).await;
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn older_retention_reservation_survives_other_usage_and_a_newer_deletion() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let wide = replica(&uri, "wide", "wide");
    let narrow = replica(&uri, "narrow", "narrow");
    write_codex_interval(root, 100, 200);
    run(root, &wide, &["import", "--codex", "interval"]);
    run(root, &wide, &["sync"]);
    run(root, &wide, PRUNE);
    run(root, &wide, &["sync"]);
    write_codex_interval(root, 150, 200);
    run(root, &narrow[2..10], &["import", "--codex", "interval"]);
    correct(root, &narrow[2..10], false);
    run(root, &narrow, PRUNE);
    run(root, &narrow, &["sync"]);
    let copy = replica(&uri, "restore", "copy");
    run(root, &copy, RESTORE);
    assert_eq!(run(root, &copy, &["verify"])["revisions"], 3);
    remove_guard(root, &copy, 0).await;
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn delivery_protects_the_widest_suppression_or_keeps_the_queue() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for blocked in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        let narrow = replica(&uri, "narrow", "narrow");
        let earlier = replica(&uri, "earlier", "earlier");
        let wide = replica(&uri, "wide", "wide");
        write_codex_interval(root, 150, 200);
        run(root, &narrow, &["import", "--codex", "interval"]);
        run(root, &narrow, &["sync"]);
        if blocked {
            write_codex_interval(root, 100, 150);
            run(root, &earlier, &["import", "--codex", "interval"]);
            run(root, &earlier, &["sync"]);
        }
        write_codex_interval(root, 100, 200);
        run(root, &wide[2..10], &["import", "--codex", "interval"]);
        run(root, &wide, PRUNE);
        let before = run(root, &wide[..8], &["verify"]);
        if blocked {
            assert!(!command(root, &wide, &["sync"]).status.success());
            assert_eq!(run(root, &wide, &["verify"])["pending"], 1);
            assert_eq!(run(root, &wide[..8], &["verify"]), before);
        } else {
            run(root, &wide, &["sync"]);
            write_codex_interval(root, 100, 150);
            run(root, &earlier, &["import", "--codex", "interval"]);
            run(root, &earlier, &["sync"]);
            assert_eq!(run(root, &wide[..8], &["verify"])["tokens"], 0);
            assert_eq!(run(root, &wide[..8], PRUNE)["eligible"], 2);
            assert_eq!(run(root, &wide[..8], PRUNE)["eligible"], 0);
        }
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn competing_suppressions_migrate_without_restoring_pruned_revisions() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let copy = replica(&uri, "restore", "copy");
    let import = ["import", "--claude-root", "PRIVATE"];
    run(root, &copy[2..10], &import);
    let mut local = db(root, "copy").await;
    let raw: (String, String, i64, String, String, i64) =
        sqlx::query_as("SELECT * FROM aue_revisions")
            .fetch_one(&mut local)
            .await
            .unwrap();
    local.close().await.unwrap();
    for machine in ["first", "second"] {
        let peer = replica(&uri, machine, machine);
        run(root, &peer[2..10], &import);
        if machine == "second" {
            correct(root, &peer[2..10], false);
        }
        run(root, &peer, PRUNE);
        run(root, &peer, &["sync"]);
    }
    let before = run(root, &copy[..8], &["verify"]);
    assert_eq!(before["revisions"], 2);
    run(root, &copy, RESTORE);
    assert_eq!(run(root, &copy, &["verify"]), before);
    let mut local = db(root, "copy").await;
    sqlx::query("INSERT INTO aue_revisions VALUES($1,$2,$3,$4,$5,$6)")
        .bind(raw.0)
        .bind(raw.1)
        .bind(raw.2)
        .bind(raw.3)
        .bind(raw.4)
        .bind(raw.5)
        .execute(&mut local)
        .await
        .unwrap();
    local.close().await.unwrap();
    assert!(!command(root, &copy, PUSH).status.success());
    assert_eq!(run(root, &copy[..8], &["verify"]), before);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn peer_binds_its_wider_guard_before_accepting_a_narrow_deletion() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let wide = replica(&uri, "wide", "wide");
    let narrow = replica(&uri, "narrow", "narrow");
    write_codex_interval(root, 100, 200);
    run(root, &wide, &["import", "--codex", "interval"]);
    run(root, &wide, &["sync"]);
    write_codex_interval(root, 150, 200);
    run(root, &narrow[2..10], &["import", "--codex", "interval"]);
    run(root, &narrow, PRUNE);
    let path = root.join("narrow/ledger.sqlite");
    let pending = fs::read(&path).unwrap();
    run(root, &narrow, &["sync"]);
    let accepted = run(root, &narrow[..8], &["verify"]);
    fs::write(&path, pending).unwrap();
    assert_eq!(run(root, &narrow, &["sync"])["duplicate_receipts"], 1);
    assert_eq!(run(root, &narrow[..8], &["verify"]), accepted);
    let copy = replica(&uri, "copy", "copy");
    run(root, &copy, RESTORE);
    let mut local = db(root, "copy").await;
    assert_eq!(
        sqlx::query("UPDATE aue_spans SET begin_at=150 WHERE begin_at=100")
            .execute(&mut local)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    local.close().await.unwrap();
    assert!(!command(root, &copy, &["verify"]).status.success());
}

#[tokio::test]
async fn damaged_current_guard_cannot_be_signed_away_by_a_delete() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    write_codex_interval(root, 100, 200);
    run(root, &[], &["import", "--codex", "interval"]);
    let sample = run(root, &[], &["explain"]);
    let id = sample["sample"][0]["event"].as_str().unwrap();
    let mut local = db(root, "history").await;
    sqlx::query("DELETE FROM aue_spans")
        .execute(&mut local)
        .await
        .unwrap();
    local.close().await.unwrap();
    assert!(
        !command(
            root,
            &[],
            &[
                "correct",
                "--event",
                id,
                "--revision",
                "1",
                "--delete",
                "--apply"
            ]
        )
        .status
        .success()
    );
}
