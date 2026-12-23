use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
    time::Duration,
};

#[path = "common/process.rs"]
mod guard;
use guard::Process;

fn run(dir: &Path, args: &[&str]) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    for bytes in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE"));
    }
    result
}

fn listener(root: &Path, args: &[&str]) -> (Process, String) {
    let mut server = Process(
        Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(root)
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    assert!(url.starts_with("http://127.0.0.1:"));
    (server, url)
}

async fn check_live_dashboard(url: &str, token: &str, source: &Path) {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let status = |route: &str| client.get(url.replace("metrics", route));
    let page = status("").send().await.unwrap();
    assert_eq!(page.status(), 200);
    assert!(
        page.headers()["content-security-policy"]
            .to_str()
            .unwrap()
            .contains("frame-ancestors 'none'")
    );
    let html = page.text().await.unwrap();
    assert!(html.contains("autocomplete=\"one-time-code\"") && !html.contains(token));
    assert!(html.contains("data-mode=\"live\""));
    let routes = ["api/v1/usage/live", "api/v1/activity"];
    for route in routes {
        assert_eq!(status(route).send().await.unwrap().status(), 401);
        assert_eq!(
            status(&format!("{route}?scope=other"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status(),
            400
        );
    }
    assert_eq!(status("healthz").send().await.unwrap().status(), 200);
    assert_eq!(status("metrics").send().await.unwrap().status(), 401);
    assert_eq!(
        status("metrics")
            .bearer_auth("PRIVATE")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    for expected in [200, 503] {
        if expected == 503 {
            fs::remove_file(source).unwrap();
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while status("readyz").send().await.unwrap().status() != expected {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        for route in routes {
            let live = status(route)
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .error_for_status()
                .unwrap();
            assert_eq!(live.headers()["cache-control"], "no-store");
            let body = live.text().await.unwrap();
            assert!(!body.contains("PRIVATE") && !body.contains(token));
            let snapshot: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(snapshot["scope"], "process");
            assert_eq!(
                snapshot["quality"],
                if expected == 200 {
                    "readers_up"
                } else {
                    "partial"
                }
            );
            assert!(snapshot["observed_at"].as_u64().unwrap() > 0);
            assert_eq!(snapshot["classified_tokens"], serde_json::Value::Null);
            assert_eq!(snapshot["unclassified_tokens"], serde_json::Value::Null);
        }
        let data = status("metrics")
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!data.contains("PRIVATE") && !data.contains(token));
        assert!(data.contains(&format!(
            "ai_collector_up{{agent=\"claude\"}} {}",
            u8::from(expected == 200)
        )));
    }
}

#[tokio::test]
async fn private_configuration_diagnostics_and_scrape() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("profile");
    fs::create_dir(&root).unwrap();
    let path = root.join("config.toml");
    let config = ["--config", "profile/config.toml"];
    let init = ["init", config[0], config[1], "--claude", "PRIVATE.jsonl"];
    assert!(run(dir.path(), &init).status.success());
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let original = fs::read_to_string(&path).unwrap();
    assert!(!run(dir.path(), &init).status.success());
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let doctor = ["doctor", config[0], config[1]];
    assert!(!run(dir.path(), &doctor).status.success());
    let source = root.join("PRIVATE.jsonl");
    fs::write(&source, "").unwrap();
    assert!(run(dir.path(), &doctor).status.success());
    assert!(!root.join("state").exists());
    let schema = run(dir.path(), &["config-schema"]);
    let schema: serde_json::Value = serde_json::from_slice(&schema.stdout).unwrap();
    assert_eq!(schema["additionalProperties"], false);
    let token = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    let credentials = root.join("credentials");
    fs::create_dir(&credentials).unwrap();
    let auth = credentials.join("auth");
    fs::write(&auth, &token).unwrap();
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
    let rejected = run(
        dir.path(),
        &["serve", "--dashboard", "--claude", "profile/PRIVATE.jsonl"],
    );
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("private scrape token"));
    let settings = format!(
        "scrape_token_file='credentials/auth'\n{}",
        original
            .replace("dashboard = false", "dashboard = true")
            .replace("port = 9108", "port = 0")
            .replace("poll_ms = 1000", "poll_ms = 50")
    );
    fs::write(&path, &settings).unwrap();
    // A protected parent may allow traversal without directory listing.
    fs::set_permissions(&credentials, fs::Permissions::from_mode(0o100)).unwrap();
    let result = run(dir.path(), &doctor);
    fs::set_permissions(&credentials, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.status.success());
    let (_server, url) = listener(dir.path(), &["serve", config[0], config[1]]);
    check_live_dashboard(url.trim(), &token, &source).await;
    assert!(root.join("state/live.sqlite").is_file());
}

#[test]
fn invalid_configuration_fails_closed_without_writing_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join("exporter.toml");
    assert!(run(root, &["init"]).status.success());
    for extra in [
        "PRIVATE = 1",
        "agy_quota_dir = 'limits'",
        "agy_quota_dir = 'state'\n[watch]\nagy_root = 'logs'",
        "agy_quota_dir = 'limits'\nclaude_quota_dir = 'limits'\n[watch]\nagy_root = 'logs'",
        "version = 999",
        "otlp_http = 9108",
        "otlp_http = 4999\nreceive_grpc = 4999",
        "poll_ms = 0",
        "receive_http = 4318",
        "queue_points = 32",
        "scrape_token_file = 'missing'",
    ] {
        fs::write(
            &path,
            format!("{extra}\n[sources]\nclaude = ['PRIVATE.jsonl']\n"),
        )
        .unwrap();
        assert!(
            !run(root, &["serve", "--config", "exporter.toml"])
                .status
                .success()
        );
    }
    assert!(!root.join("state").exists());
    fs::write(&path, "[sources]\nclaude = ['PRIVATE.jsonl']\n").unwrap();
    assert!(
        !run(
            root,
            &["serve", "--config", "exporter.toml", "--port", "9099"]
        )
        .status
        .success()
    );
    fs::write(root.join("PRIVATE.jsonl"), "").unwrap();
    symlink(&path, root.join("link")).unwrap();
    assert!(!run(root, &["doctor", "--config", "link"]).status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!run(root, &["doctor"]).status.success());
}

#[test]
fn refuses_symlink_ancestors_for_state_and_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let real = root.join("PRIVATE");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("source"), "").unwrap();
    symlink(&real, root.join("alias")).unwrap();
    assert!(
        !run(root, &["discover", "--claude", "alias/source"])
            .status
            .success()
    );
    // A reserved scrape port also forces an unsafe implementation to terminate.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let out = run(
        root,
        &[
            "serve",
            "--claude",
            "PRIVATE/source",
            "--state-dir",
            "alias/state",
            "--port",
            &port,
        ],
    );
    assert!(!out.status.success() && !real.join("state").exists());
}

