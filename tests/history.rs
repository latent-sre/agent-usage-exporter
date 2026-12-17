//! Process boundary tests. Only explicitly selected synthetic roots are read.
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output},
};
use tempfile::tempdir;

#[path = "history/codex.rs"]
mod codex;
#[path = "history/opencode.rs"]
mod opencode;

#[test]
fn fully_priced_output_cannot_establish_missing_input_or_cache() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    private(root, "rates", include_str!("../examples/prices.toml"));
    let fields = [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ];
    for missing in ["none", fields[0], fields[1], fields[2], "all"] {
        let mut usage = json!({"output_tokens":80});
        for key in fields {
            if key != missing && missing != "all" {
                usage[key] = json!(0);
            }
        }
        let row = json!({"type":"assistant","timestamp":START,"requestId":"r","message":{"id":"m","model":"demo","usage":usage}});
        fs::write(root.join("one"), format!("{row}\n")).unwrap();
        let scope = ["--account", missing];
        run(root, &scope, &["import", "--claude", "one"]);
        private(
            root,
            "bill",
            &format!(
                r#"version=1
account="{missing}"
scope="local"
currency="USD"
zone="UTC"
since="2026-03-08"
until="2026-03-09"
entries=[{{id="a",kind="charge",nano_usd=0}},{{id="b",kind="subscription",nano_usd=0}},{{id="c",kind="credit",nano_usd=0}}]
"#
            ),
        );
        let report = || {
            run(
                root,
                &scope,
                &[
                    "report",
                    "--since",
                    "2026-03-08",
                    "--until",
                    "2026-03-09",
                    "--prices",
                    "rates",
                    "--statement",
                    "bill",
                ],
            )
        };
        let r = report();
        assert_eq!(r["total"]["unpriced_tokens"], 0);
        assert_eq!(r["total"]["estimated_nano_usd"], 1000000);
        assert_eq!(
            r["total"]["incomplete_events"],
            u64::from(missing != "none")
        );
        assert_eq!(
            r["financial"]["estimate_minus_net_nano_usd"],
            if missing == "none" {
                json!(1000000)
            } else {
                Value::Null
            },
            "{missing}"
        );
        if missing == "none" {
            // A complete JSON value is still pending without the newline.
            // Exercise both a new zero-row pass and an existing cursor.
            let mut extra = row.clone();
            extra["requestId"] = json!("tail");
            extra["message"]["usage"]["output_tokens"] = json!(20);
            for file in ["one", "new"] {
                let mut source = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(root.join(file))
                    .unwrap();
                use std::io::Write;
                write!(source, "{extra}").unwrap();
                for _ in 0..2 {
                    assert_eq!(run(root, &scope, &["import", "--claude", file])["rows"], 0);
                    assert!(report()["financial"]["estimate_minus_net_nano_usd"].is_null());
                }
                writeln!(source).unwrap();
                assert_eq!(run(root, &scope, &["import", "--claude", file])["rows"], 1);
                assert_eq!(
                    report()["financial"]["estimate_minus_net_nano_usd"],
                    1250000
                );
            }
            // Neither order of competing dates can establish that the
            // request is safely outside the billed interval.
            for (n, first) in [None, Some("2026-04-01T00:00:00Z")].into_iter().enumerate() {
                let mut one = row.clone();
                one["requestId"] = json!(format!("dispute-{n}"));
                one["timestamp"] = json!(first);
                let mut two = one.clone();
                two["message"]["usage"]["output_tokens"] = json!(90);
                two["timestamp"] = Value::Null;
                let name = format!("uncertain-{n}");
                fs::write(root.join(&name), format!("{one}\n{two}\n")).unwrap();
                run(root, &scope, &["import", "--claude", &name]);
                let disputed = report();
                assert_eq!(disputed["total"]["tokens"], 100);
                assert_eq!(disputed["conflicts"], 0);
                assert_eq!(
                    disputed["financial"]["disputed_or_undated_suppressions"],
                    n + 1
                );
                assert!(disputed["financial"]["estimate_minus_net_nano_usd"].is_null());
            }
        }
    }
}

#[test]
fn statement_comparison_requires_a_reconciled_codex_prefix_in_its_period() {
    check_prefix(None);
}

#[test]
#[ignore = "requires a disposable PostgreSQL cluster"]
fn direct_statement_comparison_resumes_after_prefix_recovery() {
    check_prefix(Some(std::env::var("AUE_TEST_POSTGRES_FILE").unwrap()));
}

