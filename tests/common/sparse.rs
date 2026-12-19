// The total-only reading hides the split. The next reading cannot fit 100
// input and at least the 40 previously observed output into its total of 120.
pub fn session() -> [String; 6] {
    use serde_json::json;
    let row = |counts| {
        format!(
            "{}\n",
            json!({"type":"event_msg","payload":{
        "type":"token_count","info":{"total_token_usage":counts}}})
        )
    };
    [
        "{\"type\":\"session_meta\",\"payload\":{\"id\":\"sparse\"}}\n".into(),
        row(json!({"input_tokens":60, "output_tokens":40, "total_tokens":100})),
        row(json!({"total_tokens":110})),
        row(json!({"input_tokens":100, "total_tokens":120})),
        row(json!({"input_tokens":80, "output_tokens":60, "total_tokens":140})),
        row(json!({"input_tokens":80, "output_tokens":140, "total_tokens":220})),
    ]
}
