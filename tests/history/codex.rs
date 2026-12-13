//! Synthetic cumulative snapshots, including files delivered out of order.
use super::*;

fn point(second: u8, n: u64) -> Value {
    json!({"type":"event_msg","timestamp":format!("2026-01-01T00:00:{second:02}Z"),
        "payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":n,"output_tokens":n}}}})
}

fn segment(root: &Path, file: &str, rows: &[Value]) {
    let mut lines = String::from("{\"type\":\"session_meta\",\"payload\":{\"id\":\"shared\"}}\n");
    for row in rows {
        lines.push_str(&row.to_string());
        lines.push('\n');
    }
    fs::write(root.join(file), lines).unwrap();
}

#[test]
fn exact_join_does_not_lose_the_prefix_or_mark_coverage_partial() {
    for tail in [vec![point(2, 150)], vec![point(2, 150), point(3, 180)]] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        segment(root, "tail", &tail);
        segment(root, "earlier", &[point(1, 100), point(2, 150)]);
        for name in ["tail", "earlier"] {
            run(root, &[], &["import", "--codex", name]);
        }
        let r = run(root, &[], &["report"]);
        assert_eq!(r["total"]["tokens"], if tail.len() == 1 { 50 } else { 80 });
        assert_eq!(r["coverage"], "selected_inputs");
        segment(root, "copy", &[point(1, 100), point(2, 150)]);
        assert_eq!(
            run(root, &[], &["import", "--codex", "copy"])["accepted"],
            0
        );
        assert_eq!(run(root, &[], &["report"])["coverage"], "selected_inputs");
    }
}

#[test]
fn failed_join_preserves_both_history_checkpoints() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    segment(root, "tail", &[point(2, 150), point(3, 180)]);
    segment(root, "head", &[point(0, 100), point(1, 200)]);
    run(root, &[], &["import", "--codex", "tail"]);
    run(root, &[], &["import", "--codex", "head"]);
    segment(
        root,
        "head",
        &[point(0, 100), point(1, 200), point(2, 150), point(4, 220)],
    );
    run(root, &[], &["import", "--codex", "head"]);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 120);
}

#[test]
fn undated_snapshot_preserves_order_but_never_supplies_a_dated_start() {
    for intermediate in [100, 110] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut undated = point(1, intermediate);
        undated["timestamp"] = Value::Null;
        let mut snapshots = vec![point(1, 100), undated];
        segment(root, "session", &snapshots);
        let args = ["import", "--codex", "session", "--since", "2026-01-01"];
        run(root, &[], &args);
        snapshots.extend([point(0, 120), point(2, 200), point(3, 230)]);
        segment(root, "session", &snapshots);
        let result = run(root, &[], &args);
        assert_eq!(result["outside_window"], 1);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 30);
    }
}

#[test]
fn stale_turn_context_cannot_change_the_model_or_the_price_key() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let model = |n, name| json!({"type":"turn_context","timestamp":point(n,0)["timestamp"],"payload":{"model":name}});
    segment(
        root,
        "session",
        &[
            model(2, "gpt-5"),
            point(2, 100),
            model(1, "gpt-5.4"),
            point(1, 100),
            point(3, 180),
        ],
    );
    run(root, &[], &["import", "--codex", "session"]);
    let report = run(root, &[], &["report"]);
    assert_eq!(report["groups"][0]["model"], "gpt-5");
    assert_eq!(report["total"]["tokens"], 80);
}