async fn check_history_dashboard(url: &str, token: &str) {
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let home = url.strip_suffix("/api/v1/usage/daily").unwrap();
    for asset in ["/", "/app.js", "/app.css"] {
        let page = client.get(format!("{home}{asset}")).send().await.unwrap();
        assert_eq!(page.status(), 200);
        assert!(
            page.headers()["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("frame-ancestors 'none'")
        );
        let text = page.text().await.unwrap();
        assert!(!text.contains(token) && !text.contains("PRIVATE"));
        if asset == "/" {
            assert!(text.contains(r#"data-mode="history""#));
        }
    }
    assert_eq!(client.get(url).send().await.unwrap().status(), 401);
    assert_eq!(
        client
            .get(url)
            .bearer_auth("PRIVATE")
            .send()
            .await
            .unwrap()
            .status(),
        401
    );
    assert_eq!(
        client
            .get(format!("{url}?account=b"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
    assert_eq!(
        client
            .post(url)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        405
    );
    let response = client
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(response.headers()["cache-control"], "no-store");
    let raw = response.text().await.unwrap();
    assert!(!raw.contains("PRIVATE") && !raw.contains(token));
    let report: serde_json::Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(report["total"]["tokens"], 80);
    assert_eq!(report["detail"][0]["usage"]["tokens"], 80);
    assert_eq!(report["detail_truncated"], false);
    assert_eq!(report["corrected_events"], 0);
    assert!(report["oldest_pending_seconds"].is_null());
    assert!(report.get("sample").is_none());
}

#[tokio::test]
async fn fixed_scope_report_api_rejects_overrides_and_writes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bytes = run(root, &["openapi"]);
    let doc: serde_json::Value = serde_json::from_slice(&bytes.stdout).unwrap();
    assert_eq!(doc["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        doc["paths"]["/api/v1/usage/daily"]["get"]["operationId"],
        "dailyUsage"
    );
    for route in ["/api/v1/usage/live", "/api/v1/activity", "/api/v1/sessions"] {
        assert_eq!(
            doc["paths"][route]["get"]["security"][0]["scrapeToken"],
            serde_json::json!([])
        );
    }
    assert_eq!(
        doc["components"]["schemas"]["Report"]["properties"]["detail"]["maxItems"],
        256
    );
    for (scope, amount) in [("a", 80), ("b", 900)] {
        let row = serde_json::json!({"type":"assistant","requestId":"PRIVATE","timestamp":"2026-03-08T09:00:00Z","message":{"id":"PRIVATE","model":"demo","usage":{"output_tokens":amount}}});
        fs::write(root.join(scope), format!("{row}\n")).unwrap();
        assert!(
            run(root, &["import", "--account", scope, "--claude", scope])
                .status
                .success()
        );
    }
    let token = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    let auth = root.join("auth");
    fs::write(&auth, &token).unwrap();
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
    let base = [
        "api",
        "--account",
        "a",
        "--token-file",
        "auth",
        "--port",
        "0",
        "--since",
        "2026-03-08",
    ];
    assert!(!run(root, &base).status.success());
    assert!(
        !run(root, &["report", "--workloads", "--format", "csv"])
            .status
            .success()
    );
    let db = root.join("history/ledger.sqlite");
    let before = fs::read(&db).unwrap();
    let (_server, url) = listener(
        root,
        &[
            base.as_slice(),
            &["--until", "2026-03-09", "--dashboard", "--workloads"],
        ]
        .concat(),
    );
    check_history_dashboard(url.trim(), &token).await;
    assert_eq!(fs::read(db).unwrap(), before);
}

#[test]
fn passive_preview_and_guarded_rollback_preserve_managed_settings() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    for file in ["settings.json", "managed-settings.json"] {
        fs::write(
            root.join(file),
            r#"{"statusLine":{"type":"command","command":"PRIVATE"}}"#,
        )
        .unwrap();
    }
    fs::write(root.join("PRIVATE.jsonl"), "").unwrap();
    assert!(run(root, &["init"]).status.success());
    let config = root.join("exporter.toml");
    let old = fs::read(&config).unwrap();
    let mut args = vec![
        "configure",
        "claude",
        "--source",
        "PRIVATE.jsonl",
        "--dry-run",
    ];
    assert!(run(root, &args).status.success());
    assert_eq!(fs::read(&config).unwrap(), old);
    args[4] = "--apply";
    assert!(run(root, &args).status.success());
    assert!(run(root, &["doctor"]).status.success());
    let installed = fs::read_to_string(&config).unwrap();
    let restore = ["configure", "claude", "--rollback", "--apply"];
    let edited = format!("# new edit\n{installed}");
    fs::write(&config, &edited).unwrap();
    assert!(!run(root, &restore).status.success());
    assert_eq!(fs::read_to_string(&config).unwrap(), edited);
    fs::write(&config, &installed).unwrap();
    assert!(run(root, &restore).status.success());
    assert_eq!(fs::read(&config).unwrap(), old);
    for file in ["settings.json", "managed-settings.json"] {
        assert_eq!(
            fs::read_to_string(root.join(file)).unwrap(),
            r#"{"statusLine":{"type":"command","command":"PRIVATE"}}"#
        );
    }
}

#[tokio::test]
async fn doctor_rejects_an_unknown_live_schema_before_any_upgrade() {
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("input"), "").unwrap();
    assert!(run(root, &["init", "--claude", "input"]).status.success());
    let state = root.join("state");
    fs::create_dir(&state).unwrap();
    fs::set_permissions(&state, fs::Permissions::from_mode(0o700)).unwrap();
    let file = state.join("live.sqlite");
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&file)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    sqlx::raw_sql("CREATE TABLE settings(version INTEGER,secret BLOB); INSERT INTO settings VALUES(777,zeroblob(32));").execute(&mut db).await.unwrap();
    db.close().await.unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let original = fs::read(&file).unwrap();
    assert!(!run(root, &["doctor"]).status.success());
    assert!(
        !run(root, &["serve", "--config", "exporter.toml"])
            .status
            .success()
    );
    assert_eq!(fs::read(&file).unwrap(), original);
}

#[test]
fn opt_in_discovery_and_root_selection_use_the_same_private_profile() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    let cli = |args: &[&str], custom: &Path, success: bool| {
        let result = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("CODEX_HOME", custom)
            .args(args)
            .output()
            .unwrap();
        for bytes in [&result.stdout, &result.stderr] {
            assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE"));
        }
        assert_eq!(result.status.success(), success, "{args:?}");
        String::from_utf8(result.stdout).unwrap()
    };
    let custom = root.join("PRIVATE");
    let discover = ["discover", "--defaults"];
    assert_eq!(
        cli(&discover, &custom, true)
            .matches("status=missing")
            .count(),
        3
    );
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    fs::create_dir_all(custom.join("sessions")).unwrap();
    fs::create_dir_all(root.join(".claude/projects/PRIVATE")).unwrap();
    fs::write(
        root.join(".claude/projects/PRIVATE/PRIVATE.jsonl"),
        "PRIVATE",
    )
    .unwrap();
    fs::create_dir_all(root.join(".gemini/antigravity-cli")).unwrap();
    symlink(&custom, root.join(".gemini/antigravity-cli/brain")).unwrap();
    let report = cli(&discover, &custom, true);
    assert!(report.contains("claude status=found files=1"));
    assert!(report.contains("codex status=empty files=0"));
    assert!(report.contains("agy status=unavailable"));
    assert!(cli(&discover, Path::new("PRIVATE"), true).contains("codex status=unavailable"));
    cli(
        &["discover", "--defaults", "--claude", "PRIVATE"],
        &custom,
        false,
    );
    cli(&["init", "--watch", "agy"], &custom, false);
    cli(&["init", "--watch", "codex"], Path::new("PRIVATE"), false);
    cli(
        &["init", "--watch", "claude", "--claude", "x"],
        &custom,
        false,
    );
    assert!(!root.join("exporter.toml").exists());
    cli(&["init", "--watch", "claude"], &custom, true);
    let config = root.join("exporter.toml");
    let original = fs::read_to_string(&config).unwrap();
    assert!(original.contains("claude_root"));
    assert!(!original.contains("codex_root"));
    cli(&["configure", "codex", "--watch"], &custom, true);
    assert_eq!(fs::read_to_string(&config).unwrap(), original);
    cli(&["configure", "codex", "--watch", "--apply"], &custom, true);
    let changed = fs::read_to_string(&config).unwrap();
    assert!(changed.contains(custom.join("sessions").to_str().unwrap()));
    let doctor = cli(&["doctor"], Path::new("different"), true);
    assert!(doctor.contains("codex root readable=true files=0"));
    fs::remove_dir(custom.join("sessions")).unwrap();
    assert!(cli(&["doctor"], &custom, false).contains("codex root readable=false status=missing"));
    cli(
        &["configure", "codex", "--rollback", "--apply"],
        &custom,
        true,
    );
    assert_eq!(fs::read_to_string(config).unwrap(), original);
    assert!(!root.join("state").exists());
}

#[test]
fn multi_agent_setup_respects_overrides_and_the_live_selection_rules() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let custom = root.join("PRIVATE");
    let transcript = root.join(".gemini/antigravity-cli/brain/PRIVATE/.system_generated/logs");
    fs::create_dir_all(&transcript).unwrap();
    fs::write(transcript.join("transcript.jsonl"), "PRIVATE").unwrap();
    fs::write(transcript.join("extra.jsonl"), "PRIVATE").unwrap();
    fs::create_dir_all(custom.join("projects")).unwrap();
    fs::write(custom.join("projects/data.jsonl"), "PRIVATE").unwrap();
    fs::create_dir_all(root.join(".codex/archived_sessions")).unwrap();
    fs::write(root.join(".codex/archived_sessions/PRIVATE.jsonl"), "").unwrap();
    let cli = |args: &[&str]| {
        let result = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
            .current_dir(root)
            .env_clear()
            .env("HOME", root)
            .env("CLAUDE_CONFIG_DIR", &custom)
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success());
        assert_eq!(result.stderr, [] as [u8; 0]);
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(!text.contains("PRIVATE") && !text.contains(root.to_str().unwrap()));
        text
    };
    let report = cli(&["discover", "--defaults"]);
    assert!(report.contains("claude status=found files=1"));
    assert!(report.contains("codex status=missing"));
    assert!(report.contains("agy status=found files=1"));
    cli(&["init", "--watch", "agy", "--watch", "claude"]);
    let doctor = cli(&["doctor"]);
    assert!(doctor.contains("claude root readable=true files=1"));
    assert!(doctor.contains("agy root readable=true files=1"));
    assert!(!doctor.contains("codex"));
}

