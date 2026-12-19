use super::*;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader};
use std::process::Stdio;

#[path = "../common/process.rs"]
mod guard;
use guard::Process;

const SCOPE: &[&str] = &["--account", "demo"];
const PERIOD: &[&str] = &[
    "--since",
    "2026-03-01",
    "--until",
    "2026-04-01",
    "--statement",
    "bill",
    "--prices",
    "rates",
];
const BILL: &str = r#"version=1
account="demo"
scope="local"
currency="USD"
zone="UTC"
since="2026-03-01"
until="2026-04-01"
entries=[{id="fee",kind="subscription",nano_usd=20000000000},{id="usage",kind="charge",nano_usd=0},{id="credit",kind="credit",nano_usd=0}]
"#;
fn setup(root: &Path) {
    private(root, "bill", BILL);
    private(root, "rates", include_str!("../../examples/prices.toml"));
    fs::write(root.join("source"), "").unwrap();
    run(root, SCOPE, &["import", "--claude", "source"]);
}
fn report(root: &Path) -> Value {
    run(root, &[SCOPE, PERIOD].concat(), &["report"])["financial"].clone()
}

#[tokio::test]
async fn a_closed_month_needs_an_idle_scan_after_period_end_on_every_source() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        -20_000_000_000_i64
    );
    let mut usage = String::new();
    for d in 1..=31 {
        let event = json!({"type":"assistant","timestamp":format!("2026-03-{d:02}T12:00:00Z"),"requestId":format!("r{d}"),"message":{"id":"m","model":"demo","usage":{"input_tokens":400,"cache_read_input_tokens":600,"cache_creation_input_tokens":0,"output_tokens":80}}});
        writeln!(usage, "{event}").unwrap();
    }
    fs::write(root.join("month"), usage).unwrap();
    run(root, SCOPE, &["import", "--claude", "month"]);
    // 31 * (400 * 2500 + 600 * 250 + 80 * 12500) minus a $20 plan.
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        -19_933_350_000_i64
    );
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE aue_sources SET checkpoint=json_set(checkpoint,'$.scan_started',1774998000) WHERE scanned=0").execute(&mut db).await.unwrap();
    db.close().await.unwrap();
    let stale = report(root);
    assert_eq!(stale["scans_after_period"], false);
    assert!(stale["estimate_minus_net_nano_usd"].is_null());
    assert_eq!(
        run(root, SCOPE, &["import", "--claude", "source"])["rows"],
        0
    );
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        -19_933_350_000_i64
    );
    private(
        root,
        "bill",
        &BILL.replace("credit\",nano_usd=0", "credit\",nano_usd=21000000000"),
    );
    assert_eq!(report(root)["net_nano_usd"], -1_000_000_000_i64);
    assert!(report(root)["estimate_to_net_ratio"].is_null());
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        1_066_650_000_i64
    );
    private(root, "bill", &BILL.replace("2026", "2099"));
    let future = run(
        root,
        SCOPE,
        &[
            "report",
            "--since",
            "2099-03-01",
            "--until",
            "2099-04-01",
            "--statement",
            "bill",
            "--budget-nano-usd",
            "1",
        ],
    );
    assert_eq!(future["financial"]["period_ended"], false);
    assert_eq!(future["financial"].get("over_budget"), Some(&Value::Null));
    assert!(future["financial"]["estimate_minus_net_nano_usd"].is_null());
}

