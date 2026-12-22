//! Synthetic cumulative snapshots, including files delivered out of order.
use super::*;
use std::{fmt::Write as _, io::Write as _};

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
                    point(u8::try_from(j).unwrap(), totals[j]),
                    point(u8::try_from(j + 1).unwrap(), totals[j + 1]),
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
pub(super) mod fixture;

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
                    json!({"thread_id":"older","end_ordinal_exclusive":1});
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
        assert_eq!(summary["baselines"], 0);
        assert_eq!(
            summary["invalid"].as_u64().unwrap() + summary["ambiguous"].as_u64().unwrap(),
            2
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

#[test]
fn incomplete_fork_never_recredits_parent_intervals() {
    let base = json!({"thread_id":"parent","end_ordinal_exclusive":30});
    for evidence in [
        json!({"history_base":base,"forked_from_ordinal_exclusive":30}),
        json!({"history_base":base}),
        json!({"forked_from_ordinal_exclusive":30}),
    ] {
        for order in [["parent", "child"], ["child", "parent"]] {
            let tmp = tempdir().unwrap();
            let root = tmp.path();
            let mut child = json!({"id":"child","history_mode":"paginated"});
            child
                .as_object_mut()
                .unwrap()
                .extend(evidence.as_object().unwrap().clone());
            let mut a = point(1, 80);
            let mut b = point(2, 100);
            a["ordinal"] = json!(16);
            b["ordinal"] = json!(17);
            for (name, ordinal, payload) in
                [("parent", 0, json!({"id":"parent"})), ("child", 30, child)]
            {
                let header = json!({"type":"session_meta","ordinal":ordinal,"payload":payload});
                fs::write(root.join(name), format!("{header}\n{a}\n{b}\n")).unwrap();
            }
            for name in order {
                run(root, &[], &["import", "--codex", name]);
            }
            let report = run(root, &[], &["report"]);
            assert_eq!(report["total"]["tokens"], 20, "{order:?} {evidence}");
            assert_eq!(report["coverage"], "partial");
            assert_eq!(run(root, &[], &["verify"])["tokens"], 20);
        }
    }
}

#[test]
fn recovered_prefix_compares_subtotals_even_when_unchanged_or_missing_later() {
    let stamp = "2026-01-01T00:00:01Z";
    for (field, value) in [
        ("cached_input_tokens", 21),
        ("reasoning_output_tokens", 4),
        ("cache_write_input_tokens", 1),
    ] {
        for order in [["tail", "root"], ["root", "tail"]] {
            for last in [Some(value), None] {
                let tmp = tempdir().unwrap();
                let root = tmp.path();
                let [h, e] = fixture::first_turn("shared", stamp);
                fs::write(root.join("root"), format!("{h}\n{e}\n")).unwrap();
                let mut start = e.clone();
                start["payload"]["info"]["total_token_usage"][field] = json!(value);
                let mut end = e;
                end["timestamp"] = json!("2026-01-01T00:00:02Z");
                let snapshot = &mut end["payload"]["info"]["total_token_usage"];
                snapshot["input_tokens"] = json!(75);
                snapshot["output_tokens"] = json!(25);
                snapshot["total_tokens"] = json!(100);
                snapshot[field] = json!(last);
                segment(root, "tail", &[start, end]);
                for name in order {
                    run(root, &[], &["import", "--codex", name]);
                }
                let report = run(root, &[], &["report"]);
                assert_eq!(report["coverage"], "partial", "{field} {order:?} {last:?}");
                let expected = if order[0] == "tail" { 20 } else { 100 };
                assert_eq!(
                    report["total"]["tokens"], expected,
                    "{field} {order:?} {last:?}"
                );
                assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
            }
        }
    }
}

#[test]
fn oversized_header_cancels_root_but_known_content_preserves_it() {
    let [h, e] = fixture::first_turn("shared", "2026-01-01T00:00:01Z");
    let pad = "x".repeat(1024 * 1024);
    for (prefix, expected) in [
        (
            r#"{"type":"response_item","payload":{"type":"message","text":""#,
            80,
        ),
        (
            r#"{"type":"session_meta","payload":{"id":"shared","forked_from_id":"parent","text":""#,
            0,
        ),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("session"),
            format!("{h}\n{prefix}{pad}\"}}}}\n{e}\n"),
        )
        .unwrap();
        let result = run(root, &[], &["import", "--codex", "session"]);
        assert_eq!(result["invalid"], u64::from(expected == 0));
        assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
    }
}

