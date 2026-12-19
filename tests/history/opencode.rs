use super::*;
#[path = "../common/opencode.rs"]
pub(super) mod source;
use source::{database, row_in};
use sqlx::Connection;

const IMPORT: &[&str] = &["import", "--opencode-db", "PRIVATE.db"];

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL cluster"]
async fn direct_statement_checks_pending_ids_from_another_installation() {
    let url = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let mut db = database(&root.join("PRIVATE.db")).await;
    let mut store = [
        "--postgres-file",
        &url,
        "--key-file",
        "key",
        "--account",
        "demo",
        "--installation",
        "machineA",
    ];
    let report = [
        "report",
        "--since",
        "1970-01-01",
        "--until",
        "1970-01-02",
        "--prices",
        "rates",
        "--statement",
        "bill",
    ];
    private(
        root,
        "rates",
        r#"version=1
currency="USD"
[[rates]]
agent="opencode"
provider="openai"
model="gpt-5"
from=0
until=86400
nano_usd={input=1,cache_read=1,cache_write=1,output=1,reasoning=1}
"#,
    );
    private(
        root,
        "bill",
        r#"version=1
account="demo"
scope="shared"
currency="USD"
zone="UTC"
since="1970-01-01"
until="1970-01-02"
entries=[{id="c",kind="charge",nano_usd=0},{id="s",kind="subscription",nano_usd=0},{id="k",kind="credit",nano_usd=0}]
"#,
    );
    for i in 0..129 {
        row_in(&mut db, &i.to_string(), "other", 1000, "openai", None).await;
    }
    assert_eq!(run(root, &store, IMPORT)["unfinished"], 129);
    assert_eq!(
        run(root, &store, &report)["financial"]["comparison_gaps"],
        json!(["unsettled_usage"])
    );
    let selector = ["retire-source", "--opencode-db", "PRIVATE.db"];
    let preview = run(root, &store, &selector);
    let confirm = preview["confirmation"].as_str().unwrap();
    let apply = [&selector[..], &["--apply", "--confirm", confirm]].concat();
    assert_eq!(run(root, &store, &apply)["applied"], true);
    store[7] = "machineB";
    sqlx::query(
        "UPDATE session_message SET data=json_set(data,'$.time.completed',3000) WHERE id<>'128'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    run(root, &store, IMPORT);
    assert_eq!(
        run(root, &store, &report)["financial"]["unsettled_usage"],
        true
    );
    sqlx::query(
        "UPDATE session_message SET data=json_set(data,'$.time.completed',3000) WHERE id='128'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    run(root, &store, IMPORT);
    let completed = run(root, &store, &report);
    assert_eq!(completed["financial"]["unsettled_usage"], false);
    assert_eq!(
        completed["financial"]["estimate_minus_net_nano_usd"],
        129 * 1080
    );
}

const OPENAI_RATES: &str = r#"version=1
currency="USD"
[[rates]]
agent="opencode"
provider="openai"
model="gpt-5"
from=0
until=4
nano_usd={input=1000,cache_read=100,cache_write=0,output=2000,reasoning=2000}
"#;
const ROUTE_STATEMENT: &str = r#"version=1
account="PRIVATE"
scope="local"
currency="USD"
zone="UTC"
since="1970-01-01"
until="1970-01-02"
[[entries]]
id="payment"
kind="payment"
nano_usd=19900000000
[[entries]]
id="subscription"
kind="subscription"
nano_usd=20000000000
[[entries]]
id="credit"
kind="credit"
nano_usd=100000000
"#;

#[tokio::test]
async fn compare_scoped_statement_against_only_the_matching_routes() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut db = database(&root.join("PRIVATE.db")).await;
    for service in ["openai", "openrouter"] {
        row_in(&mut db, service, "other", 2000, service, Some(3000)).await;
    }
    let scope = ["--account", "PRIVATE"];
    run(root, &scope, IMPORT);
    let report = [
        "report",
        "--since",
        "1970-01-01",
        "--until",
        "1970-01-02",
        "--prices",
        "rates",
        "--statement",
        "bill",
    ];
    let rates = OPENAI_RATES;
    let statement = ROUTE_STATEMENT;
    private(root, "rates", rates);
    private(root, "bill", statement);
    let first = run(root, &scope, &report);
    assert_eq!(first["total"]["unpriced_tokens"], 1080);
    assert_eq!(first["total"]["estimated_nano_usd"], 620_000);
    assert!(first["financial"]["charges_nano_usd"].is_null());
    assert!(first["financial"]["net_nano_usd"].is_null());
    let zero = "[[entries]]\nid='charge'\nkind='charge'\nnano_usd=0\n";
    private(root, "bill", &format!("{statement}{zero}"));
    let partial = run(root, &scope, &report);
    assert_eq!(partial["financial"]["charges_nano_usd"], 0);
    assert_eq!(partial["financial"]["net_nano_usd"], 19_900_000_000_i64);
    assert!(partial["financial"]["estimate_minus_net_nano_usd"].is_null());
    private(
        root,
        "rates",
        &format!(
            "{rates}[[rates]]\nagent='opencode'\nprovider='openrouter'\nmodel='gpt-5'\nfrom=3\nuntil=4\nnano_usd={{input=0,cache_read=0,cache_write=0,output=0,reasoning=0}}\n"
        ),
    );
    // A zero rate starting at completion cannot price the preceding second.
    let at_completion = run(root, &scope, &report);
    assert_eq!(
        at_completion["financial"]["comparison_gaps"],
        json!(["unpriced_interval"])
    );
    assert!(at_completion["financial"]["estimate_minus_net_nano_usd"].is_null());
    private(
        root,
        "rates",
        &fs::read_to_string(root.join("rates"))
            .unwrap()
            .replace("from=3", "from=2"),
    );
    let complete = run(root, &scope, &report);
    assert_eq!(complete["total"]["unpriced_tokens"], 0);
    assert_eq!(
        complete["financial"]["estimate_minus_net_nano_usd"],
        -19_899_380_000_i64
    );
    assert_eq!(
        complete["financial"]["payments_nano_usd"],
        19_900_000_000_i64
    );
    check_late_and_crossing_steps(root, &mut db, &scope, &report).await;
    for bad in [
        statement.replace("PRIVATE", "other"),
        statement.replace("01-02", "01-03"),
        statement.replace("USD", "EUR"),
        statement.replace("UTC", "Europe/London"),
        statement.replace("local", "shared"),
        format!("{statement}{zero}{zero}"),
    ] {
        private(root, "bill", &bad);
        assert!(!command(root, &scope, &report).status.success());
    }
}

async fn check_late_and_crossing_steps(
    root: &Path,
    db: &mut sqlx::SqliteConnection,
    scope: &[&str],
    report: &[&str],
) {
    row_in(&mut *db, "later", "other", 86_401_000, "openai", None).await;
    run(root, scope, IMPORT);
    assert_eq!(
        run(root, scope, report)["financial"]["unsettled_usage"],
        false
    );
    sqlx::query("DELETE FROM session_message WHERE id='later'")
        .execute(&mut *db)
        .await
        .unwrap();
    row_in(&mut *db, "PRIVATE-open", "other", 2000, "openai", None).await;
    for _ in 0..2 {
        assert_eq!(run(root, scope, IMPORT)["unfinished"], 1);
        let pending = run(root, scope, report);
        assert_eq!(pending["total"]["tokens"], 2160);
        assert_eq!(pending["financial"]["unsettled_usage"], true);
        assert!(pending["financial"]["estimate_minus_net_nano_usd"].is_null());
    }
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.time.completed',3000) WHERE id='PRIVATE-open'").execute(&mut *db).await.unwrap();
    run(root, scope, IMPORT);
    let settled = run(root, scope, report);
    assert_eq!(settled["total"]["tokens"], 3240);
    assert_eq!(settled["financial"]["unsettled_usage"], false);
    assert_eq!(
        settled["financial"]["estimate_minus_net_nano_usd"],
        -19_898_760_000_i64
    );
    assert_eq!(
        run(root, scope, &["explain"])["lifetime_reconciliation"]["rows"]["unfinished"],
        3
    );

    row_in(
        &mut *db,
        "cross",
        "other",
        86_390_000,
        "openai",
        Some(86_420_000),
    )
    .await;
    run(root, scope, IMPORT);
    let crossing = run(root, scope, report);
    assert_eq!(crossing["financial"]["uncertain_intervals"], 1);
    assert!(crossing["financial"]["estimate_minus_net_nano_usd"].is_null());
    assert!(crossing["financial"]["difference_max_nano_usd"].is_null());
    private(
        root,
        "rates",
        &fs::read_to_string(root.join("rates"))
            .unwrap()
            .replace("until=4", "until=90000"),
    );
    let crossing = run(root, scope, report);
    assert_eq!(
        crossing["financial"]["difference_min_nano_usd"],
        -19_898_760_000_i64
    );
    assert_eq!(
        crossing["financial"]["difference_max_nano_usd"],
        -19_898_140_000_i64
    );
}

async fn replay_db(root: &Path, store: &[&str]) {
    let path = root.join("PRIVATE.db");
    let mut db = database(&path).await;
    for (id, created, provider, done) in [
        ("PRIVATE-copy", 1999, "openai", Some(3000)),
        ("PRIVATE-a", 2000, "openai", Some(3000)),
        ("PRIVATE-b", 2000, "openrouter", Some(3000)),
        ("PRIVATE-c", 2100, "PRIVATE", None),
    ] {
        row_in(&mut db, id, "PRIVATE-child", created, provider, done).await;
    }
    let scan = run(root, &[], &["scan", "--opencode-db", "PRIVATE.db"]);
    assert_eq!(scan["accepted"], 2);
    assert_eq!(scan["inherited"], 1);
    assert_eq!(scan["unfinished"], 1);
    assert!(!root.join("history").exists());
    assert_eq!(run(root, store, IMPORT)["accepted"], 2);
    let second = run(root, store, IMPORT);
    assert_eq!(second["accepted"], 0);
    assert_eq!(second["repeats"], 2);
    let report = run(root, store, &["explain"]);
    assert_eq!(report["total"]["tokens"], 2160);
    assert_eq!(report["total"]["unpriced_tokens"], 2160);
    assert_eq!(
        report["total"]["quantities"],
        json!({"input":800,"cache_read":1200,"cache_write":0,"output":100,"reasoning":60})
    );
    assert_eq!(report["lifetime_reconciliation"]["rows"]["inherited"], 2);
    assert_eq!(report["lifetime_reconciliation"]["rows"]["unfinished"], 2);
    let sample = report["sample"].as_array().unwrap();
    let direct = sample.iter().find(|v| v["provider"] == "openai").unwrap();
    assert!(sample.iter().any(|v| v["provider"] == "openrouter"));
    assert_eq!(direct["at"], 3);
    // Same row, same update time. A rowid or time watermark alone would miss it.
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.time.completed',4000) WHERE id='PRIVATE-c'").execute(&mut db).await.unwrap();
    assert_eq!(run(root, store, IMPORT)["accepted"], 1);
    db.close().await.unwrap();
    fs::copy(&path, root.join("other.db")).unwrap();
    let correction = [
        "correct",
        "--event",
        direct["event"].as_str().unwrap(),
        "--revision",
        "1",
        "--output",
        "60",
        "--apply",
    ];
    assert_eq!(run(root, store, &correction)["revision"], 2);
    assert_eq!(
        run(root, store, &["import", "--opencode-db", "other.db"])["accepted"],
        0
    );
    let after = run(root, store, &["explain"]);
    assert_eq!(after["total"]["tokens"], 3250);
    assert!(
        after["sample"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["provider"] == "unknown")
    );
    assert_eq!(run(root, store, &["verify"])["tokens"], 3250);
    assert!(!root.join("state").exists());
}

#[tokio::test]
async fn history_replay() {
    let tmp = tempdir().unwrap();
    replay_db(tmp.path(), &[]).await;
    let root = tmp.path();
    let before = run(root, &[], &["verify"]);
    assert_eq!(run(root, &[], &["backup", "--to", "saved"]), before);
    assert_eq!(
        run(
            root,
            &["--history-dir", "saved"],
            &["restore", "--to", "restored"]
        ),
        before
    );
    assert_eq!(
        run(root, &["--history-dir", "restored"], &["verify"]),
        before
    );
    for dir in ["history", "saved", "restored"] {
        check_private(&root.join(dir));
    }
}

fn check_private(dir: &Path) {
    for entry in fs::read_dir(dir).unwrap() {
        assert!(
            !fs::read(entry.unwrap().path())
                .unwrap()
                .windows(7)
                .any(|w| w == b"PRIVATE")
        );
    }
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL cluster"]
async fn shared_replay() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for hybrid in [false, true] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        let mut store = vec![
            "--postgres-file",
            &uri,
            "--account",
            "oc",
            "--key-file",
            "key",
            "--installation",
            "a",
        ];
        if hybrid {
            store.push("--hybrid");
        }
        replay_db(root, &store).await;
        if hybrid {
            check_private(&root.join("history"));
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 4);
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 0);
            store.pop();
        }
        store[7] = "b";
        assert_eq!(run(root, &store, IMPORT)["accepted"], 0);
        let before = run(root, &store, &["verify"]);
        assert_eq!(before["tokens"], 3250);
        store.extend(["--history-dir", "migrated"]);
        for direction in ["sqlite", "postgres"] {
            let result = run(root, &store, &["migrate", "--to", direction, "--apply"]);
            assert_eq!(result["matched"], true);
            assert_eq!(result["destination"]["tokens"], 3250);
        }
        check_private(&root.join("migrated"));
        assert_eq!(run(root, &store, &["verify"]), before);
    }
}