fn check_prefix(uri: Option<String>) {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut scope = vec!["--account", "lab"];
    if let Some(file) = uri.as_deref() {
        fixture(root);
        scope.extend([
            "--postgres-file",
            file,
            "--key-file",
            "key",
            "--installation",
            "one",
        ]);
    }
    private(
        root,
        "rates",
        r#"version=1
currency="USD"
[[rates]]
agent="codex"
model="gpt-5"
from=0
until=4102444800
nano_usd={input_inclusive=1,output_inclusive=2}
"#,
    );
    private(
        root,
        "bill",
        r#"version=1
account="lab"
scope="local"
currency="USD"
zone="UTC"
since="2026-03-08"
until="2026-03-09"
entries=[{id="a",kind="charge",nano_usd=0},{id="b",kind="subscription",nano_usd=0},{id="c",kind="credit",nano_usd=0}]
"#,
    );
    if uri.is_some() {
        let bill = fs::read_to_string(root.join("bill")).unwrap();
        private(root, "bill", &bill.replace("local", "shared"));
    }
    let report = || {
        run(
            root,
            &scope,
            &[
                "report",
                "--since",
                "2026-03-08",
                "--until",
                "2026-03-09",
                "--prices",
                "rates",
                "--statement",
                "bill",
            ],
        )
    };
    let snapshot = |amount: u32, hour: u32| json!({"timestamp":format!("2026-03-08T{hour:02}:00:00Z"),"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"input_tokens":amount,"output_tokens":amount,"total_tokens":amount*2}}}});
    let header = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"session\"}}\n{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5\"}}";
    fs::write(
        root.join("tail"),
        format!("{header}\n{}\n{}\n", snapshot(40, 7), snapshot(50, 8)),
    )
    .unwrap();
    run(root, &scope, &["import", "--codex", "tail"]);
    let r = report();
    assert_eq!(r["total"]["estimated_nano_usd"], 30);
    assert_eq!(r["financial"]["unresolved_baselines"], 1);
    assert_eq!(r["total"]["unpriced_tokens"], 0);
    assert!(r["financial"]["estimate_minus_net_nano_usd"].is_null());
    // An earlier copy proves the first 80 tokens. The explicit zero at
    // its start and the now-reserved nonzero baseline are both safe.
    fs::write(
        root.join("prefix"),
        format!("{header}\n{}\n{}\n", snapshot(0, 6), snapshot(40, 7)),
    )
    .unwrap();
    run(root, &scope, &["import", "--codex", "prefix"]);
    let full = report();
    assert_eq!(full["total"]["tokens"], 100);
    assert_eq!(full["financial"]["unresolved_baselines"], 0);
    assert_eq!(full["financial"]["estimate_minus_net_nano_usd"], 150);
    // A later delta can contain the entire selected day without its end
    // appearing in the ordinary date-filtered report.
    let mut prior = snapshot(0, 0);
    prior["timestamp"] = json!("2026-03-07T23:59:00Z");
    let mut after = snapshot(10, 0);
    after["timestamp"] = json!("2026-03-09T00:00:00Z");
    let other = header.replace("\"session\"", "\"spanning\"");
    fs::write(
        root.join("spanning"),
        format!("{other}\n{prior}\n{after}\n"),
    )
    .unwrap();
    run(root, &scope, &["import", "--codex", "spanning"]);
    let crossed = report();
    assert_eq!(crossed["total"]["tokens"], 100);
    assert_eq!(crossed["financial"]["uncertain_intervals"], 1);
    assert!(crossed["financial"]["estimate_minus_net_nano_usd"].is_null());
    // This next session began on the statement day. Its first nonzero
    // snapshot at midnight cannot date the beginning of that usage.
    let late_header =
        json!({"type":"session_meta","timestamp":"2026-03-08T23:58:00Z","payload":{"id":"later"}});
    let mut late = snapshot(9, 23);
    late["timestamp"] = json!("2026-03-09T00:00:00Z");
    fs::write(root.join("later"), format!("{late_header}\n{late}\n")).unwrap();
    run(root, &scope, &["import", "--codex", "later"]);
    let uncertain = report();
    assert_eq!(uncertain["total"]["tokens"], 100);
    assert_eq!(uncertain["financial"]["unresolved_baselines"], 1);
    assert!(uncertain["financial"]["estimate_minus_net_nano_usd"].is_null());
}

#[path = "history/statement.rs"]
mod statement;

fn command(root: &Path, store: &[&str], args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(root)
        .args(args)
        .args(store)
        .output()
        .unwrap();
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!bytes.windows(7).any(|s| s == b"PRIVATE"))
    }
    output
}
fn run(root: &Path, store: &[&str], args: &[&str]) -> Value {
    let output = command(root, store, args);
    assert!(
        output.status.success(),
        "{} failed: {}",
        args[0],
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}
fn row(id: &str, at: &str, output: u32) -> String {
    let data = json!({"timestamp":at,"type":"assistant","requestId":format!("PRIVATE-{id}"),
    "message":{"id":id,"model":"demo","content":[{"text":"PRIVATE"}],
    "usage":{"input_tokens":400,"cache_read_input_tokens":600,"output_tokens":output}}});
    format!("{data}\n")
}
const START: &str = "2026-03-08T06:00:00Z";
fn private(root: &Path, name: &str, contents: &str) {
    let path = root.join(name);
    fs::write(&path, contents).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}
fn fixture(root: &Path) {
    fs::create_dir_all(root.join("PRIVATE/subagents")).unwrap();
    for name in ["PRIVATE/request.jsonl", "PRIVATE/subagents/copy.jsonl"] {
        fs::write(root.join(name), row("R", START, 80)).unwrap()
    }
    fs::write(root.join("outside"), row("other", START, 990)).unwrap();
    symlink(root.join("outside"), root.join("PRIVATE/link.jsonl")).unwrap();
    let key = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    private(root, "key", &key);
}

fn replay(root: &Path, store: &[&str]) {
    let import = ["import", "--claude-root", "PRIVATE"];
    let a = run(root, store, &import);
    assert_eq!(a["files"], 2);
    assert_eq!(a["rows"].as_u64().unwrap() * 1080, 2160); // naïve per-file sum
    assert_eq!(a["accepted"], 1);
    assert_eq!(a["repeats"], 1);
    assert_eq!(run(root, store, &import)["rows"], 0);
    let before = run(root, store, &["explain"]);
    assert_eq!(before["total"]["events"], 1);
    assert_eq!(before["total"]["tokens"], 1080);
    let event = before["sample"][0]["event"].as_str().unwrap();
    let mut correct = vec![
        "correct",
        "--event",
        event,
        "--revision",
        "1",
        "--output",
        "90",
    ];
    let preview = run(root, store, &correct);
    assert_eq!(preview["applied"], false);
    assert_eq!(preview["before"]["output"], 80);
    assert_eq!(preview["after"]["output"], 90);
    assert_eq!(run(root, store, &["report"])["total"]["tokens"], 1080);
    correct.push("--apply");
    assert_eq!(run(root, store, &correct)["revision"], 2);
    assert!(!command(root, store, &correct).status.success());
    fs::write(root.join("delayed"), row("R", START, 80)).unwrap();
    assert_eq!(
        run(root, store, &["import", "--claude", "delayed"])["accepted"],
        0
    );
    let after = run(
        root,
        store,
        &[
            "report",
            "--daily",
            "--zone",
            "America/Chicago",
            "--since",
            "2026-03-08",
            "--until",
            "2026-03-09",
        ],
    );
    assert_eq!(after["groups"][0]["date"], "2026-03-08");
    assert_eq!(after["total"]["tokens"], 1090);
    assert_eq!(after["total"]["quantities"]["cache_read"], 600);
}
#[test]
fn sqlite_replay_and_local_privacy() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let scan = run(root, &[], &["scan", "--claude-root", "PRIVATE"]);
    assert_eq!(scan["rows"], 2);
    assert!(!root.join("history").exists());
    replay(root, &[]);
    let b = run(root, &["--profile", "second"], &["report"]);
    assert_eq!(b["attribution"], "unknown");
    assert_eq!(b["total"]["tokens"], 0);
    let bytes = fs::read(root.join("history/ledger.sqlite")).unwrap();
    assert!(!bytes.windows(7).any(|s| s == b"PRIVATE"));
    assert!(!root.join("state").exists());
}
#[test]
fn late_lines_conflict_and_half_open_dst_day() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let rows = [
        row("a", START, 80),
        row("b", "2026-03-09T04:59:59Z", 90),
        row("c", "2026-03-09T05:00:00Z", 100),
    ]
    .concat();
    fs::write(root.join("a"), rows.trim_end()).unwrap();
    let import = ["import", "--claude", "a"];
    assert_eq!(run(root, &[], &import)["accepted"], 2);
    fs::write(root.join("a"), &rows).unwrap();
    assert_eq!(run(root, &[], &import)["accepted"], 1);
    let csv = command(
        root,
        &[],
        &[
            "report",
            "--daily",
            "--format",
            "csv",
            "--zone",
            "America/Chicago",
            "--since",
            "2026-03-08",
            "--until",
            "2026-03-09",
        ],
    );
    assert_eq!(
        String::from_utf8(csv.stdout).unwrap(),
        "date,agent,model,events,tokens\n2026-03-08,claude,demo,2,2170\n"
    );
    fs::write(root.join("a"), rows + &row("a", START, 99)).unwrap();
    assert_eq!(run(root, &[], &import)["conflicts"], 1);
    let report = run(root, &[], &["report"]);
    assert_eq!(report["conflicts"], 1);
    assert_eq!(report["total"]["tokens"], 2190);
    assert!(
        !command(root, &[], &["report", "--zone", "PRIVATE"])
            .status
            .success()
    );
}
#[test]
fn codex_archives_and_inheritance() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let token = |n| {
        json!({"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{
        "input_tokens":n*1000,"output_tokens":n*80,"cached_input_tokens":n*600,"reasoning_output_tokens":n*30,"total_tokens":n*1080}}}})
    };
    let original = json!({"type":"session_meta","payload":{"id":"PRIVATE-original"}});
    let child = json!({"type":"session_meta","payload":{"id":"PRIVATE-fork","forked_from_id":"PRIVATE-original"}});
    for (name, session) in [
        ("sessions", original.clone()),
        ("archive", original),
        ("fork", child),
    ] {
        let dir = root.join(name);
        fs::create_dir(&dir).unwrap();
        fs::write(
            dir.join("PRIVATE.jsonl"),
            format!("{session}\n{}\n{}\n", token(0), token(1)),
        )
        .unwrap();
    }
    let a = run(
        root,
        &[],
        &[
            "import",
            "--codex-root",
            "sessions",
            "--codex-root",
            "archive",
            "--codex-root",
            "fork",
        ],
    );
    assert_eq!(a["accepted"], 1);
    assert_eq!(a["ambiguous"], 2); // two inherited rows
    assert_eq!(a["baselines"], 2);
    let r = run(root, &[], &["report"]);
    assert_eq!(r["total"]["tokens"], 1080);
    assert_eq!(r["total"]["quantities"]["output"], 50);
    assert_eq!(r["unknown_time"], 1);
    assert_eq!(run(root, &[], &["report", "--today"])["total"]["tokens"], 0);
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn postgres_and_hybrid_replay_recovery() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for hybrid in [false, true] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        let mut store = vec![
            "--postgres-file",
            &uri,
            "--account",
            "one",
            "--key-file",
            "key",
            "--installation",
            "a",
        ];
        if hybrid {
            store.push("--hybrid")
        }
        replay(root, &store);
        let mut remote = store.clone();
        if hybrid {
            remote.pop();
            assert_eq!(run(root, &store, &["report"])["pending"], 2);
            let mut offline = store.clone();
            offline[1] = "missing";
            assert!(!command(root, &offline, &["sync"]).status.success());
            assert_eq!(run(root, &offline, &["report"])["pending"], 2);
            let local = root.join("history/ledger.sqlite");
            let before = fs::read(&local).unwrap();
            assert_eq!(
                run(root, &store, &["sync", "--batch-size", "1"])["acknowledged"],
                2
            );
            fs::write(&local, &before).unwrap(); // remote commit survived, local ack lost
            assert_eq!(run(root, &store, &["sync"])["duplicate_receipts"], 2);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 0);
        } else {
            assert!(!root.join("history").exists())
        }
        let mut second = remote.clone();
        second[7] = "b";
        run(root, &second, &["import", "--claude", "delayed"]);
        let shared = run(root, &remote, &["explain"]);
        assert_eq!(shared["total"]["tokens"], 1090);
        let mut another = remote.clone();
        another[3] = "two";
        run(root, &another, &["import", "--claude", "delayed"]);
        assert_eq!(run(root, &another, &["report"])["total"]["tokens"], 1080);
        let id = shared["sample"][0]["event"].as_str().unwrap();
        run(
            root,
            &store,
            &[
                "correct",
                "--event",
                id,
                "--revision",
                "2",
                "--delete",
                "--apply",
            ],
        );
        if hybrid {
            run(root, &store, &["sync"]);
        }
        fs::write(root.join("returning"), row("R", START, 120)).unwrap();
        run(root, &second, &["import", "--claude", "returning"]);
        let r = run(root, &remote, &["report"]);
        assert_eq!(r["deleted"], 1);
        assert_eq!(r["total"]["tokens"], 0);
        assert_eq!(run(root, &another, &["report"])["total"]["tokens"], 1080);
    }
}