fn conflicting_copies(root: &Path) {
    let [header, e] = fixture::first_turn("shared", "2026-01-01T00:00:01Z");
    fs::write(root.join("root"), format!("{header}\n{e}\n")).unwrap();
    let mut start = e.clone();
    let counts = &mut start["payload"]["info"]["total_token_usage"];
    counts["cached_input_tokens"] = json!(21);
    counts["reasoning_output_tokens"] = json!(2);
    let mut end = e;
    end["timestamp"] = json!("2026-01-01T00:00:02Z");
    let counts = &mut end["payload"]["info"]["total_token_usage"];
    counts["input_tokens"] = json!(75);
    counts["output_tokens"] = json!(25);
    counts["cached_input_tokens"] = json!(25);
    counts["reasoning_output_tokens"] = json!(5);
    counts["total_tokens"] = json!(100);
    segment(root, "tail", &[start, end]);
}

#[test]
fn contradictory_subtotals_cannot_be_combined_across_import_windows() {
    for first in ["root", "tail"] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        conflicting_copies(root);
        run(root, &[], &["import", "--codex", first]);
        let second = if first == "root" { "tail" } else { "root" };
        run(
            root,
            &[],
            &["import", "--codex", second, "--since", "2026-01-01"],
        );
        let report = run(root, &[], &["report"]);
        let expected = if first == "root" { 80 } else { 20 };
        assert_eq!(report["total"]["tokens"], expected);
        assert_eq!(report["coverage"], "partial");
        assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
    }
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn hybrid_replicas_check_the_shared_subtotal_boundary_in_both_orders() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for order in [["root", "tail"], ["tail", "root"]] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        conflicting_copies(root);
        for machine in order {
            let store = [
                "--postgres-file",
                &uri,
                "--account",
                order[0],
                "--key-file",
                "key",
                "--installation",
                machine,
                "--history-dir",
                &format!("state-{machine}"),
                "--hybrid",
            ];
            run(root, &store, &["import", "--codex", machine]);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 0);
            let expected = if order[0] == "root" { 80 } else { 20 };
            let report = run(root, &store, &["report", "--fleet"]);
            assert_eq!(report["total"]["tokens"], expected);
            assert_eq!(report["conflicts"], u64::from(machine != order[0]));
            assert_eq!(run(root, &store[..8], &["verify"])["tokens"], expected);
        }
    }
}

#[test]
fn malformed_fork_declaration_does_not_reuse_a_previous_session() {
    for bad in [
        json!({"type":"session_meta","payload":{"forked_from_id":"parent"}}),
        json!({"type":"session_meta","payload":{"id":"shared","history_base":{}}}),
        json!({"type":"session_meta","timestamp":"invalid","payload":{"id":"shared","forked_from_ordinal_exclusive":30}}),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        segment(
            root,
            "session",
            &[point(1, 80), bad, point(2, 100), point(3, 115)],
        );
        run(root, &[], &["import", "--codex", "session"]);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 0);
    }
}

fn input_output(second: u8, input: u64, output: u64) -> Value {
    json!({"type":"event_msg",
        "timestamp":format!("2026-01-01T00:00:0{second}Z"),
        "payload":{"type":"token_count","info":{"total_token_usage":{
            "input_tokens":input,"output_tokens":output}}}})
}

#[test]
fn flat_or_separated_output_ranges_cannot_reuse_input() {
    for (first, second) in [("head", "tail"), ("tail", "head")] {
        for (gap, start) in [(0, 110), (0, 120), (0, 130), (5, 110), (5, 120), (5, 130)] {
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
                &[
                    input_output(3, start, 20 + gap),
                    input_output(4, start + 20, 30 + gap),
                ],
            );
            run(root, &[], &["import", "--codex", first]);
            run(
                root,
                &[],
                &["import", "--codex", second, "--since", "2026-01-01"],
            );
            let report = run(root, &[], &["report"]);
            let expected = if start == 110 { 30 } else { 60 };
            assert_eq!(
                report["total"]["tokens"], expected,
                "{first} first, gap {gap}, input {start}"
            );
            assert_eq!(report["conflicts"], u64::from(start == 110));
            assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
        }
    }
}