#[tokio::test]
async fn empty_ids_cannot_credit_and_account_windows_stay_separate() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut db = database(&root.join("PRIVATE.db")).await;
    for (id, end) in [
        ("", 3000),
        (" \t", 3000),
        ("before", 2999),
        ("start", 3000),
        ("last", 3999),
        ("end", 4000),
    ] {
        row_in(&mut db, id, "other", 2100, "openai", Some(end)).await;
    }
    for (account, from, to, accepted) in [("a", "03", "04", 2), ("b", "04", "05", 1)] {
        let store = ["--account", account];
        let args = [
            "import",
            "--opencode-db",
            "PRIVATE.db",
            "--since",
            &format!("1970-01-01T00:00:{from}Z"),
            "--until",
            &format!("1970-01-01T00:00:{to}Z"),
        ];
        let result = run(root, &store, &args);
        assert_eq!(result["accepted"], accepted);
        assert_eq!(result["invalid"], 2);
        assert_eq!(run(root, &store, &args)["accepted"], 0);
        assert_eq!(run(root, &store, &["verify"])["tokens"], 1080 * accepted);
    }
}

#[tokio::test]
async fn multiple_pages_window_and_changed_evidence() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let mut db = database(&root.join("PRIVATE.db")).await;
    let mut tx = db.begin().await.unwrap();
    for i in 0..257 {
        row_in(
            &mut tx,
            &format!("PRIVATE-{i}"),
            "other",
            2000,
            "openai",
            Some(3000 + i),
        )
        .await;
    }
    row_in(&mut tx, "late", "other", 2000, "openai", Some(4000)).await;
    row_in(&mut tx, "orphan", "missing", 2000, "openai", Some(3000)).await;
    tx.commit().await.unwrap();
    let bounds = [
        "--since",
        "1970-01-01T00:00:03Z",
        "--until",
        "1970-01-01T00:00:04Z",
    ];
    let first = run(root, &bounds, IMPORT);
    assert_eq!(first["accepted"], 257);
    assert_eq!(first["outside_window"], 1);
    assert_eq!(first["invalid"], 1);
    sqlx::query(
        "UPDATE session_message SET data=json_set(data,'$.tokens.input',401) WHERE id='PRIVATE-0'",
    )
    .execute(&mut db)
    .await
    .unwrap();
    let second = run(root, &bounds, IMPORT);
    assert_eq!(second["conflicts"], 1);
    assert_eq!(second["repeats"], 256);
    let report = run(root, &[], &["explain"]);
    assert_eq!(report["total"]["tokens"], 256 * 1080);
    assert_eq!(report["coverage"], "partial");
    assert_eq!(
        report["lifetime_reconciliation"]["legacy_rows_without_detail"],
        0
    );
}