#[tokio::test]
async fn api_statement_is_fixed_at_startup_and_cannot_hide_usage() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    let token = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    private(root, "auth", &token);
    assert!(
        !command(root, SCOPE, &["report", "--today", "--statement", "bill"])
            .status
            .success()
    );
    for matches in [true, false] {
        private(
            root,
            "bill",
            &BILL.replace(
                "2026-03-01",
                if matches { "2026-03-01" } else { "2026-03-02" },
            ),
        );
        let mut server = Process(
            Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
                .current_dir(root)
                .args(["api", "--token-file", "auth", "--port", "0"])
                .args(SCOPE)
                .args(PERIOD)
                .args(["--budget-nano-usd", "19000000000"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut url = String::new();
        BufReader::new(server.0.stdout.take().unwrap())
            .read_line(&mut url)
            .unwrap();
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let get = || client.get(url.trim());
        assert_eq!(get().send().await.unwrap().status(), 401);
        private(root, "bill", "account=PRIVATE");
        let reply = get().bearer_auth(&token).send().await.unwrap();
        assert_eq!(reply.status(), 200);
        let body = reply.text().await.unwrap();
        assert!(!body.contains("PRIVATE"));
        let r: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(r["total"]["tokens"], 0);
        assert_eq!(r.get("financial").is_some(), matches);
        if matches {
            assert_eq!(r["financial"]["net_nano_usd"], 20_000_000_000_i64);
            assert_eq!(r["financial"]["over_budget"], true);
        }
    }
}

#[test]
fn covered_zero_agrees_with_the_difference_and_identifies_its_evidence() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    let full = run(root, &[SCOPE, PERIOD].concat(), &["report"]);
    assert_eq!(full["total"]["estimated_nano_usd"], 0);
    let financial = &full["financial"];
    assert_eq!(financial["statement_version"], 1);
    assert_eq!(financial["statement_provenance"], "observed");
    assert_eq!(financial["value_provenance"], "estimated");
    assert_eq!(financial["comparison_provenance"], "calculated");
    assert_eq!(financial["cash_savings_established"], false);
    assert_eq!(financial["estimate_to_net_ratio"], 0.0);
    let id = &financial["statement_fingerprint"];
    assert_eq!(id.as_str().unwrap().len(), 64);
    assert_eq!(*id, report(root)["statement_fingerprint"]);
    private(root, "bill", &BILL.replace("\"fee\"", "\"PRIVATE\""));
    assert_ne!(*id, report(root)["statement_fingerprint"]);
    let other = tempdir().unwrap();
    setup(other.path());
    assert_ne!(*id, report(other.path())["statement_fingerprint"]);
    // Compare an estimated $3,000 with a $200 plan. Never imply cash savings.
    let row = json!({"type":"assistant","timestamp":START,"requestId":"r","message":{"id":"m","model":"demo","usage":{"input_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":240_000_000}}});
    fs::write(root.join("source"), format!("{row}\n")).unwrap();
    run(root, SCOPE, &["import", "--claude", "source"]);
    private(root, "bill", &BILL.replace("20000000000", "200000000000"));
    assert_eq!(report(root)["estimate_to_net_ratio"], 15.0);
    private(root, "bill", &BILL.replace("20000000000", "0"));
    assert!(report(root)["estimate_to_net_ratio"].is_null());
}

#[tokio::test]
async fn retiring_a_missing_source_is_explicit_scoped_and_reversible() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    let name = "PRIVATE-retired.jsonl";
    fs::write(root.join(name), row("before", "2026-02-01T00:00:00Z", 15)).unwrap();
    run(root, SCOPE, &["import", "--claude", name]);
    fs::remove_file(root.join(name)).unwrap();
    // Last pass on February 28 UTC, then the old machine disappeared.
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(root.join("history/ledger.sqlite")),
    )
    .await
    .unwrap();
    sqlx::query("UPDATE aue_sources SET checkpoint=json_set(checkpoint,'$.scan_started',1772236800) WHERE scanned=1").execute(&mut db).await.unwrap();
    db.close().await.unwrap();
    let before = run(root, SCOPE, &["verify"]);
    let full = run(root, &[SCOPE, PERIOD].concat(), &["report"]);
    assert!(full["total"]["estimated_nano_usd"].is_null());
    assert!(full["financial"]["estimate_minus_net_nano_usd"].is_null());
    let selector = ["retire-source", "--claude", name];
    let preview = run(root, SCOPE, &selector);
    assert_eq!(preview["effective_at"], 1_772_236_800);
    assert_eq!(preview["applied"], false);
    assert_eq!(report(root)["scans_after_period"], false);
    let apply = [
        &selector[..],
        &[
            "--apply",
            "--confirm",
            preview["confirmation"].as_str().unwrap(),
        ],
    ]
    .concat();
    assert!(
        !command(root, &["--account", "other"], &apply)
            .status
            .success()
    );
    assert_eq!(run(root, SCOPE, &apply)["applied"], true);
    assert!(!command(root, SCOPE, &apply).status.success());
    assert_eq!(report(root)["retired_sources"], 1);
    // A period crossing the retirement still requires a fresh scan.
    private(root, "bill", &BILL.replace("2026-03-01", "2026-02-01"));
    let earlier = run(
        root,
        SCOPE,
        &[
            "report",
            "--since",
            "2026-02-01",
            "--until",
            "2026-04-01",
            "--statement",
            "bill",
        ],
    );
    assert_eq!(earlier["financial"]["scans_after_period"], false);
    private(root, "bill", BILL);
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        -20_000_000_000_i64
    );
    assert_eq!(run(root, SCOPE, &["verify"]), before);
    // Re-importing a source makes it active, including unfinished content.
    fs::write(root.join(name), "{").unwrap();
    run(root, SCOPE, &["import", "--claude", name]);
    assert_eq!(report(root)["retired_sources"], 0);
    assert!(!command(root, SCOPE, &selector).status.success());
    assert!(report(root)["estimate_minus_net_nano_usd"].is_null());
}