#[test]
fn flat_output_does_not_hide_the_intervening_input_increment() {
    let rows = [
        input_output(1, 100, 10),
        input_output(2, 120, 20),
        input_output(3, 130, 20),
        input_output(4, 140, 30),
    ];
    for independent in [false, true] {
        for order in [
            None,
            Some([2, 1, 0]),
            Some([0, 1, 2]),
            Some([2, 0, 1]),
            Some([0, 2, 1]),
            Some([1, 0, 2]),
            Some([1, 2, 0]),
        ] {
            let tmp = tempdir().unwrap();
            let root = tmp.path();
            if let Some(indices) = order {
                for i in indices {
                    let file = i.to_string();
                    segment(root, &file, &rows[i..=i + 1]);
                    let since = format!("2026-01-01T00:00:0{i}Z");
                    if independent {
                        run(root, &[], &["import", "--codex", &file, "--since", &since]);
                    } else {
                        run(root, &[], &["import", "--codex", &file]);
                    }
                }
            } else {
                segment(root, "all", &rows);
                run(root, &[], &["import", "--codex", "all"]);
            }
            let report = run(root, &[], &["report"]);
            assert_eq!(report["total"]["tokens"], 60, "{order:?}");
            assert_eq!(report["total"]["quantities"]["input_inclusive"], 40);
            assert_eq!(report["total"]["quantities"]["output_inclusive"], 20);
            assert_eq!(report["coverage"], "selected_inputs");
            assert_eq!(run(root, &[], &["verify"])["tokens"], 60);
        }
    }
}