use super::codex::fixture as codex;

#[tokio::test]
async fn routes_and_reassignment_keep_one_global_total() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut db = database(&root.join("PRIVATE.db")).await;
    for provider in ["openai", "openrouter"] {
        row_in(&mut db, provider, "other", 2000, provider, Some(3000)).await;
    }
    let [mut header, usage] = codex::first_turn("PRIVATE", START);
    let write = |header: &Value, name: &str| {
        fs::write(root.join(name),format!("{header}\n{{\"type\":\"turn_context\",\"payload\":{{\"model\":\"gpt-5\"}}}}\n{usage}\n")).unwrap();
    };
    header["payload"]["model_provider"] = json!("openai");
    write(&header, "codex");
    run(root, &["--codex", "codex"], IMPORT);
    let report = run(root, &[], &["explain"]);
    assert_eq!(report["by_provider"]["openai"], 1160);
    assert_eq!(report["by_provider"]["openrouter"], 1080);
    assert_eq!(report["by_model"]["gpt-5"], 2240);
    let reference = report["sample"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["agent"] == "codex")
        .unwrap()["event"]
        .as_str()
        .unwrap();
    let before = run(root, &[], &["verify"]);
    for alias in ["first", "second"] {
        private(
            root,
            "mapping.toml",
            &format!("[events.{reference}]\naccount='{alias}'\nbilling='subscription'\n"),
        );
        let grouped = run(root, &[], &["report", "--assignments", "mapping.toml"]);
        assert_eq!(grouped["by_account"][alias], 80);
        assert_eq!(grouped["by_account"]["unknown"], 2160);
        assert_eq!(grouped["by_billing"]["subscription"], 80);
        assert_eq!(grouped["by_provider"], report["by_provider"]);
        assert_eq!(grouped["by_model"], report["by_model"]);
        assert_eq!(grouped["groups"], report["groups"]);
        assert_eq!(grouped["total"]["tokens"], 2240);
        assert_eq!(run(root, &[], &["verify"]), before);
    }
    // Equal usage from a conflicting copy loses route certainty only.
    header["payload"]["model_provider"] = json!("openrouter");
    write(&header, "second");
    run(root, &[], &["import", "--codex", "second"]);
    let disputed = run(root, &[], &["report"]);
    assert_eq!(disputed["by_provider"]["unknown"], 80);
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.model.providerID','PRIVATE') WHERE id='openai'").execute(&mut db).await.unwrap();
    run(root, &[], IMPORT);
    let unknown = run(root, &[], &["report"]);
    assert_eq!(unknown["by_provider"]["unknown"], 1160);
    assert_eq!(unknown["conflicts"], 0);
    assert_eq!(run(root, &[], &["verify"])["tokens"], 2240);
}