fn comparison_store<'a>(root: &Path, uri: Option<&'a str>) -> Vec<&'a str> {
    let mut store = SCOPE.to_vec();
    if let Some(url) = uri {
        fixture(root);
        store.extend([
            "--postgres-file",
            url,
            "--key-file",
            "key",
            "--installation",
            "a",
        ]);
    }
    private(
        root,
        "bill",
        &BILL.replace("local", if uri.is_some() { "shared" } else { "local" }),
    );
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
[[rates]]
agent="opencode"
provider="openai"
model="gpt-5"
from=0
until=4102444800
nano_usd={input=1,output=1,reasoning=1,cache_read=1,cache_write=1}
"#,
    );
    store
}
fn codex_copy(root: &Path, store: &[&str], name: &str, at: &str, base: Value, end: Value) {
    let snapshot = |time: &str, usage: Value| json!({"timestamp":time,"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":usage}}});
    let header = "{\"type\":\"session_meta\",\"payload\":{\"id\":\"PRIVATE\"}}\n{\"type\":\"turn_context\",\"payload\":{\"model\":\"gpt-5\"}}";
    fs::write(
        root.join(name),
        format!(
            "{header}\n{}\n{}\n",
            snapshot(at, base),
            snapshot("2026-03-01T00:02:00Z", end)
        ),
    )
    .unwrap();
    run(root, store, &["import", "--codex", name]);
}

#[test]
fn one_unchanged_counter_cannot_prove_zero_usage() {
    for (base, end, known_zero) in [
        (
            json!({"total_tokens":0,"input_tokens":0}),
            json!({"input_tokens":0,"output_tokens":10}),
            false,
        ),
        (
            json!({"total_tokens":0,"output_tokens":0}),
            json!({"input_tokens":40,"output_tokens":0}),
            false,
        ),
        (
            json!({"input_tokens":0,"output_tokens":0}),
            json!({"input_tokens":0,"total_tokens":10}),
            false,
        ),
        (
            json!({"total_tokens":0}),
            json!({"input_tokens":0,"output_tokens":0}),
            true,
        ),
        (
            json!({"input_tokens":0,"output_tokens":0}),
            json!({"input_tokens":0,"output_tokens":0,"reasoning_output_tokens":0}),
            true,
        ),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let store = comparison_store(root, None);
        codex_copy(root, &store, "sparse", "2026-03-01T00:01:00Z", base, end);
        let r = run(root, &[&store[..], PERIOD].concat(), &["report"]);
        assert_eq!(
            r["financial"]["unresolved_baselines"],
            u64::from(!known_zero)
        );
        let difference = &r["financial"]["estimate_minus_net_nano_usd"];
        if known_zero {
            assert_eq!(difference, -20_000_000_000_i64);
        } else {
            assert!(difference.is_null());
        }
    }
}

