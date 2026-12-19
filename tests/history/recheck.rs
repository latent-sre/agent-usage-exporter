//! A verified historical projection can still omit observations.
use super::{START, command, fs, json, private, row, run, tempdir};
use std::path::Path;

fn sparse(root: &Path, total: u64) {
    let mut text = String::from("{\"type\":\"session_meta\",\"payload\":{\"id\":\"PRIVATE\"}}\n");
    for fields in [
        json!({"total_tokens":total}),
        json!({"input_tokens":50}),
        json!({"output_tokens":20}),
        json!({"total_tokens":110,"input_tokens":60,"output_tokens":30}),
        json!({"total_tokens":120,"input_tokens":50,"output_tokens":40}),
        json!({"total_tokens":130,"input_tokens":50,"output_tokens":50}),
    ] {
        let point = json!({"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":fields}}});
        text.push_str(&point.to_string());
        text.push('\n');
    }
    // Keep the length and the trailing cursor guard identical.
    fs::write(root.join("PRIVATE"), text.replace(":90}", ":90 }")).unwrap();
}

#[test]
fn recheck_replaces_overlapping_credits_only_in_a_separate_copy() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let import = ["import", "--codex", "PRIVATE"];
    // Seed the same 20 -> 30 output credit as RC2, without shipping an old
    // executable. At a starting total of 90, both increases fit at 110.
    sparse(root, 90);
    assert_eq!(run(root, &[], &import)["accepted"], 1);
    sparse(root, 100);
    assert_eq!(run(root, &[], &import)["rows"], 0);
    let old = run(root, &[], &["verify"]);
    assert_eq!(old["tokens"], 10);
    let bytes = fs::read(root.join("history/ledger.sqlite")).unwrap();
    let args = ["recheck-history", "--codex", "PRIVATE"];
    let diff = run(root, &[], &args);
    // Now 110 cannot accommodate +10 input AND +10 output. The valid
    // advances are 20 -> 40 output, then 120 -> 130 total.
    assert_eq!(diff["stored"]["tokens"], 10);
    assert_eq!(diff["stored"]["ambiguous"], 2);
    assert_eq!(diff["replayed"]["tokens"], 30);
    assert_eq!(diff["replayed"]["ambiguous"], 1);
    assert_eq!(diff["replayed"]["coverage"], "partial");
    assert_eq!(diff["token_delta"], 20);
    assert_eq!(
        diff["events"],
        json!({"stored_only":1, "replayed_only":2, "changed":0})
    );
    assert_eq!(diff["save_blockers"], json!([]));
    assert_eq!(diff["saved"], false);
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);

    let saved = run(root, &["--to", "candidate"], &args);
    assert_eq!(saved["saved"], true);
    let candidate = ["--history-dir", "candidate"];
    assert_eq!(run(root, &candidate, &["verify"])["tokens"], 30);
    assert_eq!(run(root, &candidate, &import)["rows"], 0);
    assert_eq!(run(root, &candidate, &["report"])["total"]["tokens"], 30);
    assert_eq!(run(root, &candidate, &args)["token_delta"], 0);
    assert_eq!(fs::read(root.join("history/ledger.sqlite")).unwrap(), bytes);
    assert_eq!(run(root, &[], &["verify"]), old);
}

#[test]
fn recheck_distinguishes_an_intentional_removal_from_a_missing_credit() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let line = json!({"type":"assistant","requestId":"PRIVATE","message":{"id":"PRIVATE","usage":{"output_tokens":20}}});
    fs::write(root.join("one"), format!("{line}\n")).unwrap();
    run(root, &[], &["import", "--claude", "one"]);
    let event = run(root, &[], &["explain"])["sample"][0]["event"].clone();
    let args = ["recheck-history", "--claude", "one"];
    for (revision, change, delta, reason) in [
        ("1", &["--output", "5"][..], 15, "corrections"),
        ("2", &["--delete"][..], 20, "deletions"),
    ] {
        run(
            root,
            change,
            &[
                "correct",
                "--event",
                event.as_str().unwrap(),
                "--revision",
                revision,
                "--apply",
            ],
        );
        let before = run(root, &[], &["verify"]);
        let diff = run(root, &[], &args);
        assert_eq!(diff["token_delta"], delta);
        assert_eq!(diff["events"]["changed"], 1);
        assert_eq!(diff["save_blockers"], json!([reason]));
        assert!(!command(root, &["--to", "unsafe"], &args).status.success());
        assert!(!root.join("unsafe").exists());
        assert_eq!(run(root, &[], &["verify"]), before);
    }
}