#[test]
fn unrepresentable_interval_is_excluded_instead_of_losing_its_guard() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let n = i64::MAX as u64;
    segment(
        root,
        "session",
        &[point(1, n - 50), point(2, n + 1), point(3, n - 10)],
    );
    let result = run(root, &[], &["import", "--codex", "session"]);
    assert_eq!(result["ambiguous"], 1);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 40);
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn mixed_cumulative_fields_do_not_create_a_second_credit() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for order in [["full", "sparse"], ["sparse", "full"]] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        let mut store = [
            "--postgres-file",
            &uri,
            "--account",
            order[0],
            "--key-file",
            "key",
            "--installation",
            "a",
            "--history-dir",
            "a",
            "--hybrid",
        ];
        for machine in order {
            store[7] = machine;
            store[9] = machine;
            let mut rows = [point(1, 100), point(2, 200)];
            if machine == "sparse" {
                for r in &mut rows {
                    r["payload"]["info"]["total_token_usage"]["total_tokens"] = Value::Null;
                }
            }
            segment(root, "session", &rows);
            run(root, &store, &["import", "--codex", "session"]);
            run(root, &store, &["sync"]);
        }
        let report = run(root, &store, &["report", "--fleet"]);
        assert_eq!(report["total"]["tokens"], 100);
        assert_eq!(report["conflicts"], 1);
        assert_eq!(run(root, &store[..8], &["verify"])["tokens"], 100);
        // A later interval with a shared non-overlapping output range must
        // still contribute even when its primary field was quarantined above.
        let mut next = point(3, 230);
        if order[1] == "sparse" {
            next["payload"]["info"]["total_token_usage"]["total_tokens"] = Value::Null;
        }
        use std::io::Write;
        writeln!(
            fs::OpenOptions::new()
                .append(true)
                .open(root.join("session"))
                .unwrap(),
            "{next}"
        )
        .unwrap();
        run(root, &store, &["import", "--codex", "session"]);
        run(root, &store, &["sync"]);
        assert_eq!(run(root, &store[..8], &["verify"])["tokens"], 130);
    }
}

#[test]
fn dated_selection_excludes_undated_conflicts_and_deletions() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let undated = |id, n| row(id, START, n).replace(&format!(r#""timestamp":"{START}","#), "");
    fs::write(
        root.join("mixed"),
        undated("x", 80) + &undated("x", 90) + &undated("y", 10),
    )
    .unwrap();
    run(root, &[], &["import", "--claude", "mixed"]);
    let all = run(root, &[], &["explain"]);
    let id = all["sample"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["conflict"] == false)
        .unwrap()["event"]
        .as_str()
        .unwrap();
    run(
        root,
        &[],
        &[
            "correct",
            "--event",
            id,
            "--revision",
            "1",
            "--delete",
            "--apply",
        ],
    );
    let limited = run(root, &[], &["explain", "--since", "2026-03-01"]);
    assert_eq!(limited["conflicts"], 0);
    assert_eq!(limited["deleted"], 0);
    assert_eq!(limited["sample"], json!([]));
    let full = run(root, &[], &["report"]);
    assert_eq!(full["conflicts"], 1);
    assert_eq!(full["deleted"], 1);
    assert!(full.get("sample").is_none());
}

#[test]
fn wider_copy_at_join_reports_conflicting_coverage_without_replacing_credit() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    segment(root, "tail", &[point(2, 150), point(3, 180)]);
    segment(root, "copy", &[point(1, 100), point(3, 180)]);
    run(root, &[], &["import", "--codex", "tail"]);
    assert_eq!(
        run(root, &[], &["import", "--codex", "copy"])["conflicts"],
        1
    );
    let r = run(root, &[], &["report"]);
    assert_eq!(r["coverage"], "partial");
    assert_eq!(r["total"]["tokens"], 30);
}

#[test]
fn contiguous_copies_keep_coverage_in_every_file_order() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let totals = [100, 150, 180, 200, 215];
    // Enumerate the 4! permutations directly. The first two files can prove
    // one long interval before the shorter intermediate copies arrive.
    fs::create_dir(root.join("logs")).unwrap();
    let import = ["import", "--codex-root", "logs"];
    for choice in 0..24 {
        let mut remaining = vec![0, 1, 2, 3];
        let mut rest = choice;
        let profile = format!("p{choice}");
        let store = ["--profile", &profile];
        for i in 0..4 {
            let width = remaining.len();
            let j = remaining.remove(rest % width);
            rest /= width;
            segment(
                root,
                &format!("logs/{i}.jsonl"),
                &[
                    point(j as u8, totals[j]),
                    point((j + 1) as u8, totals[j + 1]),
                ],
            );
        }
        run(root, &store, &import);
        let report = run(root, &store, &["report"]);
        assert_eq!(report["total"]["tokens"], 115);
        assert_eq!(
            report["coverage"], "selected_inputs",
            "permutation {choice}"
        );
        assert_eq!(run(root, &store, &import)["rows"], 0);
        segment(root, "combined", &[point(0, 100), point(4, 215)]);
        let copy = run(root, &store, &["import", "--codex", "combined"]);
        assert_eq!(copy["conflicts"], 0);
        assert_eq!(copy["repeats"], 1);
    }
}