#[test]
fn oversized_replacement_header_blocks_later_inherited_increments() {
    let payload = json!({"id":"child","forked_from_id":"parent","extra":"x".repeat(1024*1024)});
    for header in [
        format!(r#"{{"type":"session_meta","payload":{payload}}}"#),
        format!(r#"{{"type":"session_meta", "payload":{payload}}}"#),
        format!(r#"{{"payload":{payload},"type":"session_meta"}}"#),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        segment(root, "session", &[point(1, 80)]);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(root.join("session"))
            .unwrap();
        write!(file, "{header}").unwrap();
        run(root, &[], &["import", "--codex", "session"]);
        writeln!(file, "\n{}\n{}", point(2, 100), point(3, 115)).unwrap();
        run(root, &[], &["import", "--codex", "session"]);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 0);
    }
}

#[test]
fn covered_output_requires_covered_input_at_both_ends() {
    for (from, to, covered) in [
        ((90, 10), (105, 15), false),
        ((110, 15), (125, 20), false),
        ((100, 10), (105, 15), true),
        ((115, 15), (120, 20), true),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        segment(
            root,
            "reservation",
            &[input_output(1, 100, 10), input_output(4, 120, 20)],
        );
        segment(
            root,
            "subset",
            &[input_output(2, from.0, from.1), input_output(3, to.0, to.1)],
        );
        run(root, &[], &["import", "--codex", "reservation"]);
        let result = run(root, &[], &["import", "--codex", "subset"]);
        // A higher input at the terminal output with an older timestamp is
        // rejected at the file checkpoint before it reaches the ledger.
        let reason = if to.0 > 120 { "ambiguous" } else { "conflicts" };
        assert_eq!(result[reason], u64::from(!covered), "{from:?} {to:?}");
        assert_eq!(result["repeats"], u64::from(covered));
        let report = run(root, &[], &["report"]);
        assert_eq!(
            report["coverage"],
            if covered {
                "selected_inputs"
            } else {
                "partial"
            }
        );
        assert_eq!(report["total"]["tokens"], 30);
    }
}

#[test]
fn cache_and_reasoning_cannot_outgrow_their_parents_between_segments() {
    for (field, before, after, valid) in [
        ("cached_input_tokens", 50, 60, false),
        ("cached_input_tokens", 50, 55, true),
        ("reasoning_output_tokens", 5, 11, false),
        ("reasoning_output_tokens", 5, 10, true),
    ] {
        for mixed_basis in [false, true] {
            for order in [["tail", "head"], ["head", "tail"]] {
                let tmp = tempdir().unwrap();
                let root = tmp.path();
                let row = |second, input, output, subtotal| {
                    let mut r = input_output(second, input, output);
                    r["payload"]["info"]["total_token_usage"][field] = json!(subtotal);
                    if mixed_basis && second > 2 {
                        r["payload"]["info"]["total_token_usage"]["total_tokens"] =
                            json!(input + output);
                    }
                    r
                };
                let cache = field == "cached_input_tokens";
                let (input, start, end) = if cache { (125, 20, 30) } else { (120, 25, 25) };
                segment(
                    root,
                    "head",
                    &[
                        row(1, 100, if cache { 10 } else { 20 }, before),
                        row(2, 120, 20, before),
                    ],
                );
                segment(
                    root,
                    "tail",
                    &[row(3, input, start, after), row(4, input + 20, end, after)],
                );
                run(root, &[], &["import", "--codex", order[0]]);
                run(
                    root,
                    &[],
                    &["import", "--codex", order[1], "--since", "2026-01-01"],
                );
                let report = run(root, &[], &["report"]);
                assert_eq!(
                    report["coverage"],
                    if valid { "selected_inputs" } else { "partial" },
                    "{field} {order:?} mixed={mixed_basis}"
                );
                assert_eq!(
                    report["total"]["tokens"],
                    if cache { 30 } else { 20 } * if valid { 2 } else { 1 }
                );
            }
        }
    }
}
fn replay_evidence(root: &Path, tail_cache: u64) {
    let row = |second, input, output, cache: Option<u64>| {
        let mut r = input_output(second, input, output);
        let t = &mut r["payload"]["info"]["total_token_usage"];
        t["total_tokens"] = json!(input + output);
        t["cached_input_tokens"] = json!(cache);
        r
    };
    segment(root, "sparse", &[row(1, 0, 0, None), row(2, 70, 10, None)]);
    segment(
        root,
        "rich",
        &[row(1, 0, 0, None), row(2, 70, 10, Some(20))],
    );
    segment(
        root,
        "tail",
        &[row(2, 70, 10, Some(tail_cache)), row(3, 85, 15, Some(25))],
    );
}

#[test]
fn richer_replay_constrains_new_and_existing_neighbors_without_new_credit() {
    for cache in [21, 20] {
        for order in [
            ["sparse", "rich", "tail"],
            ["rich", "sparse", "tail"],
            ["sparse", "tail", "rich"],
            ["tail", "sparse", "rich"],
        ] {
            let tmp = tempdir().unwrap();
            let root = tmp.path();
            replay_evidence(root, cache);
            for (i, name) in order.into_iter().enumerate() {
                let since = format!("2025-12-0{}", i + 1);
                let result = run(root, &[], &["import", "--codex", name, "--since", &since]);
                if i == 1 && name != "tail" && order[0] != "tail" {
                    assert_eq!(result["repeats"], 1);
                    assert_eq!(run(root, &[], &["verify"])["tokens"], 80);
                }
            }
            let report = run(root, &[], &["report"]);
            let expected = if cache == 20 {
                100
            } else if order[2] == "tail" {
                80
            } else {
                20
            };
            assert_eq!(report["total"]["tokens"], expected, "{order:?} {cache}");
            assert_eq!(
                report["coverage"],
                if cache == 20 {
                    "selected_inputs"
                } else {
                    "partial"
                }
            );
            assert_eq!(run(root, &[], &["verify"])["tokens"], expected);
        }
    }
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn hybrid_preserves_enriched_retries_across_receipts_migration_and_retention() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    replay_evidence(root, 21);
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let store = [
        "--postgres-file",
        &uri,
        "--account",
        "enriched",
        "--key-file",
        "key",
        "--installation",
        "demo",
        "--hybrid",
    ];
    for (name, since) in [
        ("sparse", "2025-12-01"),
        ("rich", "2025-12-02"),
        ("sparse", "2025-12-03"),
    ] {
        run(root, &store, &["import", "--codex", name, "--since", since]);
    }
    let local = run(root, &store, &["verify"]);
    assert_eq!(local["pending"], 2);
    assert_eq!(local["tokens"], 80);
    let path = root.join("history/ledger.sqlite");
    let unacknowledged = fs::read(&path).unwrap();
    assert_eq!(
        run(root, &store, &["sync", "--batch-size", "1"])["acknowledged"],
        2
    );
    fs::write(path, unacknowledged).unwrap();
    assert_eq!(run(root, &store, &["sync"])["duplicate_receipts"], 2);
    let shared = run(root, &store[..8], &["verify"]);
    assert_eq!(shared["tokens"], 80);
    assert_eq!(shared["digest"], local["digest"]);
    let restored = [
        "--history-dir",
        "restored",
        "--key-file",
        "key",
        "--account",
        "enriched",
        "--installation",
        "restored",
    ];
    assert_eq!(
        run(
            root,
            &store,
            &[
                "migrate",
                "--history-dir",
                "restored",
                "--to",
                "sqlite",
                "--apply"
            ]
        )["matched"],
        true
    );
    assert_eq!(run(root, &restored, &["verify"])["tokens"], 80);
    let result = run(
        root,
        &restored,
        &["retention", "--before", "2026-01-02", "--apply"],
    );
    assert_eq!(result["discarded_revisions"], 2);
    run(
        root,
        &restored,
        &["import", "--codex", "tail", "--since", "2025-12-04"],
    );
    assert_eq!(run(root, &restored, &["verify"])["tokens"], 0);
    run(
        root,
        &store,
        &["import", "--codex", "tail", "--since", "2025-12-04"],
    );
    run(root, &store, &["sync"]);
    assert_eq!(run(root, &store[..8], &["verify"])["tokens"], 80);
    assert_eq!(run(root, &store, &["report", "--fleet"])["conflicts"], 1);
}

#[test]
fn complementary_retries_cannot_exceed_the_reported_total() {
    for output in [20, 10] {
        for order in [["input", "output"], ["output", "input"]] {
            let dir = tempdir().unwrap();
            let root = dir.path();
            for (i, side) in order.into_iter().enumerate() {
                let mut start = point(1, 0);
                start["payload"]["info"]["total_token_usage"]["output_tokens"] = Value::Null;
                let mut end = point(2, 80);
                let t = &mut end["payload"]["info"]["total_token_usage"];
                if side == "input" {
                    t["output_tokens"] = Value::Null;
                    t["input_tokens"] = json!(70);
                } else {
                    t["output_tokens"] = json!(output);
                }
                segment(root, side, &[start, end]);
                run(
                    root,
                    &[],
                    &[
                        "import",
                        "--codex",
                        side,
                        "--since",
                        &format!("2025-01-0{}", i + 1),
                    ],
                );
            }
            let v = run(root, &[], &["verify"]);
            assert_eq!(v["tokens"], if output == 20 { 0 } else { 80 }, "{order:?}");
            assert_eq!(v["conflicts"], u64::from(output == 20));
        }
    }
}

#[tokio::test]
async fn verification_rejects_cleared_enrichment_conflict() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let dir = tempdir().unwrap();
    let root = dir.path();
    replay_evidence(root, 21);
    for (i, name) in ["sparse", "tail", "rich"].into_iter().enumerate() {
        run(
            root,
            &[],
            &[
                "import",
                "--codex",
                name,
                "--since",
                &format!("2025-01-0{}", i + 1),
            ],
        );
    }
    assert_eq!(run(root, &[], &["verify"])["tokens"], 20);
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query("UPDATE aue_events SET conflicted=0 WHERE conflicted=1")
            .execute(&mut db)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    db.close().await.unwrap();
    assert!(!command(root, &[], &["verify"]).status.success());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn weak_suppression_keeps_the_receivers_stronger_boundary() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for retain in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        replay_evidence(root, 21);
        let sparse = replica(&uri, "a", "a");
        let rich = replica(&uri, "b", "b");
        let tail = replica(&uri, "c", "c");
        for (store, name) in [(&sparse, "sparse"), (&rich, "rich")] {
            run(root, store, &["import", "--codex", name]);
            run(root, store, &["sync"]);
        }
        assert_eq!(run(root, &sparse[..8], &["verify"])["tokens"], 80);
        if retain {
            run(
                root,
                &sparse,
                &["retention", "--before", "2026-01-02", "--apply"],
            );
        } else {
            let view = run(root, &sparse, &["explain"]);
            let id = view["sample"][0]["event"].as_str().unwrap();
            run(
                root,
                &sparse,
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
        }
        let path = root.join("a/ledger.sqlite");
        let before = fs::read(&path).unwrap();
        run(root, &sparse, &["sync"]);
        fs::write(path, before).unwrap();
        assert_eq!(run(root, &sparse, &["sync"])["duplicate_receipts"], 1);
        run(root, &tail, &["import", "--codex", "tail"]);
        run(root, &tail, &["sync"]);
        let verified = run(root, &sparse[..8], &["verify"]);
        assert_eq!(verified["tokens"], 0);
        assert_eq!(verified["conflicts"], 1);
    }
}

#[test]
fn merged_component_growth_is_bounded_even_when_other_component_is_missing() {
    for end in [100, 90] {
        for order in [["start", "end"], ["end", "start"]] {
            let dir = tempdir().unwrap();
            let root = dir.path();
            for (i, name) in order.into_iter().enumerate() {
                let mut a = point(1, 100);
                let mut b = point(2, 110);
                for r in [&mut a, &mut b] {
                    r["payload"]["info"]["total_token_usage"]["output_tokens"] = Value::Null;
                }
                if name == "start" {
                    a["payload"]["info"]["total_token_usage"]["input_tokens"] = json!(80);
                } else {
                    b["payload"]["info"]["total_token_usage"]["input_tokens"] = json!(end);
                }
                segment(root, name, &[a, b]);
                run(
                    root,
                    &[],
                    &[
                        "import",
                        "--codex",
                        name,
                        "--since",
                        &format!("2025-01-0{}", i + 1),
                    ],
                );
            }
            let verified = run(root, &[], &["verify"]);
            assert_eq!(verified["tokens"], if end == 100 { 0 } else { 10 });
            assert_eq!(verified["conflicts"], u64::from(end == 100));
        }
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn suppression_cannot_reserve_a_conflicting_tail_on_an_enriched_peer() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for (retain, existing) in [(false, false), (true, false), (false, true), (true, true)] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fixture(root);
        replay_evidence(root, 21);
        let tail = replica(&uri, "c", "c");
        for (machine, name) in [("a", "sparse"), ("b", "rich"), ("c", "tail")] {
            if existing && machine == "c" {
                // Both peers report identical inclusive deltas. Only the
                // later one supplies the contradictory starting count.
                let mut rows = fs::read_to_string(root.join("tail"))
                    .unwrap()
                    .lines()
                    .skip(1)
                    .map(|line| serde_json::from_str::<Value>(line).unwrap())
                    .collect::<Vec<_>>();
                rows[1]["payload"]["info"]["total_token_usage"]["cached_input_tokens"] =
                    Value::Null;
                segment(root, "tail", &rows);
                rows[0]["payload"]["info"]["total_token_usage"]["cached_input_tokens"] =
                    Value::Null;
                segment(root, "weak-tail", &rows);
                let peer = replica(&uri, "d", "d");
                run(root, &peer, &["import", "--codex", "weak-tail"]);
                run(root, &peer, &["sync"]);
            }
            let peer = replica(&uri, machine, machine);
            run(root, &peer, &["import", "--codex", name]);
            run(root, &peer, &["sync"]);
        }
        let before = run(root, &tail[..8], &["verify"]);
        assert_eq!(before["tokens"], 80);
        assert_eq!(before["conflicts"], 1);
        if retain {
            run(
                root,
                &tail,
                &["retention", "--before", "2026-01-02", "--apply"],
            );
        } else {
            let view = run(root, &tail, &["explain"]);
            let id = view["sample"][0]["event"].as_str().unwrap();
            run(
                root,
                &tail,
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
        }
        for _ in 0..2 {
            let result = command(root, &tail, &["sync"]);
            assert_eq!(run(root, &tail[..8], &["verify"]), before);
            assert!(!result.status.success());
            assert_eq!(run(root, &tail, &["verify"])["pending"], 1);
        }
    }
}

#[test]
fn sparse_subtotals_cannot_outgrow_total_or_move_the_baseline() {
    for field in ["cached_input_tokens", "reasoning_output_tokens"] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let row = |second, total, sub| {
            let mut r = point(second, total);
            let counts = &mut r["payload"]["info"]["total_token_usage"];
            counts["output_tokens"] = Value::Null;
            counts[field] = json!(sub);
            r
        };
        segment(root, "session", &[row(1, 100, 0), row(2, 110, 20)]);
        let result = run(root, &[], &["import", "--codex", "session"]);
        assert_eq!(result["accepted"], 0);
        assert_eq!(result["ambiguous"], 1);
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(root.join("session"))
            .unwrap();
        writeln!(file, "{}", row(3, 110, 10)).unwrap();
        let next = run(root, &[], &["import", "--codex", "session"]);
        assert_eq!(next["accepted"], 1);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 10);
    }
}

