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

// A paginated thread spawn can materialize a parent prefix, including
// the parent's own header. Ordinal 5 is the first child-owned record.
pub fn spawn(stamp: &str) -> Vec<serde_json::Value> {
    use serde_json::json;
    let [mut header, mut own] = first_turn("child", stamp);
    let [mut parent, mut inherited] = first_turn("parent", stamp);
    header["payload"] = json!({"id":"child","session_id":"parent","parent_thread_id":"parent",
        "source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent"}}},
        "model_provider":"openai","forked_from_id":"parent","subagent_history_start_ordinal":5,
        "history_mode":"paginated"});
    parent["ordinal"] = json!(1);
    parent["payload"]["model_provider"] = json!("openrouter");
    inherited["ordinal"] = json!(3);
    own["ordinal"] = json!(5);
    let mut next = own.clone();
    next["ordinal"] = json!(6);
    let totals = &mut next["payload"]["info"]["total_token_usage"];
    totals["output_tokens"] = json!(23);
    totals["total_tokens"] = json!(93);
    vec![
        header,
        parent,
        json!({"type":"turn_context","ordinal":2,"payload":{"model":"gpt-5"}}),
        inherited,
        json!({"type":"event_msg","ordinal":4,"payload":{"type":"task_complete","turn_id":"parent-turn"}}),
        own,
        next,
    ]
}