#[test]
fn equal_token_totals_do_not_hide_different_events_or_sources() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for name in ["a", "b"] {
        fs::write(root.join(name), row(name, START, 80)).unwrap();
    }
    run(root, &[], &["import", "--claude", "a"]);
    let cmd = ["recheck-history", "--claude", "b"];
    let diff = run(root, &[], &cmd);
    assert_eq!(diff["token_delta"], 0);
    let replaced = json!({"stored_only":1, "replayed_only":1, "changed":0});
    assert_eq!(diff["events"], replaced);
    assert_eq!(diff["sources"], replaced);
    assert_eq!(diff["save_blockers"], json!(["source_selection"]));
    assert!(!command(root, &["--to", "new"], &cmd).status.success());

    fs::write(root.join("a"), row("a", START, 10)).unwrap();
    let cmd = ["recheck-history", "--claude", "a"];
    let diff = run(root, &[], &cmd);
    assert_eq!(diff["token_delta"], -70);
    assert_eq!(diff["events"]["changed"], 1);
    assert_eq!(diff["sources"]["changed"], 1);
    assert_eq!(diff["save_blockers"], json!(["source_boundary"]));
    assert!(!command(root, &["--to", "new"], &cmd).status.success());
    assert!(!root.join("new").exists());
}

#[test]
fn a_matching_tail_cannot_replace_the_history_of_a_rotated_file() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for id in ["archived", "current"] {
        fs::write(root.join("next"), row(id, START, 80)).unwrap();
        fs::rename(root.join("next"), root.join("session")).unwrap();
        run(root, &[], &["import", "--claude", "session"]);
    }
    let args = ["recheck-history", "--claude", "session"];
    let diff = run(root, &[], &args);
    assert_eq!(diff["stored"]["tokens"], 2160);
    assert_eq!(diff["replayed"]["tokens"], 1080);
    assert_eq!(diff["events"]["stored_only"], 1);
    assert_eq!(diff["save_blockers"], json!(["source_boundary"]));
    assert!(
        !command(root, &["--to", "incomplete"], &args)
            .status
            .success()
    );
    assert!(!root.join("incomplete").exists());
}

#[test]
fn explicit_keys_bounds_and_attribution_survive_an_isolated_replay() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    super::fixture(root);
    // This ledger also holds a different profile with its own local key.
    // A one-account replay must not export that profile or its key.
    run(root, &[], &["import", "--claude", "outside"]);
    let scope = [
        "--key-file",
        "key",
        "--account",
        "PRIVATE",
        "--installation",
        "office",
    ];
    let input = [
        "--claude-root",
        "PRIVATE",
        "--since",
        "2026-03-08",
        "--project",
        "PRIVATE",
    ];
    let call = |args: &[&str]| run(root, &scope, &[args, &input].concat());
    assert_eq!(call(&["import"])["repeats"], 1);
    let before = run(root, &scope, &["verify"]);
    let diff = call(&["recheck-history", "--to", "rebuilt"]);
    assert_eq!(diff["replayed"]["tokens"], 1080);
    assert_eq!(diff["stored"]["sources"], 2);
    assert_eq!(diff["events"]["changed"], 0);
    assert!(!root.join("rebuilt/local.key").exists());
    assert!(
        !command(root, &[], &["verify", "--history-dir", "rebuilt"])
            .status
            .success()
    );
    assert_eq!(
        run(root, &scope, &["verify", "--history-dir", "rebuilt"]),
        before
    );
    let other = run(
        root,
        &scope,
        &[
            "recheck-history",
            "--claude-root",
            "PRIVATE",
            "--project",
            "PRIVATE",
        ],
    );
    assert_eq!(other["save_blockers"], json!(["source_selection"]));
    let unattributed = run(
        root,
        &scope,
        &[
            "recheck-history",
            "--claude-root",
            "PRIVATE",
            "--since",
            "2026-03-08",
        ],
    );
    assert_eq!(unattributed["save_blockers"], json!(["attribution"]));
    assert_eq!(run(root, &scope, &["verify"]), before);
}