fn sparse_comparison(uri: Option<&str>) {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let store = comparison_store(root, uri);
    let end = json!({"input_tokens":40,"output_tokens":10});
    codex_copy(
        root,
        &store,
        "sparse",
        "2026-03-01T00:01:00Z",
        json!({"total_tokens":0}),
        end.clone(),
    );
    let compare = || run(root, &[&store[..], PERIOD].concat(), &["report"]);
    for _ in 0..2 {
        let r = compare();
        assert_eq!(r["financial"]["unresolved_baselines"], 1);
        assert!(r["total"]["estimated_nano_usd"].is_null());
        assert!(r["financial"]["estimate_minus_net_nano_usd"].is_null());
        run(root, &store, &["import", "--codex", "sparse"]);
    }
    codex_copy(
        root,
        &store,
        "full",
        "2026-03-01T00:01:00Z",
        json!({"input_tokens":0,"output_tokens":0}),
        end,
    );
    let r = compare();
    assert_eq!(r["total"]["tokens"], 50);
    assert_eq!(r["financial"]["unresolved_baselines"], 0);
    assert_eq!(
        r["financial"]["estimate_minus_net_nano_usd"],
        -19_999_999_940_i64
    );
}

fn corrected_boundary(uri: Option<&str>) {
    for correction_first in [true, false] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        let store = comparison_store(root, uri);
        let supply = |name, time| {
            codex_copy(
                root,
                &store,
                name,
                time,
                json!({"input_tokens":0,"output_tokens":0,"total_tokens":0}),
                json!({"input_tokens":40,"output_tokens":10,"total_tokens":50}),
            );
        };
        supply("first", "2026-03-01T00:01:00Z");
        let event = run(root, &store, &["explain"]);
        let id = event["sample"][0]["event"].as_str().unwrap();
        let correct = || {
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
                    "20",
                    "--apply",
                ],
            )
        };
        if correction_first {
            correct();
        }
        supply("second", "2026-02-28T23:59:00Z");
        if !correction_first {
            correct();
        }
        let r = run(root, &[&store[..], PERIOD].concat(), &["explain"]);
        assert_eq!(r["financial"]["uncertain_intervals"], 1);
        assert_eq!(r["sample"][0]["revision"], 2);
        assert_eq!(r["total"]["tokens"], 60);
        assert_eq!(
            r["financial"]["difference_min_nano_usd"],
            -20_000_000_000_i64
        );
        assert_eq!(
            r["financial"]["difference_max_nano_usd"],
            -19_999_999_920_i64
        );
        assert!(r["financial"]["estimate_minus_net_nano_usd"].is_null());
        assert_eq!(run(root, &store, &["verify"])["tokens"], 60);
    }
}