#[test]
fn missing_route_has_its_own_group_and_invalid_assignments_are_private() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("source"), row("test", START, 80)).unwrap();
    run(root, &[], &["import", "--claude", "source"]);
    private(root, "mapping.toml", "[events.bad]\naccount=PRIVATE\n");
    assert!(
        !command(root, &[], &["report", "--assignments", "mapping.toml"])
            .status
            .success()
    );
    assert_eq!(
        run(root, &[], &["report"])["by_provider"],
        json!({"missing":1080})
    );
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL cluster"]
async fn corrected_replicas_disagree_only_about_service() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    fixture(root);
    let mut db = database(&root.join("PRIVATE.db")).await;
    row_in(&mut db, "same", "other", 2000, "openai", Some(3000)).await;
    let shared = [
        "--postgres-file",
        &uri,
        "--account",
        "mixed",
        "--key-file",
        "key",
    ];
    for name in ["a", "b"] {
        let mut store = shared.to_vec();
        store.extend(["--installation", name, "--history-dir", name, "--hybrid"]);
        run(root, &store, IMPORT);
        let report = run(root, &store, &["explain"]);
        let id = report["sample"][0]["event"].as_str().unwrap();
        if name == "b" {
            // B only observed the original. A corrected the quantity first.
            assert_eq!(run(root, &store, &["sync"])["acknowledged"], 1);
            let fleet = run(root, &store, &["report", "--fleet"]);
            assert_eq!(fleet["by_provider"], json!({"unknown":1090}));
            assert_eq!(fleet["conflicts"], 0);
        }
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
                "60",
                "--apply",
            ],
        );
        assert_eq!(
            run(root, &store, &["sync"])["acknowledged"],
            if name == "a" { 2 } else { 1 }
        );
        sqlx::query(
            "UPDATE session_message SET data=json_set(data,'$.model.providerID','openrouter')",
        )
        .execute(&mut db)
        .await
        .unwrap();
    }
    let mut fleet = shared.to_vec();
    fleet.extend(["--installation", "a"]);
    assert_eq!(run(root, &fleet, &["verify"])["tokens"], 1090);
    assert_eq!(
        run(root, &fleet, &["report"])["by_provider"],
        json!({"unknown":1090})
    );
}