#[test]
fn failed_rechecks_never_replace_files_or_create_a_store_inside_the_original() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    private(root, "PRIVATE", &row("a", START, 80));
    let args = ["recheck-history", "--claude", "PRIVATE"];
    assert!(!command(root, &[], &args).status.success());
    assert!(!root.join("history").exists());
    run(root, &[], &["import", "--claude", "PRIVATE"]);
    let before = run(root, &[], &["verify"]);
    for refused in ["history", "history/nested", "PRIVATE"] {
        assert!(!command(root, &["--to", refused], &args).status.success());
    }
    assert!(
        !command(root, &[], &["backup", "--to", "history/nested"])
            .status
            .success()
    );
    assert!(!root.join("history/nested").exists());
    assert_eq!(run(root, &[], &["verify"]), before);
    fs::remove_file(root.join("PRIVATE")).unwrap();
    assert!(!command(root, &["--to", "missing"], &args).status.success());
    assert!(!root.join("missing").exists());
    assert_eq!(run(root, &[], &["verify"]), before);
}

#[test]
#[ignore = "requires a disposable PostgreSQL cluster"]
fn shared_rechecks_do_not_deliver_or_create_local_history() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for hybrid in [false, true] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        super::fixture(root);
        let mut options = vec![
            "--postgres-file",
            &uri,
            "--key-file",
            "key",
            "--account",
            "recheck",
            "--installation",
            "one",
        ];
        if hybrid {
            options.push("--hybrid");
        }
        run(root, &options, &["import", "--claude-root", "PRIVATE"]);
        let before = run(root, &options, &["verify"]);
        let args = ["recheck-history", "--claude-root", "PRIVATE"];
        let diff = run(root, &options, &args);
        assert_eq!(diff["replayed"]["tokens"], 1080);
        assert_eq!(diff["replayed"]["pending"], 0);
        assert_eq!(
            diff["events"],
            json!({"changed":0,"stored_only":0,"replayed_only":0})
        );
        assert_eq!(
            diff["save_blockers"],
            if hybrid {
                json!(["shared_storage", "pending_deliveries"])
            } else {
                json!(["shared_storage"])
            }
        );
        assert!(
            !command(root, &options, &[&args[..], &["--to", "copy"]].concat())
                .status
                .success()
        );
        assert!(!root.join("copy").exists());
        assert_eq!(run(root, &options, &["verify"]), before);
        assert_eq!(root.join("history").exists(), hybrid);
    }
}

#[tokio::test]
async fn a_fresh_snapshot_cannot_erase_a_message_or_settle_a_missing_step() {
    use super::opencode::source::{database, row_in};
    for completed in [Some(2000), None] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut db = database(&root.join("PRIVATE.db")).await;
        row_in(&mut db, "PRIVATE-a", "other", 1000, "openai", completed).await;
        let import = ["import", "--opencode-db", "PRIVATE.db"];
        let check = ["recheck-history", "--opencode-db", "PRIVATE.db"];
        run(root, &[], &import);
        run(root, &[], &import);
        if completed.is_some() {
            // Snapshot replay always rereads the database. A higher lifetime
            // row count alone does not tell us a message was lost.
            let same = run(root, &["--to", "same"], &check);
            assert_eq!(same["replayed"]["tokens"], 1080);
            assert_eq!(same["save_blockers"], json!([]));
        }
        sqlx::query("DELETE FROM session_message")
            .execute(&mut db)
            .await
            .unwrap();
        let diff = run(root, &[], &check);
        assert_eq!(diff["replayed"]["tokens"], 0);
        assert_eq!(
            diff["stored"]["tokens"],
            if completed.is_some() { 1080 } else { 0 }
        );
        let reason = if completed.is_some() {
            "snapshot_history"
        } else {
            "source_boundary"
        };
        assert_eq!(diff["save_blockers"], json!([reason]));
        assert!(!command(root, &["--to", "missing"], &check).status.success());
        assert!(!root.join("missing").exists());
    }
}
