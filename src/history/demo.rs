//! Synthetic only. Use the production parser, outbox and receiver with a
//! disposable SQLite destination in place of a shared PostgreSQL server.
use super::{Import, Inputs, PathBuf, Result, Storage, changes, hex, recovery};
use serde_json::json;
use sqlx::Connection;
use std::path::Path;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
};

fn write(dir: &Path, name: &str, data: &str) -> Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join(name))?;
    f.write_all(data.as_bytes())?;
    Ok(())
}

fn write_sources(dir: &Path) -> Result<()> {
    use std::fmt::Write as _;
    let mut secret = [0; 32];
    getrandom::fill(&mut secret).map_err(|_| "random")?;
    write(dir, "demo.key", &hex(secret))?;
    write(
        dir,
        "prices.toml",
        include_str!("../../examples/prices.toml"),
    )?;
    let now = i64::try_from(crate::now())?;
    let stamp = |seconds| jiff::Timestamp::from_second(seconds).map(|t| t.to_string());
    let mut rows = String::new();
    for day in 0..30 {
        let value = json!({"type":"assistant","timestamp":stamp(now-day*86400)?,
            "requestId":format!("r{day}"),"message":{"id":format!("m{day}"),"model":"demo",
            "usage":{"input_tokens":400,"cache_read_input_tokens":600,"output_tokens":80}}});
        writeln!(rows, "{value}")?;
    }
    write(dir, "claude.jsonl", &rows)?;
    write(dir, "copy.jsonl", &rows)?;
    let token = |n| {
        json!({"type":"event_msg","timestamp":stamp(now).ok(),"payload":{"type":"token_count",
        "info":{"total_token_usage":{"input_tokens":1000*n,"cached_input_tokens":600*n,"output_tokens":80*n,"reasoning_output_tokens":30*n,"total_tokens":1080*n}}}})
    };
    let quota = |t, reset, pct| {
        json!({"type":"event_msg","timestamp":stamp(t).ok(),"payload":{"type":"token_count",
        "rate_limits":{"limit_id":"codex","primary":{"used_percent":pct,"window_minutes":10080,"resets_at":reset}}}})
    };
    let events = [
        json!({"type":"session_meta","payload":{"id":"synthetic"}}),
        json!({"type":"turn_context","payload":{"model":"gpt-5"}}),
        token(0),
        token(1),
        token(1),
        quota(now - 3600, now - 60, 97),
        quota(now, now + 604_800, 65),
        quota(now, now + 604_800, 65),
    ];
    rows.clear();
    for event in events {
        writeln!(rows, "{event}")?;
    }
    write(dir, "codex.jsonl", &rows)?;
    let agy = json!({"type":"PLANNER_RESPONSE","created_at":stamp(now)?,"step_index":1,"status":"DONE","source":"MODEL","output_tokens":31});
    write(dir, "agy.jsonl", &format!("{agy}\n"))?;
    write(
        dir,
        "exporter.toml",
        r#"version = 1
prices = "prices.toml"
codex_quota = true
[sources]
claude = ["claude.jsonl"]
codex = "codex.jsonl"
agy = "agy.jsonl"
conversation = "example"
"#,
    )?;
    Ok(())
}

pub async fn demo(directory: Option<PathBuf>) -> Result<()> {
    let temporary = if directory.is_none() {
        Some(
            tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir()?,
        )
    } else {
        None
    };
    let dir = directory
        .as_deref()
        .or_else(|| temporary.as_ref().map(tempfile::TempDir::path))
        .ok_or("directory")?;
    let _lock = crate::state::private_directory(dir)?;
    if fs::read_dir(dir)?.next().is_some() {
        return Err("directory not empty".into());
    }
    write_sources(dir)?;
    let settings = crate::config::load(&dir.join("exporter.toml"))?;
    settings.validate()?;
    let storage = |name: &str| Storage {
        history_dir: dir.join(name),
        key_file: Some(dir.join("demo.key")),
        installation: Some(name.into()),
        account: Some("demo".into()),
        profile: "demo".into(),
        hybrid: name != "history",
        postgres_file: None,
        max_pending: 1000,
    };
    let mut destination = storage("history").open(false).await?;
    let mut delivered = Vec::new();
    for (name, inputs) in [
        (
            "first",
            Inputs {
                claude: settings.inputs.claude,
                ..Default::default()
            },
        ),
        (
            "second",
            Inputs {
                claude: vec![dir.join("copy.jsonl")],
                codex: settings.inputs.codex,
                agy: settings.inputs.agy,
                conversation: settings.inputs.conversation,
                ..Default::default()
            },
        ),
    ] {
        let import = Import {
            since: None,
            until: None,
            inputs,
            opencode_db: None,
            storage: storage(name),
            claude_root: vec![],
            codex_root: vec![],
            project: None,
            task: None,
        };
        let first = import.execute(false).await?;
        if import.execute(false).await?.rows != 0 || first.invalid != 0 || first.ambiguous != 0 {
            return Err("replay mismatch".into());
        }
        let mut local = import.storage.open(false).await?;
        delivered.push(changes::deliver(&mut local, &mut destination, 8).await?);
        local.db.close().await?;
    }
    let summary = recovery::verify(&mut destination, false).await?;
    destination.db.close().await?;
    if summary.tokens != 33511 || summary.events != 32 {
        return Err("unexpected demo total".into());
    }
    crate::cli::receipt(
        directory.is_some(),
        json!({"synthetic":true,"days":30,"installations":2,"deliveries":delivered,"events":summary.events,"tokens":summary.tokens,"kept":directory.is_some()}),
    )?;
    Ok(())
}