#[tokio::test]
async fn absent_opencode_service_is_missing_and_conflicting_assignments_cannot_claim_it() {
    let temp = tempdir().unwrap();
    let root = temp.path();
    let mut db = database(&root.join("PRIVATE.db")).await;
    row_in(&mut db, "anon", "other", 2000, "openai", Some(3000)).await;
    sqlx::query("UPDATE session_message SET data=json_remove(data,'$.model.providerID')")
        .execute(&mut db)
        .await
        .unwrap();
    for scope in [&[][..], &["--account", "account_a"][..]] {
        run(root, scope, IMPORT);
        let original = run(root, scope, &["explain"]);
        assert_eq!(original["by_provider"], json!({"missing":1080}));
        let id = original["sample"][0]["event"].as_str().unwrap();
        private(
            root,
            "old",
            &format!("[events.{id}]\naccount='account_a'\nbilling='api'\n"),
        );
        private(
            root,
            "new",
            &format!(
                "[events.{id}]\naccount='account_b'\nbilling='credits'\nevidence='observed'\nfrom=3\nuntil=4\n[events.{}]\naccount='typo'\n",
                "a".repeat(64)
            ),
        );
        let result = run(
            root,
            scope,
            &[
                "report",
                "--assignments",
                "old",
                "--preview-assignments",
                "new",
            ],
        );
        let preview = &result["assignment_preview"];
        assert_eq!(preview["unmatched"], 1);
        if scope.is_empty() {
            assert_eq!(
                preview["account_delta"],
                json!({"account_a":-1080,"account_b":1080})
            );
            assert_eq!(
                preview["billing_delta"],
                json!({"api":-1080,"credits":1080})
            );
            assert_eq!(preview["assigned"], 1);
        } else {
            assert_eq!(preview["conflicts"], 1);
            assert_eq!(preview["assigned"], 0);
            assert_eq!(preview["account_delta"]["unknown"], 1080);
        }
        assert_eq!(result["by_model"], original["by_model"]);
        assert_eq!(result["by_provider"], original["by_provider"]);
        assert_eq!(result["groups"], original["groups"]);
        private(
            root,
            "expired",
            &format!("[events.{id}]\naccount='old'\nfrom=1\nuntil=3\n"),
        );
        let expired = run(root, scope, &["report", "--assignments", "expired"]);
        assert_eq!(expired["assigned_events"], 0);
        assert_eq!(expired["assignment_issues"]["outside_interval"], 1);
    }
}

