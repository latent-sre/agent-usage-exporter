use super::*;
use std::io::{BufRead, BufReader};
use std::process::Stdio;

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
    let usage=(1..=31).map(|d|{
        let event=json!({"type":"assistant","timestamp":format!("2026-03-{d:02}T12:00:00Z"),"requestId":format!("r{d}"),"message":{"id":"m","model":"demo","usage":{"input_tokens":400,"cache_read_input_tokens":600,"cache_creation_input_tokens":0,"output_tokens":80}}});
        format!("{event}\n")
    }).collect::<String>();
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
        ],
    );
    assert_eq!(future["financial"]["period_ended"], false);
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
    struct Process(std::process::Child);
    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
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
    let row = json!({"type":"assistant","timestamp":START,"requestId":"r","message":{"id":"m","model":"demo","usage":{"input_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0,"output_tokens":240000000}}});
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
    assert_eq!(preview["effective_at"], 1772236800);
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