async fn reopened_step(uri: Option<&str>) {
    use super::opencode::source::*;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let store = comparison_store(root, uri);
    let mut db = database(&root.join("oc.db")).await;
    let at = 1_772_323_200_000_i64;
    row_in(&mut db, "step", "other", at, "openai", Some(at + 100)).await;
    let import = || run(root, &store, &["import", "--opencode-db", "oc.db"]);
    import();
    // The same assistant ID is reused for a new step in the same second.
    sqlx::query("UPDATE session_message SET time_created=time_created+200, data=json_set(data,'$.time.created',time_created+200,'$.time.completed',NULL)").execute(&mut db).await.unwrap();
    assert_eq!(import()["unfinished"], 1);
    let compare = || run(root, &[&store[..], PERIOD].concat(), &["report"]);
    for _ in 0..2 {
        let r = compare();
        assert_eq!(r["financial"]["unsettled_usage"], true);
        assert!(r["financial"]["estimate_minus_net_nano_usd"].is_null());
        import();
    }
    // A copied old completion paired with the new creation time is
    // impossible, even though both timestamps round to the same second.
    sqlx::query("UPDATE session_message SET data=json_set(data,'$.time.completed',time_created-1)")
        .execute(&mut db)
        .await
        .unwrap();
    let impossible = import();
    assert_eq!(impossible["invalid"], 1);
    assert_eq!(impossible["conflicts"], 0);
    assert_eq!(compare()["financial"]["unsettled_usage"], true);
    // Returning an older settled snapshot must not clear the pending start.
    sqlx::query("UPDATE session_message SET time_created=time_created-200, data=json_set(data,'$.time.created',time_created-200,'$.time.completed',time_created-100)").execute(&mut db).await.unwrap();
    import();
    assert_eq!(compare()["financial"]["unsettled_usage"], true);
}

async fn dated_exclusions(uri: Option<&str>) {
    use super::opencode::source::*;
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let store = comparison_store(root, uri);
    let mut db = database(&root.join("oc.db")).await;
    let march = 1_772_323_200_000_i64;
    let april = march + 31 * 86400 * 1000;
    row_in(
        &mut db,
        "feb",
        "other",
        march - 20_000,
        "openai",
        Some(march - 10_000),
    )
    .await;
    row_in(
        &mut db,
        "mar",
        "other",
        march + 1000,
        "openai",
        Some(march + 2000),
    )
    .await;
    let import = || {
        run(
            root,
            &store,
            &[
                "import",
                "--opencode-db",
                "oc.db",
                "--since",
                "2026-03-01",
                "--until",
                "2026-04-01",
            ],
        )
    };
    let compare = || run(root, &[&store[..], PERIOD].concat(), &["report"]);
    for _ in 0..2 {
        assert_eq!(import()["outside_window"], 1);
        let r = compare();
        assert_eq!(r["total"]["tokens"], 1080);
        assert_eq!(r["financial"]["comparison_gaps"], json!([]));
        assert_eq!(
            r["financial"]["estimate_minus_net_nano_usd"],
            -19_999_998_920_i64
        );
    }
    row_in(
        &mut db,
        "cross",
        "other",
        april - 2000,
        "openai",
        Some(april + 2000),
    )
    .await;
    assert_eq!(import()["outside_window"], 2);
    assert_eq!(
        compare()["financial"]["comparison_gaps"],
        json!(["unbounded_exclusions"])
    );
}

#[test]
fn internal_rate_change_or_gap_withholds_the_statement() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let store = comparison_store(root, None);
    let snapshot = |day, n| {
        json!({"timestamp":format!("2026-03-{day:02}T00:00:00Z"),
        "type":"event_msg","payload":{"type":"token_count","info":{
            "total_token_usage":{"input_tokens":n,"output_tokens":n}}}})
    };
    let header = r#"{"type":"session_meta","payload":{"id":"PRIVATE"}}
{"type":"turn_context","payload":{"model":"gpt-5"}}"#;
    fs::write(
        root.join("session"),
        format!("{header}\n{}\n{}\n", snapshot(2, 0), snapshot(20, 10)),
    )
    .unwrap();
    run(root, &store, &["import", "--codex", "session"]);
    // 10 input and 10 output tokens at one and two nanodollars.
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        -19_999_999_970_i64
    );
    let rates = fs::read_to_string(root.join("rates")).unwrap();
    let change = 1_773_100_800; // March 10 UTC
    let later = rates.replacen("from=0", &format!("from={change}"), 1);
    let earlier = format!(
        r#"
[[rates]]
agent="codex"
model="gpt-5"
from=0
until={change}
nano_usd={{input_inclusive=2,output_inclusive=3}}
"#
    );
    for book in [&later, &format!("{later}{earlier}")] {
        private(root, "rates", book);
        let r = run(root, &[SCOPE, PERIOD].concat(), &["report"]);
        assert_eq!(r["total"]["tokens"], 20);
        let f = &r["financial"];
        assert_eq!(f["uncertain_intervals"], 0);
        assert_eq!(f["comparison_gaps"], json!(["unpriced_interval"]));
        for field in [
            "estimate_minus_net_nano_usd",
            "difference_min_nano_usd",
            "difference_max_nano_usd",
            "estimate_to_net_ratio",
        ] {
            assert!(f[field].is_null(), "{field}");
        }
    }
}