#[test]
fn codex_history_counts_earlier_segments_in_both_file_orders() {
    for reverse in [false, true] {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("logs")).unwrap();
        let header = json!({"type":"session_meta","payload":{"id":"shared"}});
        let point = |minute, n| json!({"type":"event_msg","timestamp":format!("2026-01-01T00:0{minute}:00Z"),"payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":n,"output_tokens":n}}}});
        for (i, (a, b)) in [(100, 150), (150, 180)].into_iter().enumerate() {
            let name = if reverse { 1 - i } else { i };
            fs::write(
                root.join(format!("logs/{name}.jsonl")),
                format!("{header}\n{}\n{}\n", point(i, a), point(i + 1, b)),
            )
            .unwrap();
        }
        let import = ["import", "--codex-root", "logs"];
        run(root, &[], &import);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 80);
        assert_eq!(run(root, &[], &import)["rows"], 0);
        fs::write(
            root.join("logs/extension.jsonl"),
            format!("{header}\n{}\n{}\n", point(0, 100), point(3, 220)),
        )
        .unwrap();
        run(root, &[], &import);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 120);
    }
}

#[test]
fn codex_copy_missing_an_intermediate_snapshot_is_not_a_second_interval() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let header = json!({"type":"session_meta","payload":{"id":"PRIVATE"}});
    let token = |n| json!({"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n,"total_tokens":n}}}});
    for (file, end) in [("original", 200), ("copy", 280)] {
        fs::write(
            root.join(file),
            format!("{header}\n{}\n{}\n", token(120), token(end)),
        )
        .unwrap();
        run(root, &[], &["import", "--codex", file]);
    }
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], 160);
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn replicas_cannot_add_overlapping_codex_intervals() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    // Fixed correlation key makes the wider interval sort before the credited one.
    private(root, "key", &"04".repeat(32));
    let header = json!({"type":"session_meta","payload":{"id":"PRIVATE"}});
    let token = |n| json!({"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n,"total_tokens":n}}}});
    let mut args = vec![
        "--postgres-file",
        &uri,
        "--account",
        "overlap",
        "--key-file",
        "key",
        "--hybrid",
        "--installation",
        "a",
        "--history-dir",
        "a",
    ];
    for (machine, end) in [("a", 200), ("b", 280)] {
        args[8] = machine;
        args[10] = machine;
        fs::write(
            root.join("source"),
            format!("{header}\n{}\n{}\n", token(120), token(end)),
        )
        .unwrap();
        run(root, &args, &["import", "--codex", "source"]);
        run(root, &args, &["sync"]);
    }
    let report = run(root, &args, &["report", "--fleet"]);
    assert_eq!(report["total"]["tokens"], 80);
    assert_eq!(report["conflicts"], 1);
    args[10] = "restored";
    for to in ["sqlite", "sqlite", "postgres"] {
        let migrated = run(root, &args, &["migrate", "--to", to, "--apply"]);
        assert_eq!(migrated["matched"], true);
        assert_eq!(migrated["destination"]["tokens"], 80);
        assert_eq!(migrated["destination"]["conflicts"], 1);
    }
    // A new copy with an unseen endpoint inside the restored interval
    // must still be quarantined after the migration and its retry.
    fs::write(
        root.join("later"),
        format!("{header}\n{}\n{}\n", token(120), token(160)),
    )
    .unwrap();
    assert_eq!(
        run(root, &args, &["import", "--codex", "later"])["conflicts"],
        1
    );
    assert_eq!(run(root, &args, &["report"])["total"]["tokens"], 80);

    // A divergent destination must retain its original events and pending work.
    args[10] = "divergent";
    fs::write(root.join("extra"), row("extra", START, 50)).unwrap();
    run(root, &args, &["import", "--claude", "extra"]);
    let before = run(root, &args, &["verify"]);
    assert!(
        !command(root, &args, &["migrate", "--to", "sqlite", "--apply"])
            .status
            .success()
    );
    assert_eq!(run(root, &args, &["verify"]), before);
}

#[test]
fn full_outbox_rolls_back_the_batch_and_checkpoint() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let args = [
        "--postgres-file",
        "offline",
        "--account",
        "one",
        "--key-file",
        "key",
        "--installation",
        "a",
        "--hybrid",
    ];
    fs::write(root.join("two"), row("R", START, 80) + &row("S", START, 90)).unwrap();
    assert!(
        !command(
            root,
            &args,
            &["import", "--claude", "two", "--max-pending", "1"]
        )
        .status
        .success()
    );
    assert_eq!(run(root, &args, &["report"])["pending"], 0);
    assert_eq!(
        run(root, &args, &["import", "--claude", "two"])["accepted"],
        2
    );
    assert_eq!(run(root, &args, &["report"])["pending"], 2);
}

