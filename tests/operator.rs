use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

fn run(dir: &Path, args: &[&str]) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_ai-exporter"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    for bytes in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("PRIVATE"));
    }
    result
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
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
    let auth = root.join("auth");
    fs::write(&auth, &token).unwrap();
    fs::set_permissions(&auth, fs::Permissions::from_mode(0o600)).unwrap();
    let settings = format!(
        "scrape_token_file='auth'\n{}",
        original
            .replace("port = 9108", "port = 0")
            .replace("poll_ms = 1000", "poll_ms = 50")
    );
    fs::write(&path, &settings).unwrap();
    assert!(run(dir.path(), &doctor).status.success());
    let mut server = Process(
        Command::new(env!("CARGO_BIN_EXE_ai-exporter"))
            .current_dir(dir.path())
            .args(["serve", config[0], config[1]])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut url = String::new();
    BufReader::new(server.0.stdout.take().unwrap())
        .read_line(&mut url)
        .unwrap();
    let url = url.trim();
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let status = |route: &str| client.get(url.replace("metrics", route));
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
            fs::remove_file(&source).unwrap()
        }
        tokio::time::timeout(Duration::from_secs(3), async {
            while status("readyz").send().await.unwrap().status() != expected {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap();
        let data = status("metrics")
            .bearer_auth(&token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(!data.contains("PRIVATE") && !data.contains(&token));
        assert!(data.contains(&format!(
            "ai_collector_up{{agent=\"claude\"}} {}",
            u8::from(expected == 200)
        )));
    }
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
        "version = 999",
        "otlp_http = 9108",
        "otlp_http = 4999\nreceive_grpc = 4999",
        "poll_ms = 0",
        "receive_http = 4318",
        "queue_points = 0",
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
