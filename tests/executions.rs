use serde_json::{Value, json};
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

fn run(flag: &str, lines: &str, mode: u32, ok: bool) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let input = tmp.path().join("PRIVATE.jsonl");
    fs::write(&input, lines).unwrap();
    fs::set_permissions(&input, fs::Permissions::from_mode(mode)).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_agent-usage-exporter"))
        .args(["executions", flag])
        .arg(input)
        .output()
        .unwrap();
    assert!(
        ![&result.stdout, &result.stderr]
            .iter()
            .any(|s| s.windows(7).any(|v| v == b"PRIVATE"))
    );
    assert_eq!(
        result.status.success(),
        ok,
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    if !ok {
        assert!(result.stdout.is_empty());
        return Value::Null;
    }
    serde_json::from_slice(&result.stdout).unwrap()
}

#[test]
fn measures_work_without_adding_copies_or_inventing_missing_values() {
    let a = json!({"id":"PRIVATE1","agent":"claude","model":"demo","workload":"review","version":"1.2.3",
        "outcome":"success","duration_ms":2000,"first_token_ms":100,"output_tokens":80,"input_tokens":1000,"cached_input_tokens":600,
        "retries":1,"tool_calls":3,"repeated_tools":1,"subagents":2,"peak_parallel":2,"approval_ms":400,"compactions":0,
        "context_tokens":600,"context_limit":1000});
    let mut b = a.clone();
    b["id"] = "b".into();
    b["duration_ms"] = 1000.into();
    b["first_token_ms"] = Value::Null;
    b["retries"] = 0.into();
    b["output_tokens"] = 20.into();
    let mut c = b.clone();
    c["id"] = "c".into();
    c["outcome"] = "failed".into();
    let mut d = c.clone();
    d["id"] = "d".into();
    d["outcome"] = "cancelled".into();
    let mut e = d.clone();
    e["id"] = "e".into();
    let f = json!({"id":"e","agent":"claude","outcome":"failed"});
    let r = run(
        "--samples",
        &format!("{a}\n{b}\n{c}\n{d}\n{a}\n{e}\n{f}\n"),
        0o600,
        true,
    );
    assert_eq!(r["duplicates"], 1);
    assert_eq!(r["conflicts"], 1);
    let g = &r["groups"][0];
    assert_eq!(g["runs"], 4);
    assert_eq!(g["failed"], 1);
    assert_eq!(g["cancelled"], 1);
    assert_eq!(g["duration_ms"]["p95"], 2000);
    assert_eq!(g["duration_ms"]["p50"], 1000);
    assert_eq!(g["first_token_ms"]["samples"], 1);
    assert_eq!(g["approval_ms"]["sum"], 1600);
    assert_eq!(g["retries"]["sum"], 1);
    assert_eq!(g["compactions"]["sum"], 0);
    assert_eq!(g["cache_fraction"]["value"], 0.6);
    assert_eq!(g["context_fraction"]["value"], 0.6);
    assert!((g["output_tokens_per_second"]["value"].as_f64().unwrap() - 100.0 / 3.0).abs() < 1e-8);
    assert_eq!(g["output_tokens_per_second"]["samples"], 2);
}

#[test]
fn codex_only_counts_explicit_terminal_events_and_withholds_unknown_fields() {
    let done = json!({"type":"event_msg","payload":{"type":"task_complete","turn_id":"PRIVATE","duration_ms":1250,
        "time_to_first_token_ms":0,"last_agent_message":"PRIVATE"}});
    let failed = json!({"type":"event_msg","payload":{"type":"turn_complete","turn_id":"b","error":{"message":"PRIVATE"}}});
    let cancel = json!({"type":"event_msg","payload":{"type":"turn_aborted","turn_id":"c"}});
    let noid = json!({"type":"event_msg","payload":{"type":"turn_aborted"}});
    let other = json!({"type":"response_item","payload":{"type":"message","content":"PRIVATE"}});
    let r = run(
        "--codex",
        &format!("{other}\n{done}\n{done}\n{cancel}\n{noid}\n{failed}\n{{"),
        0o600,
        true,
    );
    assert_eq!(r["unidentified"], 1);
    assert_eq!(r["partial_tail"], true);
    assert_eq!(r["duplicates"], 1);
    let g = &r["groups"][0];
    assert_eq!(g["runs"], 3);
    assert_eq!(g["failed"], 1);
    assert_eq!(g["cancelled"], 1);
    assert_eq!(g["duration_ms"]["samples"], 1);
    assert_eq!(g["first_token_ms"]["p50"], 0);
    assert!(g["tool_calls"]["sum"].is_null());
    assert!(g["cache_fraction"]["value"].is_null());
}

#[test]
fn malformed_private_measurements_fail_without_a_partial_report() {
    let valid = json!({"id":"PRIVATE","agent":"codex","duration_ms":30,"outcome":"success"});
    run("--samples", &format!("{valid}\n"), 0o644, false);
    for invalid in [
        json!({"first_token_ms":31}),
        json!({"cache":42}),
        json!({"cached_input_tokens":2,"input_tokens":1}),
        json!({"repeated_tools":2,"tool_calls":1}),
        json!({"context_limit":0}),
        json!({"version":"PRIVATE"}),
    ] {
        let mut row = valid.clone();
        row.as_object_mut()
            .unwrap()
            .extend(invalid.as_object().unwrap().clone());
        run("--samples", &format!("{valid}\n{row}\n"), 0o600, false);
    }
}