#[tokio::test]
async fn scratch_restore_and_corruption_detection() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    replay(root, &[]);
    let check = run(root, &[], &["verify"]);
    assert_eq!(check["tokens"], 1090);
    assert_eq!(check["revisions"], 2);
    assert_eq!(check, run(root, &[], &["backup", "--to", "copy"]));
    assert!(
        !command(root, &[], &["backup", "--to", "copy"])
            .status
            .success()
    );
    assert_eq!(
        check,
        run(
            root,
            &["--history-dir", "copy"],
            &["restore", "--to", "scratch"]
        )
    );
    let scratch = ["--history-dir", "scratch"];
    assert_eq!(
        run(root, &scratch, &["import", "--claude-root", "PRIVATE"])["rows"],
        0
    );
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("scratch/ledger.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE aue_events SET payload='PRIVATE'")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(!command(root, &scratch, &["verify"]).status.success());
    sqlx::query("UPDATE aue_schema SET version=777")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(
        !command(root, &scratch, &["import", "--claude", "outside"])
            .status
            .success()
    );
    let version: i64 = sqlx::query_scalar("SELECT version FROM aue_schema")
        .fetch_one(&mut db)
        .await
        .unwrap();
    assert_eq!(version, 777);
    assert_eq!(run(root, &[], &["verify"]), check);
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn scoped_bidirectional_migration_and_pending_replay() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let mut store = vec![
        "--postgres-file",
        &uri,
        "--account",
        "one",
        "--key-file",
        "key",
        "--installation",
        "a",
        "--hybrid",
    ];
    replay(root, &store);
    let preview = run(root, &store, &["migrate", "--to", "postgres"]);
    assert_eq!(preview["source"]["pending"], 2);
    assert_eq!(preview["applied"], false);
    let first = run(root, &store, &["migrate", "--to", "postgres", "--apply"]);
    assert_eq!(first["matched"], true);
    assert_eq!(
        run(root, &store, &["migrate", "--to", "postgres", "--apply"])["matched"],
        true
    );
    assert_eq!(run(root, &store, &["sync"])["acknowledged"], 2);
    store.pop();
    store[3] = "another";
    run(root, &store, &["import", "--claude", "outside"]);
    store[3] = "one";
    let back = run(
        root,
        &store,
        &[
            "migrate",
            "--to",
            "sqlite",
            "--apply",
            "--history-dir",
            "empty",
        ],
    );
    assert_eq!(back["matched"], true);
    assert_eq!(back["destination"]["tokens"], 1090);
    assert_eq!(back["destination"]["events"], 1);
    assert_eq!(back["destination"]["digest"], preview["source"]["digest"]);

    // Resume the installation that already has receipts 1 and 2 in PostgreSQL.
    store.extend(["--hybrid", "--history-dir", "empty"]);
    run(root, &store, &["import", "--claude", "outside"]);
    assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
    assert_eq!(run(root, &store, &["sync"])["acknowledged"], 0);
    assert_eq!(
        run(root, &store, &["report", "--fleet"])["total"]["tokens"],
        3080
    );

    // Another installation adds aliases to the same usage. Accept its
    // delivery receipt without replacing the first installation's evidence.
    store[7] = "b";
    store[10] = "replica";
    run(
        root,
        &store,
        &[
            "import",
            "--claude",
            "outside",
            "--project",
            "changed",
            "--task",
            "new",
        ],
    );
    assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
    let fleet = run(root, &store, &["report", "--fleet"]);
    assert_eq!(fleet["conflicts"], 0);
    assert_eq!(fleet["total"]["tokens"], 3080);
}

#[test]
fn retention_holds_pending_and_suppresses_copies_only_in_scope() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let local = ["--key-file", "key", "--account", "one"];
    let import = [
        "import",
        "--claude",
        "PRIVATE/request.jsonl",
        "--project",
        "alias",
    ];
    run(root, &local, &import);
    run(
        root,
        &local,
        &["import", "--claude", "outside", "--project", "other"],
    );
    let mut action = vec!["retention", "--before", "2026-03-09", "--project", "alias"];
    assert_eq!(run(root, &local, &action)["eligible"], 1);
    assert_eq!(run(root, &local, &["verify"])["events"], 2);
    action.push("--apply");
    assert_eq!(run(root, &local, &action)["discarded_revisions"], 1);
    run(
        root,
        &local,
        &["import", "--claude", "PRIVATE/subagents/copy.jsonl"],
    );
    let r = run(root, &local, &["verify"]);
    assert_eq!(r["deletions"], 1);
    assert_eq!(r["revisions"], 2);
    assert_eq!(r["tokens"], 1990);
    let args = [
        "--postgres-file",
        "offline",
        "--key-file",
        "key",
        "--account",
        "two",
        "--hybrid",
        "--installation",
        "a",
    ];
    run(root, &args, &import);
    assert_eq!(run(root, &args, &action)["held_pending"], 1);
    assert_eq!(run(root, &args, &["report"])["total"]["tokens"], 1080);
}

#[test]
fn offline_rates_are_effective_dated_and_separate_from_usage() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let rates = include_str!("../examples/prices.toml");
    private(root, "prices", rates);
    fs::write(
        root.join("R"),
        row("R", START, 80) + &row("S", START, 10).replace("demo", "PRIVATE"),
    )
    .unwrap();
    run(root, &[], &["import", "--claude", "R"]);
    let report = || run(root, &[], &["report", "--prices", "prices"]);
    let original = report();
    assert_eq!(original["total"]["tokens"], 2090);
    assert_eq!(original["total"]["estimated_nano_usd"], 2150000);
    assert_eq!(original["total"]["unpriced_tokens"], 1010);
    let revised = rates
        .replace("version = 1", "version = 2")
        .replace("output = 12500", "output = 0");
    private(root, "prices", &revised);
    assert_eq!(report()["total"]["estimated_nano_usd"], 1150000);
    private(root, "prices", &rates.replace("4102444800", "1772949600"));
    assert_eq!(report()["total"]["estimated_nano_usd"], Value::Null);
    assert_eq!(report()["total"]["unpriced_tokens"], 2090);
    let duplicate = format!(
        "{rates}\n[[rates]]{}",
        rates.split_once("[[rates]]").unwrap().1
    );
    private(root, "prices", &duplicate);
    assert!(
        !command(root, &[], &["report", "--prices", "prices"])
            .status
            .success()
    );
    assert_eq!(run(root, &[], &["verify"])["tokens"], 2090);
}

#[test]
fn demo_uses_disposable_sources_and_remains_replayable() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let first = run(root, &[], &["demo"]);
    assert_eq!(first["kept"], false);
    assert_eq!(first["tokens"], 30 * 1080 + 1080 + 31);
    assert_eq!(first["events"], 32);
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    let keep = ["demo", "--directory", "lab"];
    let kept = run(root, &[], &keep);
    assert_eq!(kept["deliveries"][1]["acknowledged"], 32);
    assert!(!command(root, &[], &keep).status.success());
    let lab = root.join("lab");
    let opts = ["--key-file", "demo.key", "--account", "demo"];
    assert!(command(&lab, &[], &["doctor"]).status.success());
    let report = run(
        &lab,
        &opts,
        &["report", "--daily", "--prices", "prices.toml"],
    );
    assert_eq!(report["total"]["estimated_nano_usd"], 64500000);
    assert_eq!(report["total"]["unpriced_tokens"], 1111);
    assert_eq!(report["total"]["events"], 32);
    assert_eq!(report["groups"].as_array().unwrap().len(), 32);
}

