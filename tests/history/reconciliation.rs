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
    run(root, &[], &["import", "--codex", "head"]);
    admit_legacy_tail(root, stored).await;
}

async fn admit_legacy_tail(root: &Path, stored: u64) {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    // Reconstruct the older ledger by admitting the tail independently.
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
            .map(|(n, (i, o))| input_output(u8::try_from(n).unwrap(), i, o))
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

fn partial(second: u8, counters: Value) -> Value {
    let mut row = point(second, 0);
    row["payload"]["info"]["total_token_usage"] = counters;
    row
}

fn total_output(second: u8, total: u64, output: u64) -> Value {
    partial(second, json!({"total_tokens":total,"output_tokens":output}))
}

fn total_head() -> [Value; 2] {
    [total_output(1, 90, 10), total_output(2, 100, 20)]
}

fn returning_total(total: u64) -> [Value; 2] {
    [
        input_output(3, 50, 20),
        partial(
            4,
            json!({"total_tokens":total,"input_tokens":70,"output_tokens":30}),
        ),
    ]
}

fn total_gap(root: &Path, returning: u64) {
    segment(root, "head", &total_head());
    segment(
        root,
        "middle",
        &[input_output(3, 50, 20), input_output(4, 70, 30)],
    );
    let tail = [
        total_output(5, returning, 30),
        total_output(6, returning + 10, 40),
    ];
    segment(root, "tail", &tail);
}

#[test]
fn returning_parent_in_the_second_file_must_cover_proven_growth() {
    for last in [120, 130] {
        for order in [[0, 1], [1, 0]] {
            let dir = tempdir().unwrap();
            let root = dir.path();
            let parts = [total_head(), returning_total(last)];
            for (i, part) in order.into_iter().enumerate() {
                segment(root, &format!("{i}.jsonl"), &parts[part]);
            }
            let import = ["import", "--codex-root", "."];
            run(root, &[], &import);
            let report = run(root, &[], &["report"]);
            // The second step proves +20 input and +10 output after total 100.
            let valid = last == 130;
            assert_eq!(
                report["coverage"],
                if valid { "selected_inputs" } else { "partial" },
                "{order:?} ending at {last}"
            );
            let expected = if valid {
                40
            } else if order[0] == 0 {
                10
            } else {
                30
            };
            assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
            assert_eq!(run(root, &[], &import)["rows"], 0);
        }
    }
}

#[test]
fn interrupted_input_preserves_evidence_after_reopening_the_ledger() {
    use std::io::Write;
    let dir = tempdir().unwrap();
    let root = dir.path();
    let rows = sparse::interrupted();
    let mut file = fs::File::create(root.join("session")).unwrap();
    let cmd = ["import", "--codex", "session"];
    file.write_all(rows[..5].concat().as_bytes()).unwrap();
    assert_eq!(run(root, &[], &cmd)["accepted"], 1);
    file.write_all(rows[5..].concat().as_bytes()).unwrap();
    let summary = run(root, &[], &cmd);
    assert_eq!(summary["ambiguous"], 1);
    assert_eq!(summary["accepted"], 3);
    assert_eq!(run(root, &[], &cmd)["rows"], 0);
    let report = run(root, &[], &["report"]);
    assert_eq!(report["coverage"], "partial");
    assert_eq!(report["total"]["tokens"], 60);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 60);
}

#[test]
fn separate_component_bounds_preserve_the_last_good_checkpoint() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let rows = sparse::separate_components();
    let mut file = fs::File::create(root.join("source")).unwrap();
    let cmd = ["import", "--codex", "source"];
    file.write_all(rows[..4].concat().as_bytes()).unwrap();
    assert_eq!(run(root, &[], &cmd)["accepted"], 0);
    file.write_all(rows[4..].concat().as_bytes()).unwrap();
    let result = run(root, &[], &cmd);
    assert_eq!(result["ambiguous"], 1);
    assert_eq!(result["accepted"], 2);
    assert_eq!(run(root, &[], &cmd)["rows"], 0);
    let report = run(root, &[], &["report"]);
    assert_eq!(report["coverage"], "partial");
    assert_eq!(report["total"]["tokens"], 30);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 30);
}

type Windows = [[Value; 2]; 3];

