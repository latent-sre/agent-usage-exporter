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
        // Cross multiple lookup pages and a verification page. Earlier
        // input must still constrain the next observation after the gap.
        let middle = (20..=280).map(|n| output(2, n)).collect::<Vec<_>>();
        segment(root, "middle", &middle);
        segment(
            root,
            "tail",
            &[input_output(3, 110, 280), input_output(4, 130, 290)],
        );
        for (day, name) in order.iter().enumerate() {
            let since = format!("2025-12-0{}", day + 1);
            run(root, &[], &["import", "--codex", name, "--since", &since]);
        }
        let report = run(root, &[], &["report"]);
        assert_eq!(report["total"]["tokens"], 260 + 30, "{order:?}");
        assert_eq!(report["conflicts"], 1);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 260 + 30);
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
    check_older_projection(root, 60).await;
}

#[tokio::test]
async fn verify_checks_older_claims_on_different_primary_counters() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    // The first segment is ordered by output. The second is ordered by
    // total. Its 90 input cannot fit beside the known 50 output in 120.
    segment(
        root,
        "head",
        &[input_output(1, 60, 40), input_output(2, 80, 50)],
    );
    let partial = |second, total, input| {
        let mut row = point(second, total);
        row["payload"]["info"]["total_token_usage"] =
            json!({"total_tokens":total,"input_tokens":input});
        row
    };
    segment(root, "tail", &[partial(3, 120, 90), partial(4, 140, 100)]);
    check_older_projection(root, 50).await;
}

#[test]
fn different_pairs_can_establish_order_on_different_counters() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let partial = |second, total, input: Option<u64>, output: Option<u64>| {
        let mut row = point(second, total);
        row["payload"]["info"]["total_token_usage"] =
            json!({"total_tokens":total, "input_tokens":input, "output_tokens":output});
        row
    };
    // The last interval shares input with the first and output with the
    // second. There is no increasing field available in all three.
    segment(
        root,
        "input",
        &[partial(1, 0, Some(0), None), partial(2, 10, Some(10), None)],
    );
    segment(
        root,
        "output",
        &[
            partial(3, 10, None, Some(0)),
            partial(4, 20, None, Some(10)),
        ],
    );
    segment(
        root,
        "both",
        &[input_output(5, 10, 10), input_output(6, 20, 20)],
    );
    for (index, name) in ["input", "output", "both"].iter().enumerate() {
        let since = format!("2025-12-0{}", index + 1);
        let stats = run(root, &[], &["import", "--codex", name, "--since", &since]);
        assert_eq!(stats["accepted"], 1, "{name}");
    }
    assert_eq!(run(root, &[], &["verify"])["tokens"], 40);
}

async fn check_older_projection(root: &Path, stored: u64) {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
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
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], stored);
    let check = command(root, &[], &["verify"]);
    assert!(
        !check.status.success(),
        "contradictory counters in old ledger"
    );
    assert!(String::from_utf8_lossy(&check.stderr).contains("overlapping Codex counters"));
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], stored);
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

#[test]
fn complementary_parent_counts_must_fit_in_the_later_total() {
    for order in [["head", "tail"], ["tail", "head"]] {
        for input in [50, 60] {
            let dir = tempdir().unwrap();
            let root = dir.path();
            segment(root, "head", &[breakdown(1, 70, 40), breakdown(2, 100, 60)]);
            let input_only = |second, total, value| {
                let mut row = point(second, total);
                row["payload"]["info"]["total_token_usage"] =
                    json!({"total_tokens":total,"input_tokens":value});
                row
            };
            segment(
                root,
                "tail",
                &[input_only(3, 110, input), input_only(4, 140, input + 30)],
            );
            run(root, &[], &["import", "--codex", order[0]]);
            run(
                root,
                &[],
                &["import", "--codex", order[1], "--since", "2026-01-01"],
            );
            let view = run(root, &[], &["verify"]);
            // The previous 60 output leave at most 50 possible input.
            assert_eq!(
                view["tokens"],
                if input == 50 { 60 } else { 30 },
                "{order:?} input={input}"
            );
        }
    }
}