#[path = "common/codex.rs"]
mod codex;

fn check_workload_ordinals(full: &serde_json::Value) {
    use serde_json::json;
    assert_eq!(full["detail_truncated"], false);
    assert_eq!(full["total"]["tokens"], 256 * 80 + 10);
    let rows = full["detail"].as_array().unwrap();
    assert_eq!(rows.len(), 256);
    let mut sessions = rows
        .iter()
        .map(|r| r["session"].as_u64().unwrap())
        .collect::<Vec<_>>();
    sessions.sort_unstable();
    assert_eq!(sessions, (1..=256).collect::<Vec<_>>());
    let fixed = rows.iter().find(|r| r["corrected"] == 1).unwrap();
    assert_eq!(fixed["usage"]["tokens"], 90);
    let other = if fixed["project"] == 1 {
        json!(2)
    } else {
        assert_eq!(fixed["project"], 2);
        json!(1)
    };
    assert_eq!(
        rows.iter()
            .filter(|r| r["project"] == other && r["corrected"] == 0)
            .count(),
        255
    );
    assert_eq!(full["corrected_events"], 1);
    assert_eq!(full["pending"], 257);
    assert!(full["oldest_pending_seconds"].is_u64());
}

#[test]
fn private_workload_ordinals_corrections_and_truncation() {
    use serde_json::{Value, json};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let key = root.join("key");
    fs::write(
        &key,
        blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
            .to_hex()
            .as_bytes(),
    )
    .unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    let read = |args: &[&str]| -> Value {
        let result = run(
            root,
            &[
                args,
                &[
                    "--hybrid",
                    "--key-file",
                    "key",
                    "--account",
                    "test",
                    "--postgres-file",
                    "offline",
                    "--installation",
                    "test",
                ],
            ]
            .concat(),
        );
        assert!(result.status.success(), "{}", args[0]);
        serde_json::from_slice(&result.stdout).unwrap()
    };
    fs::create_dir(root.join("sessions")).unwrap();
    let add = |i| {
        let [header, usage] = codex::first_turn(&format!("PRIVATE-{i}"), "2026-03-08T06:00:00Z");
        fs::write(
            root.join(format!("sessions/{i}.jsonl")),
            format!("{header}\n{usage}\n"),
        )
        .unwrap();
    };
    let import =
        |project: &str| read(&["import", "--codex-root", "sessions", "--project", project]);
    let report = || read(&["report", "--daily", "--workloads"]);
    add(0);
    import("PRIVATE-project");
    let initial = read(&["explain"]);
    assert!(initial.get("detail").is_none());
    let id = initial["sample"][0]["event"].as_str().unwrap();
    read(&[
        "correct",
        "--event",
        id,
        "--revision",
        "1",
        "--output",
        "17",
        "--apply",
    ]);
    for i in 1..256 {
        add(i);
    }
    import("PRIVATE-other");
    let full = report();
    check_workload_ordinals(&full);
    add(256);
    read(&[
        "import",
        "--codex",
        "sessions/256.jsonl",
        "--project",
        "PRIVATE-other",
    ]);
    let oversized = report();
    assert_eq!(oversized["detail_truncated"], true);
    assert_eq!(oversized["detail"], json!([]));
    assert_eq!(oversized["work_truncated"], false);
    assert_eq!(oversized["work"].as_array().unwrap().len(), 2);
    assert_eq!(oversized["corrected_events"], 1);
    assert_eq!(oversized["total"]["tokens"], 257 * 80 + 10);
}