#[test]
fn materialized_subagent_keeps_only_child_usage_across_checkpoints_and_copies() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let rows = fixture::spawn("2026-01-01T00:00:01Z");
    let path = root.join("child");
    let mut body = String::new();
    for (i, r) in rows.iter().enumerate() {
        writeln!(body, "{r}").unwrap();
        fs::write(&path, &body).unwrap();
        let import = run(root, &[], &["import", "--codex", "child"]);
        assert_eq!(import["ambiguous"], 0, "row {i}: {import}");
        assert_eq!(import["accepted"], u64::from(i >= 5), "row {i}: {import}");
    }
    fs::copy(&path, root.join("copy")).unwrap();
    let second = run(root, &[], &["import", "--codex", "copy"]);
    assert_eq!(second["accepted"], 0);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 93);
    let report = run(root, &[], &["report"]);
    assert_eq!(report["coverage"], "selected_inputs", "{report}");
    assert_eq!(report["total"]["events"], 2);
}

#[test]
fn materialized_subagent_requires_consistent_lineage() {
    for case in [
        "wrong_parent",
        "wrong_session",
        "wrong_spawn",
        "wrong_embedded",
        "missing",
        "late",
        "attached",
        "base",
        "fork_end",
        "outside",
        "no_start",
        "no_parent",
        "changed_header",
    ] {
        let tmp = tempdir().unwrap();
        let mut rows = fixture::spawn("2026-01-01T00:00:01Z");
        match case {
            "wrong_parent" => rows[0]["payload"]["parent_thread_id"] = json!("other"),
            "wrong_session" => rows[0]["payload"]["session_id"] = json!("other"),
            "wrong_spawn" => {
                rows[0]["payload"]["source"]["subagent"]["thread_spawn"]["parent_thread_id"] =
                    json!("other");
            }
            "wrong_embedded" => rows[1]["payload"]["id"] = json!("other"),
            "missing" => {
                rows.remove(1);
            }
            "late" => rows[1]["ordinal"] = json!(2),
            "attached" => rows[0]["payload"]["attached_thread"] = json!(true),
            "base" => {
                rows[0]["payload"]["history_base"] =
                    json!({"thread_id":"parent","end_ordinal_exclusive":1});
            }
            "fork_end" => rows[0]["payload"]["forked_from_ordinal_exclusive"] = json!(2),
            "outside" => rows[0]["payload"]["subagent_history_start_ordinal"] = json!(1),
            "no_start" => rows[0]["payload"]["subagent_history_start_ordinal"] = Value::Null,
            "no_parent" => rows[0]["payload"]["parent_thread_id"] = Value::Null,
            _ => rows.insert(5, rows[1].clone()),
        }
        let mut file = fs::File::create(tmp.path().join("child")).unwrap();
        for row in &rows {
            writeln!(file, "{row}").unwrap();
        }
        let import = run(tmp.path(), &[], &["import", "--codex", "child"]);
        assert_eq!(import["accepted"], 0, "{case}: {import}");
        assert!(
            import["ambiguous"].as_u64().unwrap() > 0,
            "{case}: {import}"
        );
    }
}

