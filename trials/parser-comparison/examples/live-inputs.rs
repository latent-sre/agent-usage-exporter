//! Compare the same Codex baseline and agy transcript as the live reader.
use std::fs;
use tokscale_core::sessions::{
    antigravity_cli::parse_antigravity_cli_file, codex::parse_codex_file,
};
fn main() {
    let dir = tempfile::tempdir().unwrap();
    let codex = dir.path().join("codex.jsonl");
    let base = r#"{"type":"session_meta","payload":{"id":"parent"}}
{"type":"turn_context","payload":{"model":"gpt-5"}}
{"type":"event_msg","timestamp":"2026-01-01T00:00:00Z","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":120}}}}
"#;
    let next = r#"{"type":"event_msg","timestamp":"2026-01-01T00:00:01Z","payload":{"type":"token_count","info":{"total_token_usage":{"output_tokens":200}}}}
"#;
    for rows in [
        base.to_owned(),
        format!("{base}{next}{next}"),
        format!("{base}{next}").replace(
            r#""id":"parent""#,
            r#""id":"child","forked_from_id":"parent""#,
        ),
    ] {
        fs::write(&codex, rows).unwrap();
        let messages = parse_codex_file(&codex);
        println!(
            "codex rows={} output={}",
            messages.len(),
            messages.iter().map(|m| m.tokens.output).sum::<i64>()
        );
    }
    let agy = dir.path().join("transcript.jsonl");
    fs::write(&agy,r#"{"step_index":1,"source":"MODEL","type":"PLANNER_RESPONSE","status":"DONE","created_at":"2026-01-01T00:00:01Z","input_tokens":100,"cache_read_tokens":400,"output_tokens":31}
"#).unwrap();
    println!(
        "agy transcript rows={}",
        parse_antigravity_cli_file(&agy).len()
    );
}
