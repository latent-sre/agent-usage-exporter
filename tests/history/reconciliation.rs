//! Counter gaps, conflicting reservations and independent delivery orders.
use super::*;

fn permutations<T: Copy>([a, b, c]: [T; 3]) -> [[T; 3]; 6] {
    [
        [a, b, c],
        [a, c, b],
        [b, a, c],
        [b, c, a],
        [c, a, b],
        [c, b, a],
    ]
}

#[path = "../common/sparse.rs"]
mod sparse;

#[test]
fn sparse_counter_rejection_keeps_the_last_valid_checkpoint() {
    use std::io::Write;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let rows = sparse::session();
    let import = ["import", "--codex", "session"];
    let mut file = fs::File::create(root.join("session")).unwrap();
    file.write_all(rows[..3].concat().as_bytes()).unwrap();
    assert_eq!(run(root, &[], &import)["accepted"], 1);
    file.write_all(rows[3..].concat().as_bytes()).unwrap();
    let summary = run(root, &[], &import);
    let view = run(root, &[], &["explain"]);
    assert_eq!(view["total"]["tokens"], 120, "count from 100 to 220");
    assert_eq!(view["total"]["quantities"]["unclassified"], 40);
    assert_eq!(view["total"]["quantities"]["output_inclusive"], 80);
    assert_eq!(view["coverage"], "partial");
    assert_eq!(summary["ambiguous"], 1);
    assert_eq!(run(root, &[], &import)["rows"], 0);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 120);
}

#[test]
fn missing_middle_counters_cannot_separate_overlapping_input() {
    for order in permutations(["head", "middle", "tail"]) {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        segment(
            root,
            "head",
            &[input_output(1, 100, 10), input_output(2, 120, 20)],
        );
        let output = |second, value| {
            let mut row = point(second, value);
            row["payload"]["info"]["total_token_usage"]["total_tokens"] = Value::Null;
            row
        };
        segment(root, "middle", &[output(2, 20), output(3, 25)]);
        segment(
            root,
            "tail",
            &[input_output(3, 110, 25), input_output(4, 130, 35)],
        );
        for (day, name) in order.iter().enumerate() {
            let since = format!("2025-12-0{}", day + 1);
            run(root, &[], &["import", "--codex", name, "--since", &since]);
        }
        let report = run(root, &[], &["report"]);
        assert_eq!(report["total"]["tokens"], 35, "{order:?}");
        assert_eq!(report["conflicts"], 1);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 35);
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn replica_gaps_must_preserve_known_output_even_when_the_tail_omits_it() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for order in [["head", "tail"], ["tail", "head"]] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        let row = |second, total, input, output: Option<u64>| {
            let mut row = point(second, total);
            let counts = &mut row["payload"]["info"]["total_token_usage"];
            counts["input_tokens"] = json!(input);
            counts["output_tokens"] = json!(output);
            row
        };
        segment(
            root,
            "head",
            &[row(1, 100, 60, Some(40)), row(2, 130, 80, Some(50))],
        );
        // Only 10 new tokens separate the files. The input counter grew by 20.
        segment(
            root,
            "tail",
            &[row(3, 140, 100, None), row(4, 160, 120, None)],
        );
        for machine in order {
            let dir = format!("state-{machine}");
            let mut store = replica(&uri, machine, &dir);
            store[5] = order[0];
            run(root, &store, &["import", "--codex", machine]);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 0);
            let result = run(root, &store[..8], &["verify"]);
            assert_eq!(result["tokens"], if order[0] == "head" { 30 } else { 20 });
            assert_eq!(result["conflicts"], u64::from(machine == order[1]));
        }
    }
}

#[tokio::test]
async fn verify_rejects_previously_credited_overlap_beyond_a_gap() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    segment(
        root,
        "head",
        &[input_output(1, 100, 10), input_output(2, 120, 20)],
    );
    segment(
        root,
        "tail",
        &[input_output(3, 110, 25), input_output(4, 130, 35)],
    );
    run(root, &[], &["import", "--codex", "head"]);
    // Reconstruct the older ledger with two independently admitted intervals.
    // Leave every signed payload, revision and reference intact.
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TEMP TABLE held AS SELECT * FROM aue_spans; DELETE FROM aue_spans;")
        .execute(&mut db)
        .await
        .unwrap();
    let tail = run(
        root,
        &[],
        &["import", "--codex", "tail", "--since", "2026-01-01"],
    );
    assert_eq!(tail["accepted"], 1);
    sqlx::query("INSERT INTO aue_spans SELECT * FROM held")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], 60);
    let check = command(root, &[], &["verify"]);
    assert!(!check.status.success(), "reused input in old ledger");
    assert!(String::from_utf8_lossy(&check.stderr).contains("overlapping Codex counters"));
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], 60);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn delivery_order_cannot_replay_corrected_or_suppressed_intervals() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for order in permutations(["original", "corrected", "deleted"]) {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        segment(root, "source", &[point(1, 100), point(2, 180)]);
        let mut expected = 80;
        for machine in order {
            let store = replica(&uri, machine, machine);
            run(root, &store, &["import", "--codex", "source"]);
            if machine != "original" {
                let view = run(root, &store, &["explain"]);
                let event = view["sample"][0]["event"].as_str().unwrap();
                let mut change = vec!["correct", "--event", event, "--revision", "1", "--apply"];
                if machine == "deleted" {
                    expected = 0;
                    change.push("--delete");
                } else {
                    if expected > 0 {
                        expected = 90;
                    }
                    change.extend(["--output", "90"]);
                }
                run(root, &store, &change);
            }
            let pending = root.join(machine).join("ledger.sqlite");
            let saved = fs::read(&pending).unwrap();
            let count = run(root, &store, &["sync", "--batch-size", "1"])["acknowledged"].clone();
            let verified = run(root, &store[..8], &["verify"]);
            assert_eq!(verified["tokens"], expected, "{order:?} after {machine}");
            assert_eq!(verified["conflicts"], 0);
            // Lose the local acknowledgment. Re-deliver the same revisions
            // in one batch and compare the complete remote manifest.
            fs::write(&pending, saved).unwrap();
            assert_eq!(run(root, &store, &["sync"])["duplicate_receipts"], count);
            assert_eq!(run(root, &store[..8], &["verify"]), verified);
        }
    }
}