#[test]
fn independent_thread_spawn_needs_parent_agreement_to_credit_first_response() {
    for (variant, total) in [
        ("matched", 93),
        ("missing", 13),
        ("unrelated", 13),
        ("missing_last", 13),
    ] {
        let root = tempdir().unwrap();
        let rows = fixture::spawn("2026-01-01T00:00:01Z");
        let mut header = rows[0].clone();
        let child = header["payload"].as_object_mut().unwrap();
        child.remove("subagent_history_start_ordinal");
        child.remove("forked_from_id");
        let mut first = rows[5].clone();
        match variant {
            "missing" => {
                child.remove("source");
            }
            "unrelated" => {
                child.insert("parent_thread_id".into(), json!("unrelated"));
            }
            "missing_last" => first["payload"]["info"]["last_token_usage"] = Value::Null,
            _ => {}
        }
        fs::write(
            root.path().join("child"),
            format!("{header}\n{first}\n{}\n", rows[6]),
        )
        .unwrap();
        run(root.path(), &[], &["import", "--codex", "child"]);
        assert_eq!(
            run(root.path(), &[], &["verify"])["tokens"],
            total,
            "{variant}"
        );
    }
}

#[path = "reconciliation.rs"]
mod reconciliation;

#[path = "append.rs"]
mod append;