#[tokio::test]
async fn activity_distinguishes_failed_quota_reader_from_expired_balance() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("transcript"), "").unwrap();
    let token = blake3::hash(&getrandom::u64().unwrap().to_le_bytes())
        .to_hex()
        .to_string();
    let auth = root.join("auth");
    fs::write(&auth, &token).unwrap();
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
    let (_server, url) = listener(
        root,
        &[
            "serve",
            "--dashboard",
            "--scrape-token-file",
            "auth",
            "--port",
            "0",
            "--claude",
            "transcript",
            "--claude-quota-dir",
            "quota",
            "--quota-ttl",
            "60",
        ],
    );
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let get = |route: &str| {
        client
            .get(url.trim().replace("metrics", route))
            .bearer_auth(&token)
    };
    for (quota_up, quality) in [(0, "partial"), (1, "readers_up")] {
        if quota_up == 1 {
            // The file is valid and its reset is in the future. Only the
            // observation time is older than the configured sixty-second TTL.
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            let stale = serde_json::json!({"five_hour":{"observed_ns":(now-120)*1_000_000_000,
                "used_percentage":65,"resets_at":now+3600}});
            let quota = root.join("quota");
            fs::create_dir(&quota).unwrap();
            fs::set_permissions(&quota, fs::Permissions::from_mode(0o700)).unwrap();
            let file = quota.join("claude-quota.json");
            fs::write(&file, stale.to_string()).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        }
        let expected =
            format!(r#"ai_collector_feature_up{{agent="claude",feature="quota"}} {quota_up}"#);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let scrape = get("metrics").send().await.unwrap().text().await.unwrap();
                if scrape.contains(r#"ai_collector_up{agent="claude"} 1"#)
                    && scrape.contains(&expected)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .unwrap();
        let raw = get("api/v1/activity")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        let data: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(data["readers"]["claude"]["up"], true);
        assert_eq!(data["quality"], quality);
        assert_eq!(data["readers"]["claude"]["quota_up"], quota_up == 1);
        assert_eq!(data["readers"]["claude"]["parse_errors"], 0);
        assert_eq!(data["forecast_recorder_up"], serde_json::Value::Null);
        if quota_up == 1 {
            assert_eq!(data["meters"][0]["available"], false);
            assert!(data["meters"][0]["ratio"].is_null());
        }
    }
}

#[test]
fn copied_codex_context_cannot_assign_the_parent_route_or_identity() {
    use std::fmt::Write as _;
    let dir = tempfile::tempdir().unwrap();
    let mut body = String::new();
    for row in codex::spawn("2026-01-01T00:00:01Z") {
        writeln!(body, "{row}").unwrap();
    }
    let body = body
        .replace("parent\"", "PRIVATE-parent\"")
        .replace("child\"", "PRIVATE-child\"");
    fs::write(dir.path().join("thread"), body).unwrap();
    assert!(
        run(dir.path(), &["import", "--codex", "thread"])
            .status
            .success()
    );
    let result = run(dir.path(), &["report", "--workloads"]);
    assert!(result.status.success());
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["by_provider"], serde_json::json!({"openai":93}));
    assert_eq!(report["detail"][0]["workload"], "fork");
    assert_eq!(report["detail"][0]["usage"]["tokens"], 93);
    assert!(report["detail"][0]["session"].is_number());
}