#[test]
fn paginated_forks_require_consistent_parent_cutoffs_and_child_ordinals() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for (parent, expected) in [("parent", 80), ("other", 0)] {
        let meta = json!({"type":"session_meta","ordinal":41,"payload":{"id":"child","history_mode":"paginated",
            "forked_from_id":"parent","forked_from_ordinal_exclusive":41,
            "history_base":{"thread_id":parent,"end_ordinal_exclusive":41,"end_byte_offset":200}}});
        let token = |ord, n| json!({"type":"event_msg","ordinal":ord,"payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n,"total_tokens":n}}}});
        let content = format!(
            "{meta}\n{}\n{}\n{}\n{}\n",
            token(1, 10),
            token(42, 120),
            token(43, 200),
            token(2, 300)
        );
        fs::write(root.join("child"), content).unwrap();
        let store = ["--profile", parent];
        run(root, &store, &["import", "--codex", "child"]);
        let report = run(root, &store, &["explain"]);
        assert_eq!(report["total"]["tokens"], expected);
        if expected > 0 {
            assert_eq!(report["sample"][0]["workload"], "fork")
        }
    }
}

#[test]
fn explicit_payer_switch_never_assigns_undated_or_straddling_usage() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let boundary = "2026-03-09T00:00:00Z";
    let undated = row("u", START, 1).replace(&format!(r#""timestamp":"{START}","#), "");
    fs::write(
        root.join("mixed"),
        row("a", START, 80) + &row("b", boundary, 90) + &undated,
    )
    .unwrap();
    let before = run(
        root,
        &["--account", "old"],
        &["import", "--claude", "mixed", "--until", boundary],
    );
    let after = run(
        root,
        &["--account", "new"],
        &["import", "--claude", "mixed", "--since", boundary],
    );
    assert_eq!(before["outside_window"], 2);
    assert_eq!(after["outside_window"], 2);
    assert_eq!(
        run(root, &["--account", "old"], &["report"])["total"]["tokens"],
        1080
    );
    assert_eq!(
        run(root, &["--account", "new"], &["report"])["total"]["tokens"],
        1090
    );
    let token = |t, n| json!({"timestamp":t,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n}}}});
    fs::write(
        root.join("rollout"),
        format!(
            "{}\n{}\n{}\n{}\n",
            json!({"type":"session_meta","payload":{"id":"a"}}),
            token(START, 100),
            token(boundary, 200),
            token("2026-03-09T00:00:10Z", 230)
        ),
    )
    .unwrap();
    let delta = run(
        root,
        &["--account", "new"],
        &["import", "--codex", "rollout", "--since", boundary],
    );
    assert_eq!(delta["outside_window"], 1);
    assert_eq!(
        run(root, &["--account", "new"], &["report"])["total"]["tokens"],
        1120
    );
}

#[test]
fn outbox_limit_survives_multiple_commits_and_failed_batch_restart() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let args = [
        "--postgres-file",
        "offline",
        "--account",
        "demo",
        "--key-file",
        "key",
        "--installation",
        "a",
        "--hybrid",
    ];
    let rows = (0..514)
        .map(|i| row(&i.to_string(), START, 80))
        .collect::<String>();
    fs::write(root.join("many"), rows).unwrap();
    let import = ["import", "--claude", "many", "--max-pending", "513"];
    for _ in 0..2 {
        assert!(!command(root, &args, &import).status.success());
        assert_eq!(run(root, &args, &["report"])["pending"], 512);
    }
    assert_eq!(
        run(
            root,
            &args,
            &["import", "--claude", "many", "--max-pending", "514"]
        )["accepted"],
        2
    );
    let report = run(root, &args, &["report"]);
    assert_eq!(report["pending"], 514);
    assert_eq!(report["total"]["tokens"], 514 * 1080);
}

#[test]
fn explain_accounts_for_every_row_without_retaining_input() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let rows = [
        "PRIVATE\n".to_owned(),
        format!("{}\n", "X".repeat(1048577)),
        row("R", START, 80),
        row("R", START, 80),
        row("R", START, 81),
        row("S", "2025-01-01T00:00:00Z", 90),
        row("bad", START, 3).replace("requestId", "missing"),
        "{\"type\":\"user\"}\n".into(),
    ]
    .concat();
    fs::write(root.join("source"), rows).unwrap();
    let import = ["import", "--claude", "source", "--since", "2026-01-01"];
    assert_eq!(run(root, &[], &import)["rows"], 8);
    assert_eq!(run(root, &[], &import)["rows"], 0);
    let r = run(root, &[], &["explain"]);
    let reasons = &r["lifetime_reconciliation"]["rows"];
    assert_eq!(r["coverage"], "partial");
    assert_eq!(r["total"]["tokens"], 0);
    assert_eq!(r["conflicts"], 1);
    for name in [
        "invalid_schema",
        "oversize",
        "ambiguous_identity_or_total",
        "outside_attribution_window",
        "duplicate_or_superseded",
        "conflicting_evidence",
        "non_usage",
        "accepted",
    ] {
        assert_eq!(reasons[name], 1, "{name}");
    }
    assert_eq!(
        r["lifetime_reconciliation"]["legacy_rows_without_detail"],
        0
    );
}

#[test]
fn repeated_codex_snapshot_establishes_an_attribution_boundary() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let boundary = "2026-03-09T00:00:00Z";
    let token = |t, n| json!({"timestamp":t,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n}}}});
    let file = root.join("rollout");
    let mut rows = format!(
        "{}\n{}\n{}\n",
        json!({"type":"session_meta","payload":{"id":"a"}}),
        token("2026-03-08T23:59:00Z", 100),
        token(boundary, 100)
    );
    fs::write(&file, &rows).unwrap();
    let import = ["import", "--codex", "rollout", "--since", boundary];
    assert_eq!(run(root, &[], &import)["accepted"], 0);
    // Resume the checkpoint and encounter an older copy of the same total.
    rows.push_str(&format!(
        "{}\n{}\n",
        token("2026-03-08T23:59:30Z", 100),
        token("2026-03-09T00:01:00Z", 180)
    ));
    fs::write(&file, rows).unwrap();
    assert_eq!(run(root, &[], &import)["outside_window"], 0);
    assert_eq!(run(root, &[], &import)["rows"], 0);
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], 80);
}

async fn damaged_projection(statement: &'static str) {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("source"), row("a", START, 80)).unwrap();
    run(root, &[], &["import", "--claude", "source"]);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 1080);
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    assert_eq!(
        sqlx::query(statement)
            .execute(&mut db)
            .await
            .unwrap()
            .rows_affected(),
        1
    );
    db.close().await.unwrap();
    assert!(!command(root, &[], &["verify"]).status.success());
    assert!(
        !command(root, &[], &["backup", "--to", "copy"])
            .status
            .success()
    );
    assert!(!root.join("copy/ledger.sqlite").exists());
}

#[tokio::test]
async fn rejects_projection_without_a_revision() {
    damaged_projection("DELETE FROM aue_revisions").await;
}

#[tokio::test]
async fn rejects_projection_timestamp_drift() {
    damaged_projection("UPDATE aue_events SET happened=happened+86400").await;
    damaged_projection("UPDATE aue_events SET happened=NULL").await;
}