fn separated_windows(valid: bool) -> [(&'static str, Windows); 3] {
    let all = |at, total, input, output| {
        partial(
            at,
            json!({"total_tokens":total, "input_tokens":input, "output_tokens":output}),
        )
    };
    let total = if valid { 120 } else { 119 };
    let input = if valid { 55 } else { 54 };
    let cache = u64::from(!valid);
    // At 100, the two components together accounted for at most 70.
    let separate = [
        [
            partial(1, json!({"total_tokens":90, "input_tokens":40})),
            partial(2, json!({"total_tokens":100, "input_tokens":50})),
        ],
        [total_output(3, 100, 20), total_output(4, 110, 25)],
        [all(5, total, 60, 30), all(6, total + 10, 60, 40)],
    ];
    // At the same total of 100, all 50 input tokens were uncached.
    // The first interval uses output, the rest use total.
    let reads = |at, total, output| {
        partial(
            at,
            json!({
                "total_tokens":total, "input_tokens":input, "output_tokens":output, "cached_input_tokens":5
            }),
        )
    };
    let mixed = [
        [
            partial(1, json!({"output_tokens":0, "cached_input_tokens":0})),
            partial(
                2,
                json!({"output_tokens":10, "total_tokens":100, "cached_input_tokens":0}),
            ),
        ],
        [all(3, 100, 50, 10), all(4, 110, 50, 20)],
        [reads(5, 120, 20), reads(6, 130, 30)],
    ];
    // The first 10 were neither cached nor reasoning. At 20 the split
    // uses the entire total, so at least 10 uncached or visible remain.
    let initial = |at, total| {
        partial(
            at,
            json!({
                "total_tokens":total, "cached_input_tokens":0, "reasoning_output_tokens":0
            }),
        )
    };
    let joint = |at, total| {
        partial(
            at,
            json!({
                "total_tokens":total, "input_tokens":10, "output_tokens":10,
                "cached_input_tokens":cache, "reasoning_output_tokens":10
            }),
        )
    };
    let combined = [
        [initial(1, 0), initial(2, 10)],
        [partial(3, json!({"total_tokens":10})), all(4, 20, 10, 10)],
        [joint(5, 30), joint(6, 40)],
    ];
    [
        ("separate", separate),
        ("mixed", mixed),
        ("combined", combined),
    ]
}

#[tokio::test]
async fn separate_component_bounds_constrain_every_window_order_and_old_ledger() {
    let names = ["head", "middle", "tail"];
    for valid in [false, true] {
        for (case, windows) in separated_windows(valid) {
            let setup = || {
                let tmp = tempdir().unwrap();
                for (name, pair) in names.into_iter().zip(&windows) {
                    segment(tmp.path(), name, pair);
                }
                tmp
            };
            for order in permutations(names) {
                let tmp = setup();
                let root = tmp.path();
                for name in order {
                    import_window(root, name);
                }
                let r = run(root, &[], &["report"]);
                assert_eq!(
                    r["coverage"],
                    if valid { "selected_inputs" } else { "partial" },
                    "{case}, {order:?}"
                );
                let verified = run(root, &[], &["verify"]);
                assert_eq!(
                    verified["tokens"],
                    if valid { 30 } else { 20 },
                    "{case}, {order:?}"
                );
                assert_eq!(
                    verified["conflicts"],
                    u64::from(!valid),
                    "{case}, {order:?}"
                );
            }
            if !valid {
                let tmp = setup();
                import_window(tmp.path(), "head");
                import_window(tmp.path(), "middle");
                admit_legacy_tail(tmp.path(), 30).await;
            }
        }
    }
}

fn interrupted_segments(root: &Path, mixed: bool, valid: bool) {
    if mixed {
        segment(root, "head", &total_head());
        segment(
            root,
            "middle",
            &[input_output(3, 50, 20), input_output(4, 70, 30)],
        );
        // At total 100 the input was at most 50. Input then grew by at
        // least 30 (including 10 in the gap), and output grew by 10.
        let start = if valid { 140 } else { 139 };
        let row = |second, total, output| {
            partial(
                second,
                json!({"input_tokens":80,"total_tokens":total,"output_tokens":output}),
            )
        };
        segment(root, "tail", &[row(5, start, 30), row(6, start + 10, 40)]);
    } else {
        segment(
            root,
            "head",
            &[input_output(1, 90, 10), input_output(2, 100, 20)],
        );
        let row = |second, cache, output| {
            partial(
                second,
                json!({"cached_input_tokens":cache,"output_tokens":output}),
            )
        };
        segment(root, "middle", &[row(3, 20, 20), row(4, 40, 30)]);
        // At least 80 uncached inputs must remain alongside the 50 reads.
        let input = if valid { 130 } else { 129 };
        let last = |second, output| {
            partial(
                second,
                json!({"input_tokens":input,"cached_input_tokens":50,"output_tokens":output}),
            )
        };
        segment(root, "tail", &[last(5, 30), last(6, 40)]);
    }
}

#[test]
fn changes_between_independent_windows_constrain_every_arrival_order() {
    for mixed in [false, true] {
        for valid in [true, false] {
            for order in permutations(["head", "middle", "tail"]) {
                let dir = tempdir().unwrap();
                let root = dir.path();
                interrupted_segments(root, mixed, valid);
                for name in order {
                    import_window(root, name);
                }
                let report = run(root, &[], &["report"]);
                assert_eq!(
                    report["coverage"],
                    if valid { "selected_inputs" } else { "partial" },
                    "{order:?}, mixed {mixed}"
                );
                let verified = run(root, &[], &["verify"]);
                let last = match (mixed, order[2]) {
                    (true, "middle") => 30,
                    (false, "head") => 20,
                    _ => 10,
                };
                let measured = if mixed { 50 } else { 40 };
                assert_eq!(verified["conflicts"], u64::from(!valid));
                assert_eq!(
                    verified["tokens"],
                    if valid { measured } else { measured - last }
                );
            }
        }
    }
}

fn import_window(root: &Path, name: &str) {
    let second = match name {
        "head" => 1,
        "middle" => 3,
        _ => 5,
    };
    let since = format!("2026-01-01T00:00:0{second}Z");
    let until = format!("2026-01-01T00:00:0{}Z", second + 2);
    run(
        root,
        &[],
        &[
            "import", "--codex", name, "--since", &since, "--until", &until,
        ],
    );
}

#[tokio::test]
async fn verification_rejects_hidden_growth_in_older_three_window_ledgers() {
    for mixed in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        interrupted_segments(root, mixed, false);
        import_window(root, "head");
        import_window(root, "middle");
        admit_legacy_tail(root, if mixed { 50 } else { 40 }).await;
    }
}