#[test]
fn project_tasks_merge_agents_and_move_sessions_without_recrediting() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let aliases = ["--project", "PRIVATE-project", "--task", "PRIVATE-job"];
    run(root, &aliases, &["import", "--claude-root", "PRIVATE"]);
    segment(
        root,
        "session",
        &[point(1, 100), point(2, 150), point(3, 180)],
    );
    run(root, &aliases, &["import", "--codex", "session"]);
    let verify = run(root, &[], &["verify"]);
    let original = run(root, &[], &["report", "--workloads", "--daily"]);
    assert_eq!(original["total"]["tokens"], 1160);
    assert_eq!(original["work"][0]["usage"]["tokens"], 1160);
    assert_eq!(original["work"][0]["usage"]["events"], 3);
    assert_eq!(original["work"].as_array().unwrap().len(), 1);
    let explain = run(root, &[], &["explain"]);
    let session = explain["sample"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["agent"] == "codex")
        .unwrap()["session"]
        .as_str()
        .unwrap();
    let list = "projects=['PRIVATE-project']\ntasks=['PRIVATE-job','PRIVATE-review']\n";
    private(
        root,
        "work.toml",
        &format!("{list}[sessions.{session}]\nproject='PRIVATE-project'\ntask='PRIVATE-review'\n"),
    );
    let report = || {
        command(
            root,
            &[],
            &[
                "report",
                "--workloads",
                "--daily",
                "--work-map",
                "work.toml",
            ],
        )
    };
    let output = report();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains(session));
    let moved: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(moved["total"], original["total"]);
    assert_eq!(moved["work"][0]["usage"]["tokens"], 1080);
    assert_eq!(moved["work"][1]["usage"]["tokens"], 80);
    assert_eq!(moved["work"][1]["task"], 2);
    assert_eq!(moved["work_override_events"], 2);
    assert_eq!(moved["work_unmatched"], 0);
    assert_eq!(run(root, &[], &["verify"]), verify);
    assert_eq!(
        run(root, &[], &["report", "--workloads", "--daily"])["work"],
        original["work"]
    );
    let event = explain["sample"]
        .as_array()
        .unwrap()
        .iter()
        .find(|sample| sample["agent"] == "codex")
        .unwrap()["event"]
        .as_str()
        .unwrap();
    let missing = "0".repeat(64);
    let amended = format!(
        "{list}[sessions.{session}]\nproject='PRIVATE-project'\ntask='PRIVATE-review'\n[events.{event}]\nproject='PRIVATE-project'\ntask='PRIVATE-job'\n[events.{missing}]\nproject='PRIVATE-project'\ntask='PRIVATE-job'\n"
    );
    private(root, "work.toml", &amended);
    let amended: Value = serde_json::from_slice(&report().stdout).unwrap();
    assert_eq!(amended["work_unmatched"], 1);
    assert_eq!(amended["total"], original["total"]);
    // One override moves 30 or 50 tokens back, depending on keyed event order.
    assert!(matches!(
        amended["work"][1]["usage"]["tokens"].as_u64(),
        Some(30 | 50)
    ));
    fs::set_permissions(root.join("work.toml"), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!report().status.success());
    private(
        root,
        "work.toml",
        &format!("{list}[sessions.{session}]\nproject='PRIVATE-project'\ntask='typo'\n"),
    );
    assert!(!report().status.success());
}
