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