#[test]
fn returning_parent_after_a_gap_is_checked_in_each_arrival_order() {
    for order in permutations(["head", "middle", "tail"]) {
        for valid in [false, true] {
            for same_basis in [false, true] {
                let dir = tempdir().unwrap();
                let root = dir.path();
                if same_basis {
                    // Cache reads grew by 20. Input must reach 120 even
                    // without a paired input and cache measurement.
                    let cache = |second, count, output| {
                        partial(
                            second,
                            json!({"cached_input_tokens":count,"output_tokens":output}),
                        )
                    };
                    segment(
                        root,
                        "head",
                        &[input_output(1, 90, 10), input_output(2, 100, 20)],
                    );
                    segment(root, "middle", &[cache(3, 20, 20), cache(4, 40, 30)]);
                    let n = if valid { 120 } else { 110 };
                    segment(
                        root,
                        "tail",
                        &[input_output(5, n, 30), input_output(6, n + 10, 40)],
                    );
                } else {
                    total_gap(root, if valid { 130 } else { 120 });
                }
                for name in order {
                    import_window(root, name);
                }
                let report = run(root, &[], &["report"]);
                assert_eq!(
                    report["conflicts"],
                    u64::from(!valid),
                    "{order:?}, same basis {same_basis}, valid {valid}"
                );
                let verified = run(root, &[], &["verify"]);
                // Keep the two earlier admissions when the third contradicts them.
                let last = match (same_basis, order[2]) {
                    (true, "middle") | (false, "head" | "tail") => 10,
                    (true, _) => 20,
                    _ => 30,
                };
                assert_eq!(verified["tokens"], if valid { 50 } else { 50 - last });
            }
        }
    }
}

#[tokio::test]
async fn verify_rejects_returning_parent_in_legacy_projections() {
    for mixed in [true, false] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        if mixed {
            segment(root, "head", &total_head());
            segment(root, "tail", &returning_total(120));
        } else {
            segment(
                root,
                "head",
                &[input_output(1, 90, 10), input_output(2, 100, 20)],
            );
            segment(
                root,
                "tail",
                &[
                    partial(3, json!({"cached_input_tokens":20,"output_tokens":20})),
                    partial(
                        4,
                        json!({"input_tokens":110,"cached_input_tokens":40,"output_tokens":30}),
                    ),
                ],
            );
        }
        check_older_projection(root, if mixed { 40 } else { 30 }).await;
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn returning_parent_across_replica_deliveries() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for order in permutations(["head", "middle", "tail"]) {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        total_gap(root, 120);
        let scope = format!("gap-{}-{}", order[0], order[1]);
        for name in order {
            let local = format!("state-{name}");
            let mut store = replica(&uri, name, &local);
            store[5] = &scope;
            run(root, &store, &["import", "--codex", name]);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 0);
        }
        let mut store = replica(&uri, "head", "state-head");
        store[5] = &scope;
        let manifest = run(root, &store[..8], &["verify"]);
        assert_eq!(manifest["conflicts"], 1, "{order:?}");
        assert_eq!(
            manifest["tokens"],
            if order[2] == "middle" { 20 } else { 40 }
        );
    }
}

