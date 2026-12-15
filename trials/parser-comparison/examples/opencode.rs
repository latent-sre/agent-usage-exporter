//! Synthetic OpenCode 2.5.1 fork and provider comparison. No session inputs.
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use std::{path::Path, process::Command};
use tokscale_core::sessions::opencode::parse_opencode_sqlite;

const START: i64 = 1_767_225_601_000; // 2026-01-01 00:00:01 UTC
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

// Use an isolated home and no external network for the optional CLI check.
fn stats(cli: &Path, dir: &Path) -> Result<Value> {
    let output = Command::new("bwrap")
        .args(["--unshare-all", "--die-with-parent", "--clearenv"])
        .args(["--ro-bind", "/usr", "/usr"])
        .args(["--symlink", "usr/lib", "/lib"])
        .args(["--symlink", "usr/lib64", "/lib64"])
        .args(["--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"])
        .arg("--bind")
        .arg(dir)
        .arg("/lab")
        .arg("--ro-bind")
        .arg(cli)
        .arg("/opencode")
        .args(["--chdir", "/lab", "--setenv", "HOME", "/lab"])
        .args(["--setenv", "TZ", "UTC"])
        .args(["--setenv", "OPENCODE_DB", "/lab/usage.db"])
        .args(["/opencode", "stats", "--standalone", "--year", "2026"])
        .args(["--models", "--cost", "--json"])
        .output()?;
    if !output.status.success() {
        return Err("isolated OpenCode stats failed".into());
    }
    Ok(serde_json::from_slice(&output.stdout)?)
}

fn populate(writer: &Connection, create_tables: bool) -> Result<()> {
    writer.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    if create_tables {
        writer.execute_batch(
            "CREATE TABLE project(id TEXT PRIMARY KEY, worktree TEXT, sandboxes TEXT,
                 time_created INTEGER, time_updated INTEGER);
             CREATE TABLE session_v2(id TEXT PRIMARY KEY, project_id TEXT, fork_session_id TEXT,
                 time_created INTEGER, time_updated INTEGER, directory TEXT, slug TEXT, version TEXT, title TEXT);
             CREATE TABLE session_message(id TEXT PRIMARY KEY, session_id TEXT, type TEXT,
                 seq INTEGER, time_created INTEGER, time_updated INTEGER, data TEXT);",
        )?;
    }
    writer.execute(
        "INSERT INTO project(id, worktree, sandboxes, time_created, time_updated)
         VALUES ('demo', '/lab', '[]', ?1, ?1)",
        [START],
    )?;
    writer.execute(
        "INSERT INTO session_v2(id, project_id, fork_session_id, time_created, time_updated, directory, slug, version)
         VALUES ('child', 'demo', 'absent-parent', ?1, ?1, '/lab', 'child', '2.5.1'),
                ('other', 'demo', NULL, ?1, ?1, '/lab', 'other', '2.5.1')",
        [START],
    )?;
    for (id, session, seq, created, provider) in [
        ("copied", "child", 1, START - 1000, "openai"),
        ("direct", "child", 2, START + 1000, "openai"),
        ("routed", "other", 1, START + 1000, "openrouter"),
    ] {
        let mut data = json!({
            "time": {"created": created, "completed": created + 100},
            "agent": "build", "model": {"id": "gpt-5", "providerID": provider},
            "content": [], "finish": "stop",
            "tokens": {"input": 400, "output": 50, "reasoning": 30,
                       "cache": {"read": 600, "write": 0}}
        });
        if id == "direct" {
            data["cost"] = json!(0);
        }
        writer.execute(
            "INSERT INTO session_message(id, session_id, type, seq, time_created, time_updated, data)
             VALUES (?1, ?2, 'assistant', ?3, ?4, ?5, ?6)",
            params![id, session, seq, created, created + 100, data.to_string()],
        )?;
    }

    Ok(())
}