#[tokio::test]
async fn correcting_a_disputed_quantity_does_not_choose_a_provider() {
    for (first, second, expected) in [
        (("openai", 50), ("openrouter", 51), "unknown"),
        (("openrouter", 51), ("openai", 50), "unknown"),
        (("openai", 50), ("openai", 51), "openai"),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let mut db = database(&root.join("PRIVATE.db")).await;
        row_in(&mut db, "same", "other", 2000, first.0, Some(3000)).await;
        for (provider, output) in [first, second] {
            sqlx::query("UPDATE session_message SET data=json_set(data,'$.model.providerID',?,'$.tokens.output',?)")
                .bind(provider).bind(output).execute(&mut db).await.unwrap();
            run(root, &[], IMPORT);
        }
        let disputed = run(root, &[], &["explain"]);
        assert_eq!(disputed["conflicts"], 1);
        let id = disputed["sample"][0]["event"].as_str().unwrap();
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
                "60",
                "--apply",
            ],
        );
        run(root, &[], IMPORT);
        let report = run(root, &[], &["report"]);
        assert_eq!(report["by_provider"], json!({(expected):1090}));
        assert_eq!(report["conflicts"], 0);
        assert_eq!(run(root, &[], &["verify"])["tokens"], 1090);
    }
}

#[tokio::test]
async fn late_service_evidence_preserves_the_quantity_correction() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    for late in [true, false] {
        let scope = ["--account", if late { "after" } else { "before" }];
        let path = root.join(if late { "after.db" } else { "before.db" });
        let mut db = database(&path).await;
        row_in(&mut db, "event", "other", 2000, "openai", Some(3000)).await;
        let import = ["import", "--opencode-db", path.to_str().unwrap()];
        run(root, &scope, &import);
        let report = run(root, &scope, &["explain"]);
        let id = report["sample"][0]["event"].as_str().unwrap();
        let correct = || {
            run(
                root,
                &scope,
                &[
                    "correct",
                    "--event",
                    id,
                    "--revision",
                    "1",
                    "--output",
                    "60",
                    "--apply",
                ],
            );
        };
        if late {
            correct();
            sqlx::query("UPDATE session_message SET data=json_set(data,'$.model.providerID','openrouter','$.tokens.output',51)").execute(&mut db).await.unwrap();
            run(root, &scope, &import);
            run(root, &scope, &import);
            // A mismatched quantity cannot supply or corroborate a route.
            assert_eq!(
                run(root, &scope, &["report"])["by_provider"],
                json!({"openai":1090})
            );
        }
        sqlx::query("UPDATE session_message SET data=json_set(data,'$.model.providerID','openrouter','$.tokens.output',50)").execute(&mut db).await.unwrap();
        run(root, &scope, &import);
        if !late {
            correct();
        }
        let final_view = run(root, &scope, &["explain"]);
        assert_eq!(final_view["by_provider"], json!({"unknown":1090}));
        assert_eq!(final_view["sample"][0]["revision"], 2);
        assert_eq!(final_view["conflicts"], 0);
        let check = run(root, &scope, &["verify"]);
        run(root, &scope, &import);
        assert_eq!(run(root, &scope, &["verify"]), check);
        run(
            root,
            &scope,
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
        let suppressed = run(root, &scope, &["verify"]);
        run(root, &scope, &import);
        assert_eq!(run(root, &scope, &["verify"]), suppressed);
        assert_eq!(suppressed["tokens"], 0);
    }
}