#[tokio::test]
async fn mixed_append_cache_follows_sqlite_transactions_and_legacy_writes() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    use std::io::Write;

    async fn cached(db: &mut SqliteConnection) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM aue_append_cache")
            .fetch_one(db)
            .await
            .unwrap()
    }
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    // An output interval, a flat output interval, then output growth again.
    segment(
        root,
        "session",
        &[
            input_output(1, 0, 0),
            input_output(2, 15, 5),
            input_output(3, 30, 5),
            input_output(4, 45, 15),
        ],
    );
    let import = ["import", "--codex", "session"];
    let options = SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite"));
    assert_eq!(run(root, &[], &import)["accepted"], 3);
    let mut db = SqliteConnection::connect_with(&options).await.unwrap();
    assert_eq!(cached(&mut db).await, 1);
    // An older binary knows only the ledger tables. A rolled back change
    // must invalidate the proof inside its transaction and restore it after.
    for change in [
        "UPDATE aue_events SET conflicted=1",
        "DELETE FROM aue_spans",
        "UPDATE aue_spans SET begin_at=begin_at",
    ] {
        let mut tx = db.begin().await.unwrap();
        sqlx::query(change).execute(&mut *tx).await.unwrap();
        assert_eq!(cached(&mut tx).await, 0);
        tx.rollback().await.unwrap();
        assert_eq!(cached(&mut db).await, 1);
    }
    // An unreadable shortcut must fall back to the real guards.
    sqlx::query("UPDATE aue_append_cache SET payload='{}'")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let mut file = fs::OpenOptions::new()
        .append(true)
        .open(root.join("session"))
        .unwrap();
    writeln!(file, "{}", input_output(5, 60, 20)).unwrap();
    assert_eq!(run(root, &[], &import)["accepted"], 1);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 80);
    let item = run(root, &[], &["explain"])["sample"][0]["event"]
        .as_str()
        .unwrap()
        .to_owned();
    run(
        root,
        &[],
        &[
            "correct",
            "--event",
            &item,
            "--revision",
            "1",
            "--delete",
            "--apply",
        ],
    );
    let mut db = SqliteConnection::connect_with(&options).await.unwrap();
    assert_eq!(cached(&mut db).await, 0);
}

#[test]
fn hidden_parent_still_limits_total_and_signed_guard_space() {
    let max = i64::MAX as u64;
    for (first, second, third) in [
        // Output alone consumes more than the one remaining signed token.
        (
            [
                partial(1, json!({"output_tokens":1})),
                partial(2, json!({"output_tokens":2,"total_tokens":max-1})),
            ],
            [
                partial(3, json!({"output_tokens":2})),
                partial(4, json!({"output_tokens":4})),
            ],
            None,
        ),
        // Cache growth implies >=120 input. At 30 output, 140 total is
        // impossible even when the new segment omits input altogether.
        (
            [input_output(1, 90, 10), input_output(2, 100, 20)],
            [
                partial(3, json!({"cached_input_tokens":20,"output_tokens":20})),
                partial(4, json!({"cached_input_tokens":40,"output_tokens":30})),
            ],
            Some([
                partial(5, json!({"total_tokens":140,"output_tokens":30})),
                partial(6, json!({"total_tokens":150,"output_tokens":40})),
            ]),
        ),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        for (n, rows) in [Some(first), Some(second), third]
            .into_iter()
            .flatten()
            .enumerate()
        {
            let name = format!("part-{n}");
            segment(root, &name, &rows);
            run(
                root,
                &[],
                &[
                    "import",
                    "--codex",
                    &name,
                    "--since",
                    &format!("2025-12-0{}", n + 1),
                ],
            );
        }
        assert_eq!(run(root, &[], &["report"])["conflicts"], 1);
        run(root, &[], &["verify"]);
    }
}