#[test]
fn copied_request_preserves_first_project_and_task() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    fixture(root);
    run(
        root,
        &[],
        &[
            "import",
            "--claude",
            "PRIVATE/request.jsonl",
            "--project",
            "first",
            "--task",
            "job",
        ],
    );
    let first = run(root, &[], &["explain"]);
    let before = run(root, &[], &["verify"]);
    let copy = run(
        root,
        &[],
        &["import", "--claude", "PRIVATE/subagents/copy.jsonl"],
    );
    assert_eq!(copy["repeats"], 1);
    assert_eq!(run(root, &[], &["verify"]), before);
    let after = run(root, &[], &["explain"]);
    assert_eq!(after["sample"], first["sample"]);
    assert_eq!(after["total"]["tokens"], 1080);
    fs::write(root.join("changed"), row("R", START, 81)).unwrap();
    let changed = run(
        root,
        &[],
        &["import", "--claude", "changed", "--project", "second"],
    );
    assert_eq!(changed["conflicts"], 1);
    assert_eq!(run(root, &[], &["report"])["total"]["tokens"], 0);
}

#[test]
fn older_codex_copy_cannot_change_the_breakdown_at_midnight() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let header = json!({"type":"session_meta","payload":{"id":"boundary"}});
    let token = |t, counts: Value| json!({"timestamp":t,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":counts}}});
    let boundary = "2026-03-09T00:00:00Z";
    let first = token(
        "2026-03-09T00:00:00.900Z",
        json!({"output_tokens":100,"total_tokens":100}),
    );
    let old = token("2026-03-09T00:00:00.100Z", json!({"total_tokens":100}));
    let next = token(
        "2026-03-09T00:01:00Z",
        json!({"output_tokens":180,"total_tokens":180}),
    );
    for (file, reading) in [("first", first), ("older", old), ("next", next)] {
        fs::write(root.join(file), format!("{header}\n{reading}\n")).unwrap();
        run(root, &[], &["import", "--codex", file, "--since", boundary]);
    }
    let report = run(root, &[], &["report"]);
    assert_eq!(report["total"]["tokens"], 80);
    assert_eq!(report["total"]["quantities"]["output_inclusive"], 80);
}

fn write_codex_interval(root: &Path, start: u32, end: u32) {
    let header = json!({"type":"session_meta","payload":{"id":"PRIVATE"}});
    let token = |n| json!({"timestamp":START,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n,"total_tokens":n}}}});
    fs::write(
        root.join("interval"),
        format!("{header}\n{}\n{}\n", token(start), token(end)),
    )
    .unwrap();
}

#[tokio::test]
async fn verify_rejects_damaged_codex_guards() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    write_codex_interval(root, 100, 200);
    run(root, &[], &["import", "--codex", "interval"]);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 100);
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    for statement in [
        "UPDATE aue_spans SET begin_at=150",
        "UPDATE aue_spans SET event_id='orphan'",
        "DELETE FROM aue_spans",
    ] {
        assert_eq!(
            sqlx::query(statement)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
        assert!(!command(root, &[], &["verify"]).status.success());
        sqlx::query("UPDATE aue_spans SET begin_at=100,event_id=(SELECT event_id FROM aue_events)")
            .execute(&mut db)
            .await
            .unwrap();
    }
    assert!(
        !command(root, &[], &["backup", "--to", "copy"])
            .status
            .success()
    );
}

#[tokio::test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
async fn corrected_replica_reserves_the_whole_interval() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let mut store = [
        "--postgres-file",
        &uri,
        "--account",
        "span-correction",
        "--key-file",
        "key",
        "--installation",
        "a",
        "--history-dir",
        "a",
        "--hybrid",
    ];
    for (machine, start, end) in [("a", 150, 200), ("b", 100, 200), ("c", 100, 120)] {
        store[7] = machine;
        store[9] = machine;
        write_codex_interval(root, start, end);
        run(root, &store, &["import", "--codex", "interval"]);
        run(root, &store, &["sync"]);
        if machine == "b" {
            let local = run(root, &store, &["explain"]);
            let event = local["sample"][0]["event"].as_str().unwrap();
            run(
                root,
                &store,
                &[
                    "correct",
                    "--event",
                    event,
                    "--revision",
                    "1",
                    "--output",
                    "110",
                    "--apply",
                ],
            );
            run(root, &store, &["sync"]);
        }
    }
    let fleet = run(root, &store, &["report", "--fleet"]);
    assert_eq!(fleet["total"]["tokens"], 110);
    assert_eq!(fleet["conflicts"], 1);
    // A damaged source must fail before it can replace fleet reservations.
    store[7] = "b";
    store[9] = "b";
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("b/ledger.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("DELETE FROM aue_spans")
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    assert!(
        !command(root, &store, &["migrate", "--to", "postgres"])
            .status
            .success()
    );
    // A's deletion carries a narrower interval than B's winning correction.
    store[7] = "a";
    store[9] = "a";
    let local = run(root, &store, &["explain"]);
    let event = local["sample"][0]["event"].as_str().unwrap();
    run(
        root,
        &store,
        &[
            "correct",
            "--event",
            event,
            "--revision",
            "1",
            "--delete",
            "--apply",
        ],
    );
    run(root, &store, &["sync"]);
    let direct = &store[..8];
    assert_eq!(run(root, direct, &["verify"])["deletions"], 1);
    run(
        root,
        direct,
        &["retention", "--before", "2026-03-09", "--apply"],
    );
    let retained = run(root, direct, &["verify"]);
    assert_eq!(retained["deletions"], 2);
    store[9] = "restored";
    let migrated = run(root, &store, &["migrate", "--to", "sqlite", "--apply"]);
    assert_eq!(migrated["destination"]["digest"], retained["digest"]);
    write_codex_interval(root, 110, 130);
    assert_eq!(
        run(root, &store, &["import", "--codex", "interval"])["conflicts"],
        1
    );
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn corrected_replica_keeps_fleet_attribution() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let mut store = [
        "--postgres-file",
        &uri,
        "--account",
        "aliases",
        "--key-file",
        "key",
        "--installation",
        "a",
        "--history-dir",
        "a",
        "--hybrid",
    ];
    for machine in ["a", "b"] {
        store[7] = machine;
        store[9] = machine;
        run(
            root,
            &store,
            &[
                "import",
                "--claude-root",
                "PRIVATE",
                "--project",
                machine,
                "--task",
                machine,
            ],
        );
        assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
    }
    let first = run(root, &store, &["explain", "--fleet"]);
    let event = first["sample"][0]["event"].as_str().unwrap();
    run(
        root,
        &store,
        &[
            "correct",
            "--event",
            event,
            "--revision",
            "1",
            "--output",
            "90",
            "--apply",
        ],
    );
    // The receipt still authenticates B's original, differently attributed
    // payload on retry even though the fleet revision is stored under A.
    let local = root.join("b/ledger.sqlite");
    let pending = fs::read(&local).unwrap();
    assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
    fs::write(&local, pending).unwrap();
    assert_eq!(run(root, &store, &["sync"])["duplicate_receipts"], 1);
    let fleet = run(root, &store, &["explain", "--fleet"]);
    assert_eq!(fleet["total"]["tokens"], 1090);
    for field in ["project", "task"] {
        assert_ne!(first["sample"][0][field], Value::Null);
        assert_eq!(fleet["sample"][0][field], first["sample"][0][field]);
    }
    let direct = &store[..8];
    assert_eq!(run(root, direct, &["verify"])["revisions"], 2);
    for (project, eligible) in [("b", 0), ("a", 1)] {
        let result = run(
            root,
            direct,
            &[
                "retention",
                "--before",
                "2026-03-09",
                "--project",
                project,
                "--apply",
            ],
        );
        assert_eq!(result["eligible"], eligible);
    }
    assert_eq!(run(root, direct, &["verify"])["deletions"], 1);
}