#[test]
#[ignore = "requires a disposable PostgreSQL cluster"]
fn migration_retains_missing_scanner_provenance_in_both_directions() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    let pg = comparison_store(root, Some(&uri));
    let local = [
        "--account",
        "demo",
        "--key-file",
        "key",
        "--installation",
        "a",
    ];
    private(root, "rates", include_str!("../../examples/prices.toml"));
    let event = json!({"type":"assistant","timestamp":START,"requestId":"r","message":{"model":"demo","id":"m",
        "usage":{"input_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":80}}});
    fs::write(root.join("origin"), format!("{event}\ninvalid\n")).unwrap();
    assert_eq!(
        run(root, &local, &["import", "--claude", "origin"])["invalid"],
        1
    );
    fs::write(root.join("clean"), "").unwrap();
    let scan = ["import", "--claude", "clean"];
    run(root, &pg, &scan);
    let compare = |store: &[&str]| run(root, &[store, PERIOD].concat(), &["report"]);
    run(root, &pg, &["migrate", "--to", "postgres"]);
    assert_eq!(
        compare(&pg)["financial"]["estimate_minus_net_nano_usd"],
        -20_000_000_000_i64
    );
    let check = |r: Value| {
        assert_eq!(r["total"]["tokens"], 80);
        assert_eq!(r["total"]["estimated_nano_usd"], 1_000_000);
        assert_eq!(r["financial"]["scanner_evidence_available"], false);
        assert_eq!(
            r["financial"]["comparison_gaps"],
            json!(["missing_scanner_evidence"])
        );
        assert!(r["financial"]["estimate_minus_net_nano_usd"].is_null());
    };
    for _ in 0..2 {
        assert_eq!(
            run(root, &pg, &["migrate", "--to", "postgres", "--apply"])["matched"],
            true
        );
        run(root, &pg, &scan);
        check(compare(&pg));
    }
    let dest = ["--history-dir", "restored"];
    run(
        root,
        &pg,
        &[
            "migrate",
            "--to",
            "sqlite",
            "--apply",
            "--history-dir",
            "restored",
        ],
    );
    private(root, "bill", BILL);
    let restored = [&local[..], &dest[..]].concat();
    run(root, &restored, &scan);
    check(compare(&restored));
}

#[test]
fn sparse_comparison_stays_unknown_until_reconciled() {
    sparse_comparison(None);
}
#[test]
fn corrected_boundary_preserves_earliest_start() {
    corrected_boundary(None);
}
#[tokio::test]
async fn reopened_step_needs_its_own_completion() {
    reopened_step(None).await;
}
#[tokio::test]
async fn dated_exclusions_respect_the_billing_window() {
    dated_exclusions(None).await;
}

#[tokio::test]
#[ignore = "requires a disposable PostgreSQL cluster"]
async fn shared_statement_boundaries() {
    let url = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    let uri = Some(url.as_str());
    sparse_comparison(uri);
    corrected_boundary(uri);
    reopened_step(uri).await;
    dated_exclusions(uri).await;
}

