// Synthetic paginated root with one response, including cache and reasoning.
pub fn first_turn(id: &str, stamp: &str) -> [serde_json::Value; 2] {
    use serde_json::json;
    let usage = json!({"input_tokens":70,"cached_input_tokens":20,"cache_write_input_tokens":0,
        "output_tokens":10,"reasoning_output_tokens":3,"total_tokens":80});
    [
        json!({"type":"session_meta","ordinal":0,"timestamp":stamp,"payload":{
            "history_mode":"paginated","session_id":id,"id":id}}),
        json!({"type":"event_msg","ordinal":16,"timestamp":stamp,"payload":{
            "type":"token_count","info":{"total_token_usage":usage,"last_token_usage":usage}}}),
    ]
}