fn closed_output(root: &Path, args: &[&str]) -> Output {
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .args(args)
        .current_dir(root)
        .stdout(writer)
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

#[test]
fn closed_output_reports_whether_the_change_committed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("source"),concat!(r#"{"type":"assistant","requestId":"PRIVATE","message":{"id":"PRIVATE","usage":{"output_tokens":80}}}"#,"\n")).unwrap();
    let import = ["import", "--claude", "source"];
    let result = closed_output(root, &import);
    let view =
        || serde_json::from_slice::<serde_json::Value>(&run(root, &["explain"]).stdout).unwrap();
    let before = view();
    assert_eq!(before["total"]["tokens"], 80);
    let comparison = closed_output(root, &["recheck-history", "--claude", "source"]);
    let saved = closed_output(
        root,
        &["recheck-history", "--claude", "source", "--to", "replayed"],
    );
    assert!(
        run(root, &["verify", "--history-dir", "replayed"])
            .status
            .success()
    );
    let id = before["sample"][0]["event"].as_str().unwrap();
    let proposal = [
        "correct",
        "--event",
        id,
        "--revision",
        "1",
        "--output",
        "81",
    ];
    let preview = closed_output(root, &proposal);
    assert_eq!(view()["total"]["tokens"], 80);
    let mut applied = proposal.to_vec();
    applied.push("--apply");
    let correction = closed_output(root, &applied);
    let after = view();
    assert_eq!(after["total"]["tokens"], 81);
    assert_eq!(after["sample"][0]["revision"], 2);
    assert!(!run(root, &applied).status.success());
    for (out, committed) in [
        (result, true),
        (comparison, false),
        (saved, true),
        (correction, true),
        (preview, false),
        (closed_output(root, &["verify"]), false),
        (closed_output(root, &["report"]), false),
        (closed_output(root, &["openapi"]), false),
        (closed_output(root, &["config-schema"]), false),
        (closed_output(root, &["--help"]), false),
        (
            closed_output(root, &["init", "--config", "example.toml"]),
            true,
        ),
    ] {
        assert_eq!(out.status.code(), Some(1));
        let error = String::from_utf8(out.stderr).unwrap();
        assert!(error.contains("standard output"), "{error}");
        assert_eq!(error.contains("committed"), committed, "{error}");
        assert!(!error.contains("panicked") && !error.contains("PRIVATE") && !error.contains(id));
    }
    let replay = run(root, &import);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&replay.stdout).unwrap()["accepted"],
        0
    );
}