fn claude_fragment(stamp: &str, n: u32) -> String {
    let mut event: Value = serde_json::from_str(&row("one-message", stamp, n)).unwrap();
    event["message"]["usage"]["cache_creation_input_tokens"] = json!(0);
    format!("{event}\n")
}

fn correct_fragment(root: &Path, store: &[&str]) -> Value {
    let explanation = run(root, store, &["explain"]);
    let id = explanation["sample"][0]["event"].as_str().unwrap();
    run(
        root,
        store,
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
    )
}

#[test]
fn claude_fragments_count_once_and_preserve_both_sides_of_a_boundary() {
    let before = "2026-02-28T23:59:59Z";
    let after = "2026-03-01T00:00:03Z";
    for stamps in [[before, after], [after, before]] {
        for correct_first in [false, true] {
            let tmp = tempdir().unwrap();
            let root = tmp.path();
            setup(root);
            let ingest = |i: usize| {
                let name = format!("fragment{i}");
                fs::write(root.join(&name), claude_fragment(stamps[i], 80)).unwrap();
                run(root, SCOPE, &["import", "--claude", &name])
            };
            assert_eq!(ingest(0)["accepted"], 1);
            if correct_first {
                correct_fragment(root, SCOPE);
            }
            let next = ingest(1);
            assert_eq!(next["conflicts"], 0, "{next}");
            assert_eq!(ingest(1)["rows"], 0);
            if !correct_first {
                correct_fragment(root, SCOPE);
            }
            assert_eq!(run(root, SCOPE, &["verify"])["tokens"], 1090);
            let full = run(root, &[SCOPE, PERIOD].concat(), &["report"]);
            assert_eq!(full["total"]["events"], 1);
            assert_eq!(full["total"]["tokens"], 1090);
            let bill = &full["financial"];
            assert_eq!(bill["uncertain_intervals"], 1, "{full}");
            assert!(bill["estimate_minus_net_nano_usd"].is_null());
            assert_eq!(bill["difference_min_nano_usd"], -20_000_000_000i64);
            assert_eq!(bill["difference_max_nano_usd"], -19_997_725_000i64);
            assert_eq!(
                run(root, SCOPE, &["report", "--until", "2026-03-01"])["total"]["tokens"],
                0
            );
        }
    }
}

#[test]
fn claude_fragments_require_agreement_and_consistent_pricing() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    let lines = [
        claude_fragment("2026-03-08T05:59:59Z", 80),
        claude_fragment("2026-03-08T06:00:01Z", 80),
        claude_fragment(START, 80),
    ]
    .concat();
    fs::write(root.join("first"), lines).unwrap();
    let import = run(root, SCOPE, &["import", "--claude", "first"]);
    assert_eq!(import["accepted"], 1);
    assert_eq!(import["repeats"], 2);
    assert_eq!(run(root, SCOPE, &["verify"])["tokens"], 1080);
    assert_eq!(
        report(root)["estimate_minus_net_nano_usd"],
        -19_997_850_000i64
    );
    let rates = include_str!("../../examples/prices.toml").replace("from = 0", "from = 1772949600");
    private(root, "rates", &rates);
    let bill = report(root);
    assert!(bill["estimate_minus_net_nano_usd"].is_null(), "{bill}");
    assert_eq!(bill["comparison_gaps"], json!(["unpriced_interval"]));
    fs::write(
        root.join("change"),
        claude_fragment("2026-03-08T06:00:02Z", 81),
    )
    .unwrap();
    assert_eq!(
        run(root, SCOPE, &["import", "--claude", "change"])["conflicts"],
        1
    );
    assert_eq!(run(root, SCOPE, &["verify"])["tokens"], 0);
}