fn breakdown(second: u8, total: u64, output: u64) -> Value {
    let mut row = point(second, total);
    row["payload"]["info"]["total_token_usage"]["output_tokens"] = json!(output);
    row
}

#[test]
fn same_total_different_breakdown_is_a_conflict_in_both_orders() {
    for (a, b) in [(20, 30), (30, 20)] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        for (file, n) in [("original", a), ("same", a), ("changed", b)] {
            segment(root, file, &[breakdown(1, 100, n), breakdown(2, 180, 80)]);
            let result = run(root, &[], &["import", "--codex", file]);
            if file == "same" {
                assert_eq!(result["repeats"], 1);
            }
            if file == "changed" {
                assert_eq!(result["conflicts"], 1);
            }
        }
        let r = run(root, &[], &["report"]);
        assert_eq!(r["total"]["tokens"], 0);
        assert_eq!(r["conflicts"], 1);
        assert_eq!(r["coverage"], "partial");
        assert_eq!(run(root, &[], &["verify"])["conflicts"], 1);
    }
}

#[test]
fn combined_and_split_copies_flag_inconsistent_known_subtotals() {
    for split_first in [true, false] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let split = [
            breakdown(1, 100, 20),
            breakdown(2, 150, 60),
            breakdown(3, 180, 80),
        ];
        let combined = [breakdown(1, 100, 30), breakdown(3, 180, 80)];
        let (first, second) = if split_first {
            (&split[..], &combined[..])
        } else {
            (&combined[..], &split[..])
        };
        segment(root, "source", first);
        segment(root, "copy", second);
        run(root, &[], &["import", "--codex", "source"]);
        let copy = run(root, &[], &["import", "--codex", "copy"]);
        assert_eq!(copy["conflicts"], 1);
        let r = run(root, &[], &["report"]);
        assert_eq!(r["coverage"], "partial");
        assert_eq!(r["total"]["tokens"], 80);
    }
}

#[test]
fn changed_breakdown_at_the_shared_endpoint_preserves_the_next_baseline() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    segment(
        root,
        "first",
        &[breakdown(1, 100, 20), breakdown(2, 180, 80)],
    );
    run(root, &[], &["import", "--codex", "first"]);
    segment(
        root,
        "second",
        &[
            breakdown(1, 100, 20),
            breakdown(2, 180, 70),
            breakdown(3, 200, 90),
        ],
    );
    let summary = run(root, &[], &["import", "--codex", "second"]);
    assert_eq!(summary["conflicts"], 1);
    let report = run(root, &[], &["report"]);
    assert_eq!(report["total"]["tokens"], 20);
    assert_eq!(report["total"]["quantities"]["output_inclusive"], 10);
}

#[test]
fn split_copy_cannot_assign_more_reasoning_than_the_entire_interval() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let point = |second, total, output, reasoning| {
        let mut row = breakdown(second, total, output);
        row["payload"]["info"]["total_token_usage"]["reasoning_output_tokens"] = json!(reasoning);
        row
    };
    let start = point(1, 100, 20, 0);
    segment(root, "first", &[start.clone(), point(3, 180, 80, 10)]);
    run(root, &[], &["import", "--codex", "first"]);
    segment(root, "copy", &[start, point(2, 150, 60, 20)]);
    let summary = run(root, &[], &["import", "--codex", "copy"]);
    assert_eq!(summary["conflicts"], 1);
    assert_eq!(run(root, &[], &["report"])["coverage"], "partial");
}