#[tokio::test]
async fn late_provider_fills_a_missing_original_once() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let mut db = database(&root.join("PRIVATE.db")).await;
    row_in(&mut db, "same", "other", 2000, "openai", Some(3000)).await;
    sqlx::query("UPDATE session_message SET data=json_remove(data,'$.model.providerID')")
        .execute(&mut db)
        .await
        .unwrap();
    run(root, &[], IMPORT);
    let report = run(root, &[], &["explain"]);
    let id = report["sample"][0]["event"].as_str().unwrap();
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
            "60",
            "--apply",
        ],
    );
    // A mismatched late copy must never become an accepted original,
    // including when its provider arrives separately.
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.tokens.output',51)")
        .execute(&mut db)
        .await
        .unwrap();
    run(root, &[], IMPORT);
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.model.providerID','openai')")
        .execute(&mut db)
        .await
        .unwrap();
    run(root, &[], IMPORT);
    assert_eq!(
        run(root, &[], &["report"])["by_provider"],
        json!({"missing":1090})
    );
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.tokens.output',50,'$.model.providerID','openai')")
        .execute(&mut db)
        .await
        .unwrap();
    run(root, &[], IMPORT);
    assert_eq!(
        run(root, &[], &["report"])["by_provider"],
        json!({"openai":1090})
    );
    let check = run(root, &[], &["verify"]);
    run(root, &[], IMPORT);
    assert_eq!(run(root, &[], &["verify"]), check);
}
