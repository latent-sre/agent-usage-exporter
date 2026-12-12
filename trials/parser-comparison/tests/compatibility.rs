#[path = "../../common/mod.rs"]
mod common;

const EXPECTED: &[(&str, i64)] = &[("claude", 80), ("codex", 17), ("agy", 31)];

fn synthetic_provider_usage() -> Vec<(&'static str, u64)> {
    use tokscale_core::sessions::{
        antigravity_cli::parse_antigravity_cli_file, claudecode::parse_claude_file,
        codex::parse_codex_file,
    };
    let dir = tempfile::tempdir().unwrap();
    let (claude, codex) = common::sample_records();

    let c = dir.path().join("claude.jsonl");
    let x = dir.path().join("codex.jsonl");
    std::fs::write(&c, format!("{claude}\n{claude}\n")).unwrap();
    std::fs::write(&x, format!("{codex}\n")).unwrap();
    let agy = dir.path().join("conversation.db");
    {
        let db = rusqlite::Connection::open(&agy).unwrap();
        db.execute(
            "CREATE TABLE gen_metadata(idx INTEGER, data BLOB, size INTEGER)",
            [],
        )
        .unwrap();
        // 100 uncached + 400 cached input, 31 visible output, 0 reasoning.
        // Repeating response id should not produce a second event.
        for i in 0..2 {
            db.execute(
                "INSERT INTO gen_metadata VALUES (?1,?2,0)",
                rusqlite::params![i, generation("first", 31, 0)],
            )
            .unwrap();
        }
    }
    let mut totals = vec![];
    for (agent, messages) in [
        ("claude", parse_claude_file(&c)),
        ("codex", parse_codex_file(&x)),
        ("agy", parse_antigravity_cli_file(&agy)),
    ] {
        let output = messages.iter().map(|m| m.tokens.output).sum::<i64>();
        println!(
            "{agent} messages={} with_key={} output={output}",
            messages.len(),
            messages.iter().filter(|m| m.dedup_key.is_some()).count()
        );
        assert_eq!(messages.len(), 1);
        assert!(messages[0].dedup_key.is_some());
        if agent == "agy" {
            let m = &messages[0];
            assert_eq!(
                (
                    m.tokens.input,
                    m.tokens.cache_read,
                    m.tokens.output,
                    m.tokens.reasoning
                ),
                (100, 400, 31, 0)
            );
            assert_eq!(m.timestamp, 1767225601000);
            assert_eq!(m.dedup_key.as_deref(), Some("first"));
        }
        totals.push((agent, u64::try_from(output).unwrap()));
    }
    totals
}

fn generation(id: &str, visible: u64, reasoning: u64) -> Vec<u8> {
    use prost::encoding::{bytes, string, uint64};
    let mut usage = vec![];
    for (tag, value) in [
        (1, 1132),
        (2, 100),
        (3, visible + reasoning),
        (5, 400),
        (9, reasoning),
        (10, visible),
    ] {
        uint64::encode(tag, &value, &mut usage);
    }
    string::encode(11, &id.to_string(), &mut usage);
    let mut time = vec![];
    uint64::encode(1, &1767225601, &mut time);
    let mut timing = vec![];
    bytes::encode(4, &time, &mut timing);
    let mut chat = vec![];
    bytes::encode(4, &usage, &mut chat);
    bytes::encode(9, &timing, &mut chat);
    string::encode(19, &"gemini-3-flash-a".to_string(), &mut chat);
    let mut entry = vec![];
    bytes::encode(1, &chat, &mut entry);
    entry
}

#[test]
fn agy_after_append() {
    use tokscale_core::sessions::antigravity_cli::parse_antigravity_cli_file as parse;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.db");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch(
        "PRAGMA journal_mode=WAL; CREATE TABLE gen_metadata(idx INTEGER, data BLOB, size INTEGER)",
    )
    .unwrap();
    for (i, expected) in [(0, 1), (1, 2)] {
        db.execute(
            "INSERT INTO gen_metadata VALUES (?1,?2,0)",
            rusqlite::params![i, generation(&format!("event-{i}"), 31, 7)],
        )
        .unwrap();
        let rows = parse(&path);
        assert_eq!(rows.len(), expected);
        assert_eq!(
            (
                rows[i as usize].tokens.output,
                rows[i as usize].tokens.reasoning
            ),
            (31, 7)
        );
    }
}