#[path = "../common/codex.rs"]
mod fixture;

#[test]
fn first_response_needs_a_proven_root_and_matching_complete_counts() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let stamp = "2026-01-01T00:00:01Z";
    for case in [
        "root",
        "fork",
        "later",
        "child",
        "base",
        "partial",
        "different",
        "undated",
        "stale",
        "changed_header",
        "malformed_header",
        "malformed_header_time",
        "cache_write",
        "missing_last",
        "attached",
        "subagent",
        "no_session_id",
        "no_ordinal",
    ] {
        let [mut h, mut e] = fixture::first_turn(case, stamp);
        let info = &mut e["payload"]["info"];
        let mut prefix = String::new();
        match case {
            "root" => {}
            "fork" => {
                h["payload"]["forked_from_id"] = json!("parent");
                h["payload"]["forked_from_ordinal_exclusive"] = json!(0);
                h["payload"]["history_base"] =
                    json!({"thread_id":"parent","end_ordinal_exclusive":0});
            }
            "later" => h["ordinal"] = json!(1),
            "child" => h["payload"]["session_id"] = json!("other"),
            "base" => {
                h["payload"]["history_base"] =
                    json!({"thread_id":"older","end_ordinal_exclusive":1})
            }
            "partial" => {
                for field in ["total_token_usage", "last_token_usage"] {
                    info[field]["cached_input_tokens"] = Value::Null;
                }
            }
            "different" => info["last_token_usage"]["output_tokens"] = json!(5),
            "undated" => h["timestamp"] = Value::Null,
            "stale" => e["timestamp"] = json!("2026-01-01T00:00:00Z"),
            "attached" => h["payload"]["attached_thread"] = json!(true),
            "subagent" => h["payload"]["subagent_history_start_ordinal"] = json!(16),
            "no_session_id" => h["payload"]["session_id"] = Value::Null,
            "no_ordinal" => e["ordinal"] = Value::Null,
            "missing_last" => info["last_token_usage"] = Value::Null,
            "cache_write" => {
                for field in ["total_token_usage", "last_token_usage"] {
                    info[field]["cache_write_input_tokens"] = json!(10);
                }
            }
            "changed_header" => {
                prefix = format!("{h}\n");
                h["payload"]["history_base"] =
                    json!({"thread_id":"older","end_ordinal_exclusive":1});
            }
            "malformed_header" => {
                prefix = format!("{h}\n");
                h["payload"]["forked_from_id"] = json!("parent");
                h["payload"]["history_base"] = json!({});
            }
            "malformed_header_time" => {
                prefix = format!("{h}\n");
                h["timestamp"] = json!("not-a-timestamp");
            }
            _ => unreachable!(),
        }
        fs::write(root.join(case), format!("{prefix}{h}\n{e}\n")).unwrap();
        let import = run(root, &[], &["import", "--codex", case]);
        assert_eq!(import["accepted"], u64::from(case == "root"), "{case}");
    }
    assert_eq!(run(root, &[], &["verify"])["tokens"], 80);
}

#[test]
fn first_response_respects_the_start_of_the_account_window() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let [h, mut e] = fixture::first_turn("boundary", "2025-12-31T23:59:59Z");
    e["timestamp"] = json!("2026-01-01T00:00:01Z");
    fs::write(root.join("crossing"), format!("{h}\n{e}\n")).unwrap();
    let result = run(
        root,
        &[],
        &["import", "--codex", "crossing", "--since", "2026-01-01"],
    );
    assert_eq!(result["outside_window"], 1);
    assert_eq!(result["accepted"], 0);
}