#[test]
fn claude_fragments_do_not_infer_a_time_or_ignore_a_model_change() {
    for other in [
        claude_fragment(START, 80).replace(&format!(r#""timestamp":"{START}","#), ""),
        claude_fragment("2026-03-08T06:01:00Z", 80).replace("demo", "different"),
    ] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::write(root.join("fragments"), claude_fragment(START, 80) + &other).unwrap();
        assert_eq!(
            run(root, SCOPE, &["import", "--claude", "fragments"])["conflicts"],
            1
        );
        assert_eq!(run(root, SCOPE, &["verify"])["tokens"], 0);
    }
}

#[test]
#[ignore = "requires AUE_TEST_POSTGRES_FILE pointing to a disposable PostgreSQL database"]
fn claude_fragments_keep_the_later_date_across_replicas() {
    let uri = std::env::var("AUE_TEST_POSTGRES_FILE").unwrap();
    for sync_first in [false, true] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fixture(root);
        let remote = [
            "--postgres-file",
            &uri,
            "--account",
            "demo",
            "--key-file",
            "key",
            "--installation",
            "a",
        ];
        let mut local = remote.to_vec();
        local[7] = "b";
        local.push("--hybrid");
        fs::write(
            root.join("early"),
            claude_fragment("2026-02-28T23:59:59Z", 80),
        )
        .unwrap();
        fs::write(root.join("late"), claude_fragment(START, 80)).unwrap();
        run(root, &local, &["import", "--claude", "early"]);
        correct_fragment(root, &local);
        let sync = || run(root, &local, &["sync", "--batch-size", "1"]);
        let import = || run(root, &remote, &["import", "--claude", "late"]);
        if sync_first {
            sync();
            import();
        } else {
            import();
            sync();
        }
        assert_eq!(sync()["acknowledged"], 0);
        assert_eq!(run(root, &remote, &["verify"])["tokens"], 1090);
        assert_eq!(
            run(root, &remote, &["report", "--since", "2026-03-01"])["total"]["tokens"],
            1090
        );
        assert_eq!(
            run(root, &remote, &["report", "--until", "2026-03-01"])["total"]["tokens"],
            0
        );
    }
}

#[test]
fn correcting_a_disputed_claude_quantity_does_not_resolve_the_date() {
    let first = claude_fragment("2026-02-28T23:59:59Z", 80);
    let second = claude_fragment("2026-03-01T00:00:03Z", 81);
    for lines in [format!("{first}{second}"), format!("{second}{first}")] {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        setup(root);
        fs::write(root.join("both"), lines).unwrap();
        assert_eq!(
            run(root, SCOPE, &["import", "--claude", "both"])["conflicts"],
            1
        );
        let output = correct_fragment(root, SCOPE);
        assert_eq!(run(root, SCOPE, &["verify"])["tokens"], 1090);
        let bill = report(root);
        assert_eq!(bill["uncertain_intervals"], 1);
        assert!(bill["estimate_minus_net_nano_usd"].is_null());
        assert_eq!(output["at"], 1_772_323_203);
    }
}

#[test]
fn budget_uses_closed_net_statement_and_preserves_unknown() {
    let tmp = tempdir().unwrap();
    let root = tmp.path();
    setup(root);
    let check = |limit: &str| {
        run(
            root,
            &[SCOPE, PERIOD].concat(),
            &["report", "--budget-nano-usd", limit],
        )["financial"]
            .clone()
    };
    assert!(report(root).get("over_budget").is_none());
    assert_eq!(check("20000000000")["over_budget"], false);
    assert_eq!(check("19999999999")["over_budget"], true);
    private(
        root,
        "bill",
        &BILL.replace("credit\",nano_usd=0", "credit\",nano_usd=21000000000"),
    );
    assert_eq!(check("0")["over_budget"], false);
    private(
        root,
        "bill",
        &BILL.replace(",{id=\"credit\",kind=\"credit\",nano_usd=0}", ""),
    );
    assert_eq!(check("1").get("over_budget"), Some(&Value::Null));
    assert!(
        !command(root, SCOPE, &["report", "--budget-nano-usd", "1"])
            .status
            .success()
    );
}