#[test]
fn report_preserves_actionable_diagnostics_without_echoing_private_input() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::write(root.join("source"), "").unwrap();
    assert!(
        run(root, &["import", "--claude", "source"])
            .status
            .success()
    );
    let bad_price = root.join("PRIVATE-price");
    for (text, expected) in [
        (None, "private price file"),
        (Some("PRIVATE contents"), "Invalid offline price table"),
        (Some("version=0\ncurrency='USD'\nrates=[]\n"), "version"),
    ] {
        if let Some(text) = text {
            fs::write(&bad_price, text).unwrap();
            fs::set_permissions(&bad_price, fs::Permissions::from_mode(0o600)).unwrap();
        }
        for action in ["report", "explain"] {
            let out = run(root, &[action, "--prices", "PRIVATE-price"]);
            assert_eq!(out.status.code(), Some(1));
            let reason = String::from_utf8(out.stderr).unwrap();
            assert!(reason.contains(expected), "{reason}");
            assert!(!reason.contains("history access"));
        }
    }
    for (flags, hint) in [
        (vec!["--statement", "PRIVATE"], "statement"),
        (vec!["--assignments", "PRIVATE"], "assignment"),
        (vec!["--workloads", "--format", "csv"], "JSON"),
        (vec!["--zone", "PRIVATE"], "time zone"),
    ] {
        let mut args = vec!["report"];
        args.extend(flags);
        let out = run(root, &args);
        assert_eq!(out.status.code(), Some(1));
        assert!(
            String::from_utf8(out.stderr).unwrap().contains(hint),
            "{args:?}"
        );
    }
}

