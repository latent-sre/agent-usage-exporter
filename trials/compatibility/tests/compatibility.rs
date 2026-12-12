#[path = "../../common/mod.rs"]
mod common;

#[cfg(not(feature = "vct"))]
#[path = "../native.rs"]
mod native;

#[cfg(not(feature = "vct"))]
const EXPECTED: &[(&str, i64)] = &[("claude", 160)];
#[cfg(feature = "vct")]
const EXPECTED: &[(&str, i64)] = &[("claude", 80), ("codex", 17), ("agy", 31)];

#[cfg(not(feature = "vct"))]
fn synthetic_provider_usage() -> Vec<(&'static str, u64)> {
    use std::io::Write;
    let dir = tempfile::tempdir().unwrap();
    let mut file = std::fs::File::create(dir.path().join("session.jsonl")).unwrap();
    let mut reader = native::Reader::default();
    let (row, _) = common::sample_records();
    let (head, tail) = row.split_at(row.len() / 2);
    write!(file, "{head}").unwrap();
    assert_eq!(reader.scan(dir.path()), 0);
    writeln!(file, "{tail}").unwrap();
    let first = reader.scan(dir.path());
    assert_eq!(first, 80);
    writeln!(file, "{row}").unwrap();
    std::fs::write(dir.path().join("copy.jsonl"), format!("{row}\n")).unwrap();
    assert_eq!(reader.scan(dir.path()), first);

    let mut other: serde_json::Value = serde_json::from_str(row).unwrap();
    other["message"]["id"] = "another-message".into();
    other["requestId"] = "another-request".into();
    writeln!(file, "{other}").unwrap();
    let second = reader.scan(dir.path()) - first;
    vec![("claude", first), ("claude", second)]
}

#[cfg(feature = "vct")]
fn synthetic_provider_usage() -> Vec<(&'static str, u64)> {
    let mut samples = Vec::new();
    use vct_core::{
        ExtensionType,
        session::{ParseMode, parser::parse_session_file_typed_as},
    };
    let dir = tempfile::tempdir().unwrap();
    let (claude, codex) = common::sample_records();
    let agy = r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-01-01T00:00:01Z","input_tokens":100,"cache_read_tokens":400,"output_tokens":31}"#;
    for (agent, name, provider, contents) in [
        (
            "claude",
            "claude.jsonl",
            ExtensionType::ClaudeCode,
            format!("{claude}\n{claude}"),
        ),
        (
            "codex",
            "codex.jsonl",
            ExtensionType::Codex,
            codex.to_owned(),
        ),
        (
            "agy",
            "brain/demo/.system_generated/logs/transcript.jsonl",
            ExtensionType::Antigravity,
            agy.to_owned(),
        ),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("{contents}\n")).unwrap();
        let parsed = parse_session_file_typed_as(path, provider, ParseMode::UsageOnly).unwrap();
        let outputs: Vec<_> = parsed
            .records
            .iter()
            .flat_map(|r| r.conversation_usage.values())
            .map(|u| u.get("total_token_usage").unwrap_or(u)["output_tokens"].as_i64())
            .collect();
        let [Some(tokens)] = outputs.as_slice() else {
            panic!("expected one model with output tokens for {agent}")
        };
        samples.push((agent, u64::try_from(*tokens).unwrap()));
    }
    samples
}
