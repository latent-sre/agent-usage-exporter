use serde_json::{Value, json};

fn row(counts: &Value) -> String {
    let payload = json!({"type":"token_count","info":{"total_token_usage":counts}});
    let event = json!({"type":"event_msg","payload":payload});
    format!("{event}\n")
}

// The total-only reading hides the split. The next reading cannot fit 100
// input and at least the 40 previously observed output into its total of 120.
pub fn session() -> [String; 6] {
    [
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sparse\"}}\n".into(),
        row(&json!({"input_tokens":60, "output_tokens":40, "total_tokens":100})),
        row(&json!({"total_tokens":110})),
        row(&json!({"input_tokens":100, "total_tokens":120})),
        row(&json!({"input_tokens":80, "output_tokens":60, "total_tokens":140})),
        row(&json!({"input_tokens":80, "output_tokens":140, "total_tokens":220})),
    ]
}

// With at most 50 inputs and 20 outputs at total 100, at least 30 tokens
// fall outside those two counters. The output-only row cannot undo this.
pub fn interrupted() -> [String; 9] {
    [
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"interrupted\"}}\n".into(),
        row(&json!({"total_tokens":100, "output_tokens":20})),
        row(&json!({"input_tokens":50, "output_tokens":20})),
        row(&json!({"input_tokens":70, "output_tokens":30})),
        row(&json!({"output_tokens":30})),
        row(&json!({"total_tokens":140, "input_tokens":80, "output_tokens":40})),
        row(&json!({"total_tokens":140, "input_tokens":70, "output_tokens":40})),
        row(&json!({"total_tokens":150, "input_tokens":70, "output_tokens":50})),
        row(&json!({"total_tokens":160, "input_tokens":70, "output_tokens":60})),
    ]
}

// At total 100, input was at most 50 and output at most 20. Those two
// bounds come from different rows. A return at 60 and 30 needs at least 120.
pub fn separate_components() -> [String; 7] {
    [
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"separate\"}}\n".into(),
        row(&json!({"total_tokens":100})),
        row(&json!({"input_tokens":50})),
        row(&json!({"output_tokens":20})),
        row(&json!({"total_tokens":110, "input_tokens":60, "output_tokens":30})),
        row(&json!({"total_tokens":120, "input_tokens":50, "output_tokens":40})),
        row(&json!({"total_tokens":130, "input_tokens":50, "output_tokens":50})),
    ]
}