#[test]
fn recovered_root_checks_the_breakdown_at_the_next_reservation() {
    for (first, second) in [("tail", "root"), ("root", "tail")] {
        for agreed in [false, true] {
            let tmp = tempdir().unwrap();
            let root = tmp.path();
            let [header, usage] = fixture::first_turn("shared", "2026-01-01T00:00:01Z");
            fs::write(root.join("root"), format!("{header}\n{usage}\n")).unwrap();
            let mut start = usage.clone();
            let mut end = usage;
            end["timestamp"] = json!("2026-01-01T00:00:02Z");
            let quantities = |row: &mut Value, input: u64, output: u64| {
                let snapshot = &mut row["payload"]["info"]["total_token_usage"];
                snapshot["input_tokens"] = json!(input);
                snapshot["output_tokens"] = json!(output);
                snapshot["total_tokens"] = json!(input + output);
            };
            if !agreed {
                quantities(&mut start, 75, 5);
            }
            quantities(&mut end, 75, 25);
            segment(root, "tail", &[start, end]);
            run(root, &[], &["import", "--codex", first]);
            let outcome = run(root, &[], &["import", "--codex", second]);
            let report = run(root, &[], &["report"]);
            let conflict = !agreed && first == "tail";
            assert_eq!(
                outcome["conflicts"],
                u64::from(conflict),
                "{first} {agreed}: {report}"
            );
            assert_eq!(
                report["coverage"],
                if agreed { "selected_inputs" } else { "partial" }
            );
            let amount = if conflict { 20 } else { 100 };
            assert_eq!(report["total"]["tokens"], amount);
            assert_eq!(
                report["total"]["quantities"]["output"],
                if conflict { 20 } else { 22 }
            );
            assert_eq!(run(root, &[], &["verify"])["tokens"], amount);
        }
    }
}

#[test]
fn subagent_prefix_cannot_establish_or_advance_its_own_usage() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let [mut header, inherited] = fixture::first_turn("child", "2026-01-01T00:00:01Z");
    header["payload"]["subagent_history_start_ordinal"] = json!(30);
    let mut baseline = point(2, 120);
    baseline["ordinal"] = json!(30);
    let mut own = point(3, 133);
    own["ordinal"] = json!(31);
    fs::write(
        root.join("child"),
        format!("{header}\n{inherited}\n{baseline}\n{own}\n"),
    )
    .unwrap();
    let summary = run(root, &[], &["import", "--codex", "child"]);
    assert_eq!(summary["ambiguous"], 1, "{summary}");
    assert_eq!(summary["baselines"], 1);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 13);
}

#[test]
fn invalid_second_header_cancels_the_pending_root() {
    for bad in [
        json!({"type":"session_meta","payload":{"forked_from_id":"parent"}}),
        json!({"type":"session_meta","timestamp":123,"payload":{"id":"shared"}}),
    ] {
        let tmp = tempdir().unwrap();
        let [h, e] = fixture::first_turn("shared", "2026-01-01T00:00:01Z");
        fs::write(tmp.path().join("source"), format!("{h}\n{bad}\n{e}\n")).unwrap();
        let summary = run(tmp.path(), &[], &["import", "--codex", "source"]);
        assert_eq!(summary["accepted"], 0, "{bad}: {summary}");
        assert_eq!(summary["baselines"], 1);
        assert_eq!(
            summary["invalid"].as_u64().unwrap() + summary["ambiguous"].as_u64().unwrap(),
            1
        );
    }
}

#[test]
fn pending_root_rejects_older_model_context() {
    let tmp = tempdir().unwrap();
    let [h, e] = fixture::first_turn("shared", "2026-01-01T00:00:02.500Z");
    let stale = json!({"type":"turn_context","timestamp":"2026-01-01T00:00:02.499Z","payload":{"model":"gpt-5"}});
    fs::write(tmp.path().join("session"), format!("{h}\n{stale}\n{e}\n")).unwrap();
    let summary = run(tmp.path(), &[], &["import", "--codex", "session"]);
    let report = run(tmp.path(), &[], &["report"]);
    assert_eq!(report["groups"][0]["model"], "unknown");
    assert_eq!(summary["ambiguous"], 1);
    assert_eq!(report["total"]["tokens"], 80);
}