#[test]
fn terminal_formats_keep_unavailable_distinct_from_real_zero_and_return_offline() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::write(root.join("transcript"), "").unwrap();
    let token = "PRIVATE".repeat(6);
    fs::write(root.join("auth"), &token).unwrap();
    fs::set_permissions(root.join("auth"), fs::Permissions::from_mode(0o600)).unwrap();
    fs::create_dir(root.join("quota")).unwrap();
    fs::set_permissions(root.join("quota"), fs::Permissions::from_mode(0o700)).unwrap();
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let saved = serde_json::json!({
      "five_hour":{"observed_ns":now*1_000_000_000,"used_percentage":100.0,"resets_at":now+3600},
      "seven_day":{"observed_ns":(now-600)*1_000_000_000,"used_percentage":65.0,"resets_at":now+36000}
    });
    let file = root.join("quota/claude-quota.json");
    fs::write(&file, saved.to_string()).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let (server, url) = listener(
        root,
        &[
            "serve",
            "--dashboard",
            "--port",
            "0",
            "--scrape-token-file",
            "auth",
            "--claude",
            "transcript",
            "--claude-quota-dir",
            "quota",
            "--poll-ms",
            "50",
        ],
    );
    let port = url.split(':').nth(2).unwrap().split('/').next().unwrap();
    let status = |format| {
        let out = run(
            root,
            &[
                "status",
                "--port",
                port,
                "--scrape-token-file",
                "auth",
                "--format",
                format,
            ],
        );
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    };
    let start = std::time::Instant::now();
    let text = loop {
        let body = status("compact");
        if body.contains("0.0% left 100.0% used") {
            break body;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{body}");
        std::thread::sleep(Duration::from_millis(35));
    };
    assert!(text.contains("weekly unavailable") && text.contains("reset "));
    for fmt in ["starship", "tmux"] {
        assert!(status(fmt).contains("100.0% used"));
    }
    let json = |fmt| serde_json::from_str::<serde_json::Value>(&status(fmt)).unwrap();
    let data = json("json");
    assert_eq!(data["snapshot"]["meters"][0]["ratio"], 0.0);
    assert!(data["snapshot"]["meters"][1]["ratio"].is_null());
    assert_eq!(json("waybar")["class"], "online");
    assert_eq!(fs::read_to_string(&file).unwrap(), saved.to_string());
    drop(server);
    assert_eq!(status("compact"), "");
    assert_eq!(json("json")["online"], false);
    assert_eq!(json("waybar")["class"], "offline");
}

#[test]
fn status_bounds_a_stalled_dashboard_and_rejects_public_credentials() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = socket.local_addr().unwrap().port().to_string();
    let path = root.join("auth");
    fs::write(&path, "PRIVATE".repeat(6)).unwrap();
    let invoke = || {
        run(
            root,
            &[
                "status",
                "--port",
                &port,
                "--scrape-token-file",
                "auth",
                "--timeout-ms",
                "50",
            ],
        )
    };
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!invoke().status.success());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let now = std::time::Instant::now();
    let out = invoke();
    assert!(out.status.success() && out.stdout.is_empty() && out.stderr.is_empty());
    assert!(now.elapsed() < Duration::from_secs(2));
}