#[test]
fn mixed_counter_imports_require_a_shared_increasing_field_in_every_batch() {
    // The second and fourth intervals have flat output. A later interval
    // with only output growth cannot establish separation from those two.
    let rows = [(0, 0), (10, 10), (20, 10), (30, 20), (40, 20), (50, 30)];
    for last_input in [50, 60] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let points: Vec<_> = rows
            .into_iter()
            .chain([(last_input, 40)])
            .enumerate()
            .map(|(n, (i, o))| input_output(n as u8, i, o))
            .collect();
        segment(root, "combined", &points);
        let import = ["import", "--codex", "combined"];
        run(root, &[], &import);
        assert_eq!(run(root, &[], &import)["rows"], 0);
        // Each separate invocation must take the database path with no
        // in-memory proof of any earlier reservation.
        let split = ["--profile", "separate"];
        for (i, pair) in points.windows(2).enumerate() {
            let name = format!("split-{i}");
            segment(root, &name, pair);
            let since = format!("2025-12-0{}", i + 1);
            run(
                root,
                &split,
                &["import", "--codex", &name, "--since", &since],
            );
        }
        for store in [&[][..], &split[..]] {
            let manifest = run(root, store, &["verify"]);
            assert_eq!(manifest["tokens"], if last_input == 50 { 80 } else { 100 });
            assert_eq!(manifest["conflicts"], u64::from(last_input == 50));
        }
    }
}

#[test]
fn independently_imported_cache_and_uncached_floors_constrain_later_input() {
    // Each pair of files is consistent. Together the first two require
    // at least 100 uncached plus 20 cached tokens at the start of the third.
    for order in permutations([0, 1, 2]) {
        for final_input in [110, 120] {
            for mixed in [false, true] {
                let tmp = tempdir().unwrap();
                let root = tmp.path();
                let sample = |second: u8, input: Option<u64>, cache: Option<u64>| {
                    let mut row = point(second, 0);
                    let tick = usize::from(second - 1);
                    let total = if mixed {
                        [None, None, None, None, Some(160), Some(180)][tick]
                    } else {
                        Some([190, 200, 220, 230, 240, 250][tick])
                    };
                    let output = mixed.then_some([10, 20, 21, 25, 30, 40][tick]);
                    row["payload"]["info"]["total_token_usage"] = json!({
                        "total_tokens":total, "output_tokens":output, "input_tokens":input,
                        "cached_input_tokens":cache,
                    });
                    row
                };
                segment(
                    root,
                    "uncached",
                    &[sample(1, Some(90), Some(0)), sample(2, Some(100), Some(0))],
                );
                segment(
                    root,
                    "cache",
                    &[sample(3, None, Some(20)), sample(4, None, Some(20))],
                );
                segment(
                    root,
                    "input",
                    &[
                        sample(5, Some(final_input), None),
                        sample(6, Some(final_input + 10), None),
                    ],
                );
                // The mixed case has 10 input + 10 output, then 4 output,
                // then 20 reported. All single-basis segments add 10 each.
                let increments = if mixed { [20, 4, 20] } else { [10; 3] };
                let mut expected = 0;
                for (index, part) in order.into_iter().enumerate() {
                    let name = ["uncached", "cache", "input"][part];
                    let since = format!("2025-12-0{}", index + 1);
                    let import = run(root, &[], &["import", "--codex", name, "--since", &since]);
                    let conflict = final_input == 110 && index == 2;
                    assert_eq!(
                        import["conflicts"],
                        u64::from(conflict),
                        "{order:?} {name} input={final_input} mixed={mixed}"
                    );
                    if !conflict {
                        expected += increments[part];
                    }
                    assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
                }
            }
        }
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn verify_three_primary_counters_across_reader_and_replica_pages() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    let store = replica(&uri, "three", "queue");
    // One group credits 20 from total, then 10 input + 5 output without
    // total, then 10 input while output stays flat. Each index crosses its
    // 256-row page. Neither the reader nor sync ends on that same boundary.
    let groups = 258;
    let points = (0..=groups * 3)
        .map(|n| {
            json!({"type":"event_msg","payload":{"type":"token_count","info":{
                "total_token_usage":{
                    "input_tokens":10*n,"output_tokens":5*(n-n/3),
                    "total_tokens":(n%3 != 2).then_some(20*n)
                }
            }}})
        })
        .collect::<Vec<_>>();
    segment(root, "three", &points);
    let imported = run(root, &store, &["import", "--codex", "three"]);
    assert_eq!(imported["accepted"], groups * 3);
    assert_eq!(run(root, &store, &["verify"])["tokens"], groups * 45);
    for expected in [groups * 3, 0] {
        let synced = run(root, &store, &["sync", "--batch-size", "127"]);
        assert_eq!(synced["acknowledged"], expected);
        let manifest = run(root, &store[..8], &["verify"]);
        assert_eq!(manifest["tokens"], groups * 45);
        assert_eq!(manifest["conflicts"], 0);
    }
}