#[test]
fn older_codex_file_resumes_without_replacing_or_splitting_prior_credit() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let header = json!({"type":"session_meta","payload":{"id":"shared"}});
    let point = |n| json!({"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":n}}}});
    let import = |name| run(root, &[], &["import", "--codex", name]);
    fs::write(
        root.join("later"),
        format!("{header}\n{}\n{}\n{}\n", point(150), point(180), point(200)),
    )
    .unwrap();
    import("later");
    let start = format!("{header}\n{}\n", point(100));
    fs::write(root.join("earlier"), &start).unwrap();
    assert_eq!(import("earlier")["accepted"], 0);
    fs::write(
        root.join("earlier"),
        format!(
            "{start}{}\n{}\n{}\n{}\n",
            point(150),
            point(160),
            point(180),
            point(220)
        ),
    )
    .unwrap();
    let restored = import("earlier");
    assert_eq!(restored["accepted"], 2); // 100→150 and 200→220 only
    assert_eq!(restored["conflicts"], 0);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 120);
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn correction_can_retain_a_guard_on_an_earlier_basis() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let mut store = [
        "--postgres-file",
        &uri,
        "--account",
        "basis",
        "--key-file",
        "key",
        "--installation",
        "a",
        "--history-dir",
        "a",
        "--hybrid",
    ];
    for machine in ["a", "b"] {
        store[7] = machine;
        store[9] = machine;
        write_codex_interval(root, 100, 200);
        if machine == "a" {
            // Only the first replica lacks the starting combined total.
            let file = root.join("interval");
            let lines = fs::read_to_string(&file).unwrap();
            fs::write(file, lines.replace(",\"total_tokens\":100", "")).unwrap();
        }
        run(root, &store, &["import", "--codex", "interval"]);
        run(root, &store, &["sync"]);
    }
    let local = run(root, &store, &["explain"]);
    let id = local["sample"][0]["event"].as_str().unwrap();
    run(
        root,
        &store,
        &[
            "correct",
            "--event",
            id,
            "--revision",
            "1",
            "--output",
            "110",
            "--apply",
        ],
    );
    run(root, &store, &["sync"]);
    let direct = &store[..8];
    assert_eq!(run(root, direct, &["verify"])["tokens"], 110);
    run(
        root,
        direct,
        &["retention", "--before", "2026-03-09", "--apply"],
    );
    let retained = run(root, direct, &["verify"]);
    assert_eq!(retained["tokens"], 0);
    assert_eq!(retained["revisions"], 1);
    let copied = run(root, &store, &["migrate", "--to", "sqlite", "--apply"]);
    assert_eq!(copied["destination"]["digest"], retained["digest"]);
    assert_eq!(run(root, &store, &["backup", "--to", "saved"]), retained);
    assert_eq!(
        run(root, &store, &["migrate", "--to", "postgres", "--apply"])["matched"],
        true
    );
}

#[tokio::test]
async fn verification_requires_the_winning_revision_and_unresolved_conflicts() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    for conflict in [false, true] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        run(root, &[], &["import", "--claude-root", "PRIVATE"]);
        let first = run(root, &[], &["explain"]);
        let id = first["sample"][0]["event"].as_str().unwrap();
        let corruption = if conflict {
            fs::write(root.join("changed"), row("R", START, 90)).unwrap();
            run(root, &[], &["import", "--claude", "changed"]);
            assert_eq!(run(root, &[], &["verify"])["conflicts"], 1);
            "UPDATE aue_events SET conflicted=0"
        } else {
            run(
                root,
                &[],
                &[
                    "correct",
                    "--event",
                    id,
                    "--revision",
                    "1",
                    "--output",
                    "90",
                    "--apply",
                ],
            );
            assert_eq!(run(root, &[], &["verify"])["tokens"], 1090);
            "UPDATE aue_events SET (revision, digest, payload) =
             (SELECT revision,digest,payload FROM aue_revisions WHERE revision=1)"
        };
        let mut db = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
        )
        .await
        .unwrap();
        assert_eq!(
            sqlx::query(corruption)
                .execute(&mut db)
                .await
                .unwrap()
                .rows_affected(),
            1
        );
        db.close().await.unwrap();
        for args in [&["verify"][..], &["backup", "--to", "saved"]] {
            assert!(!command(root, &[], args).status.success());
        }
    }
}

fn replica<'a>(uri: &'a str, machine: &'a str, dir: &'a str) -> [&'a str; 11] {
    [
        "--postgres-file",
        uri,
        "--key-file",
        "key",
        "--account",
        "restore",
        "--installation",
        machine,
        "--history-dir",
        dir,
        "--hybrid",
    ]
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn restore_keeps_the_source_identity_but_separates_receipts_from_late_deliveries() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let old = replica(&uri, "a", "old");
    let restored = replica(&uri, "a", "restored");
    let import = ["import", "--claude-root", "PRIVATE"];
    run(root, &old, &import);
    run(root, &old, &["sync"]);
    run(root, &old, &["import", "--claude", "outside"]);
    let restore = ["migrate", "--to", "sqlite", "--apply"];
    run(root, &restored, &restore);
    assert_eq!(run(root, &old, &["sync"])["acknowledged"], 1);
    fs::write(root.join("new"), row("new", START, 50)).unwrap();
    run(root, &restored, &["import", "--claude", "new"]);
    let local = root.join("restored/ledger.sqlite");
    let pending = fs::read(&local).unwrap();
    assert_eq!(run(root, &restored, &["sync"])["acknowledged"], 1);
    fs::write(&local, pending).unwrap();
    // Even when the manifests match, never abandon an undrained queue.
    assert!(!command(root, &restored, &restore).status.success());
    assert_eq!(run(root, &restored, &["sync"])["duplicate_receipts"], 1);
    run(root, &restored, &restore);
    assert_eq!(
        run(root, &restored, &["import", "--claude", "new"])["rows"],
        0
    );
    assert_eq!(
        run(root, &restored, &["report", "--fleet"])["total"]["tokens"],
        4120
    );
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn compacted_history_reconciles_only_older_revisions_of_suppressed_events() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let local = replica(&uri, "a", "old");
    let direct = &local[..8];
    run(root, &local, &["import", "--claude-root", "PRIVATE"]);
    run(root, &local, &["sync"]);
    run(
        root,
        &local,
        &["retention", "--before", "2026-03-09", "--apply"],
    );
    let retained = run(root, &local, &["verify"]);
    assert_eq!(retained["revisions"], 1);
    run(root, &local, &["sync"]);
    assert_eq!(run(root, direct, &["verify"])["revisions"], 2);
    // Importing the peer's older evidence must not undo local retention.
    assert!(
        !command(root, &local, &["migrate", "--to", "sqlite", "--apply"])
            .status
            .success()
    );
    assert_eq!(run(root, &local, &["verify"])["revisions"], 1);
    let migrate = ["migrate", "--to", "postgres", "--apply"];
    let copied = run(root, &local, &migrate);
    assert_eq!(copied["destination"]["digest"], retained["digest"]);
    assert_eq!(run(root, direct, &["verify"])["revisions"], 1);
    run(root, direct, &["import", "--claude", "outside"]);
    let before = run(root, direct, &["verify"]);
    assert!(!command(root, &local, &migrate).status.success());
    assert_eq!(run(root, direct, &["verify"]), before);
}