fn main() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("usage.db");
    let cli = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    if let Some(cli) = &cli {
        // Let the real CLI create its own tables.
        if !cli.is_absolute() || !cli.is_file() {
            return Err("expected an absolute path to the OpenCode executable".into());
        }
        assert_eq!(stats(cli, dir.path())?["steps"], 0);
        assert!(path.is_file());
    }
    let writer = Connection::open(&path)?;
    populate(&writer, cli.is_none())?;

    // Project only the fields needed to check the stats rule. The five
    // token counts are disjoint in this version. A missing cost stays absent.
    let db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut stmt = db.prepare(
        "SELECT m.id, json_extract(m.data, '$.model.providerID'),
                json_extract(m.data, '$.model.id'),
                json_extract(m.data, '$.tokens.input') +
                json_extract(m.data, '$.tokens.output') +
                json_extract(m.data, '$.tokens.reasoning') +
                json_extract(m.data, '$.tokens.cache.read') +
                json_extract(m.data, '$.tokens.cache.write'),
                json_extract(m.data, '$.cost')
         FROM session_message m JOIN session_v2 s ON m.session_id = s.id
         WHERE m.type = 'assistant'
           AND (s.fork_session_id IS NULL OR m.time_created >= s.time_created)
         ORDER BY m.id",
    )?;
    let mut rows = stmt.query([])?;
    let parsed = parse_opencode_sqlite(&path);
    let total = |m: &tokscale_core::sessions::UnifiedMessage| {
        let t = &m.tokens;
        t.input + t.cache_read + t.cache_write + t.output + t.reasoning
    };
    let mut matched = 0;
    for (id, provider, cost) in [
        ("direct", "openai", Some(0.0)),
        ("routed", "openrouter", None),
    ] {
        let row = rows.next()?.expect("missing stats row");
        assert_eq!(row.get::<_, String>(0)?, id);
        assert_eq!(row.get::<_, String>(1)?, provider);
        assert_eq!(row.get::<_, String>(2)?, "gpt-5");
        assert_eq!(row.get::<_, i64>(3)?, 1080);
        assert_eq!(row.get::<_, Option<f64>>(4)?, cost);

        // A diagnostic join by message ID, not a second source of credit.
        let mut candidates = parsed.iter().filter(|m| m.dedup_key.as_deref() == Some(id));
        let m = candidates.next().expect("missing Tokscale message");
        assert!(candidates.next().is_none());
        assert_eq!(m.client.as_str(), "opencode");
        assert_eq!(m.provider_id.as_str(), provider);
        assert_eq!(m.model_id.as_str(), "gpt-5");
        let t = &m.tokens;
        assert_eq!(
            (t.input, t.cache_read, t.cache_write, t.output, t.reasoning),
            (400, 600, 0, 50, 30)
        );
        matched += total(m);
    }
    assert!(rows.next()?.is_none());
    assert_eq!(matched, 2160);
    let inherited = parsed
        .iter()
        .filter(|m| m.dedup_key.as_deref() == Some("copied"))
        .count();
    assert!(inherited <= 1);
    assert_eq!(parsed.len(), 2 + inherited);
    let raw = parsed.iter().map(total).sum::<i64>();
    println!("One model across two providers. Stats rule and matching rows: {matched} tokens.");
    println!("Tokscale before filtering: {raw} tokens, {inherited} inherited row(s).");
    if let Some(cli) = cli {
        let report = stats(&cli, dir.path())?;
        assert_eq!(report["steps"], 2);
        assert_eq!(
            report["tokens"],
            json!({
                "input":800, "output":100, "reasoning":60, "cache":{"read":1200, "write":0}
            })
        );
        let models = report["models"].as_array().unwrap();
        assert_eq!(models.len(), 2);
        for provider in ["openai", "openrouter"] {
            let m = models
                .iter()
                .find(|m| m["model"]["providerID"] == provider)
                .expect("missing provider in OpenCode stats");
            assert_eq!(m["model"]["id"], "gpt-5");
            assert_eq!(m["steps"], 1);
            assert_eq!(
                m["tokens"],
                json!({
                    "input":400, "output":50, "reasoning":30, "cache":{"read":600,"write":0}
                })
            );
            assert_eq!(m["cost"], 0);
        }
        println!("OpenCode stats matched both routes and all five token classes.");
    }
    Ok(())
}