#[tokio::test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
async fn suppression_wins_in_both_delivery_orders() {
    use sqlx::{Connection, PgConnection};
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let a = replica(&uri, "a", "a");
    let b = replica(&uri, "b", "b");
    for store in [a, b] {
        run(root, &store, &["import", "--claude-root", "PRIVATE"]);
        let local = run(root, &store, &["explain"]);
        let id = local["sample"][0]["event"].as_str().unwrap();
        let revision = if store == b {
            run(
                root,
                &store,
                &[
                    "correct",
                    "--event",
                    id,
                    "--revision",
                    "1",
                    "--output",
                    "90",
                    "--apply",
                ],
            );
            "2"
        } else {
            "1"
        };
        run(
            root,
            &store,
            &[
                "correct",
                "--event",
                id,
                "--revision",
                revision,
                "--delete",
                "--apply",
            ],
        );
    }
    // Use another empty PostgreSQL schema in the disposable cluster to
    // deliver the exact same signed revisions in the opposite order.
    let url = fs::read_to_string(&uri).unwrap();
    let mut db = PgConnection::connect(url.trim()).await.unwrap();
    sqlx::raw_sql("CREATE SCHEMA delete_ab; CREATE SCHEMA delete_ba;")
        .execute(&mut db)
        .await
        .unwrap();
    let mut manifests = Vec::new();
    for (schema, order) in [("delete_ab", [a, b]), ("delete_ba", [b, a])] {
        private(
            root,
            schema,
            &format!("{}&options=-csearch_path%3D{schema}", url.trim()),
        );
        for mut store in order {
            store[1] = schema;
            let file = root.join(store[9]).join("ledger.sqlite");
            let pending = fs::read(&file).unwrap();
            run(root, &store, &["sync"]);
            fs::write(&file, pending).unwrap();
        }
        let mut direct = a;
        direct[1] = schema;
        let result = run(root, &direct[..8], &["verify"]);
        assert_eq!(result["tokens"], 0);
        assert_eq!(result["deletions"], 1);
        manifests.push(result);
    }
    assert_eq!(manifests[0], manifests[1]);
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn retention_cannot_discard_a_peers_wider_reservation() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let wide = replica(&uri, "a", "wide");
    let narrow = replica(&uri, "b", "narrow");
    for (store, start) in [(wide, 100), (narrow, 150)] {
        write_codex_interval(root, start, 200);
        run(root, &store, &["import", "--codex", "interval"]);
        run(root, &store, &["sync"]);
    }
    run(
        root,
        &narrow,
        &["retention", "--before", "2026-03-09", "--apply"],
    );
    run(root, &narrow, &["sync"]);
    let before = run(root, &narrow[..8], &["verify"]);
    assert!(
        !command(root, &narrow, &["migrate", "--to", "postgres", "--apply"])
            .status
            .success()
    );
    assert_eq!(run(root, &narrow[..8], &["verify"]), before);
}

#[path = "history/reservations.rs"]
mod reservations;

#[test]
fn agy_source_total_excludes_cache_and_includes_thinking() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let row = json!({"status":"SUCCESS","conversation_id":"PRIVATE","usage":{
        "input_tokens":100,"cache_read_tokens":400,"output_tokens":80,
        "thinking_tokens":30,"total_tokens":180}});
    let mut invalid = row.clone();
    invalid["conversation_id"] = json!("other");
    invalid["usage"]["thinking_tokens"] = json!(81);
    fs::write(root.join("result"), format!("{row}\n{row}\n{invalid}\n")).unwrap();
    let import = ["import", "--agy-headless", "result"];
    let stats = run(root, &[], &import);
    assert_eq!(stats["accepted"], 1);
    assert_eq!(stats["repeats"], 1);
    assert_eq!(run(root, &[], &import)["rows"], 0);
    let total = &run(root, &[], &["report"])["total"];
    assert_eq!(
        total["quantities"],
        json!({"input":100,"cache_read":400,"output":50,
        "reasoning":30,"reported":180,"unclassified":0})
    );
    assert_eq!(total["tokens"], 580);
    assert_eq!(total["unpriced_tokens"], 580);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 580);
}

#[test]
fn agy_transcript_distinguishes_missing_zero_and_conflicting_cache() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mut row = json!({"type":"PLANNER_RESPONSE","step_index":1,"status":"DONE",
        "source":"MODEL","model":"gemini-4-PRIVATE","output_tokens":7});
    let write = |name: &str, row: &Value| fs::write(root.join(name), format!("{row}\n")).unwrap();
    let import = |name: &str| {
        run(
            root,
            &[],
            &["import", "--agy", name, "--conversation", "sample"],
        )
    };
    let quantities = || run(root, &[], &["report"])["total"]["quantities"].clone();
    write("first", &row);
    assert_eq!(import("first")["accepted"], 1);
    assert_eq!(quantities(), json!({"output_inclusive":7}));
    row["step_index"] = json!(2);
    row["input_tokens"] = json!(0);
    row["cache_read_tokens"] = json!(40);
    write("second", &row);
    assert_eq!(import("second")["accepted"], 1);
    assert_eq!(
        quantities(),
        json!({"input":0,"cache_read":40,"output_inclusive":14})
    );
    write("copy", &row);
    assert_eq!(import("copy")["repeats"], 1);
    row["cache_read_tokens"] = json!(41);
    write("different", &row);
    assert_eq!(import("different")["conflicts"], 1);
    assert_eq!(quantities(), json!({"output_inclusive":7}));
    row["cache_read_tokens"] = json!(-1);
    write("bad", &row);
    assert_eq!(import("bad")["invalid"], 1);
}

#[test]
fn fractional_attribution_bounds_fail_before_opening_history() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::write(
        root.join("events"),
        row("a", "2026-01-01T00:00:01.100Z", 80),
    )
    .unwrap();
    for flag in ["--since", "--until"] {
        for action in ["import", "scan"] {
            let output = command(
                root,
                &[],
                &[
                    action,
                    "--claude",
                    "events",
                    flag,
                    "2026-01-01T00:00:01.500Z",
                ],
            );
            assert!(!output.status.success(), "{action} {flag}");
            assert!(!root.join("history").exists());
        }
    }
    let result = run(
        root,
        &[],
        &[
            "import",
            "--claude",
            "events",
            "--since",
            "2026-01-01T00:00:01.000Z",
            "--until",
            "2026-01-01T00:00:02Z",
        ],
    );
    assert_eq!(result["accepted"], 1);
}

#[tokio::test]
async fn upgrade_requires_matching_versions_and_explicit_consent() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    run(root, &[], &["import", "--claude", "outside"]);
    let before = run(root, &[], &["verify"]);
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    sqlx::raw_sql("UPDATE aue_schema SET version=1; UPDATE aue_protocol SET version=1;")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(!command(root, &[], &["verify"]).status.success());
    assert!(
        !command(root, &[], &["import", "--claude", "outside"])
            .status
            .success()
    );
    assert_eq!(run(root, &[], &["upgrade-history"])["current"], 1);
    assert!(!command(root, &[], &["verify"]).status.success());
    run(root, &[], &["upgrade-history", "--apply"]);
    assert_eq!(run(root, &[], &["verify"]), before);
    assert_eq!(
        run(root, &[], &["upgrade-history", "--apply"])["current"],
        2
    );
    sqlx::query("UPDATE aue_protocol SET version=1")
        .execute(&mut db)
        .await
        .unwrap();
    assert!(
        !command(root, &[], &["upgrade-history", "--apply"])
            .status
            .success()
    );
    assert!(!command(root, &[], &["verify"]).status.success());
}
