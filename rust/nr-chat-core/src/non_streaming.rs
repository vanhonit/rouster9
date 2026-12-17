//! Port of `open-sse/handlers/chatCore/nonStreamingHandler.js:97-230`.
use serde_json::{Value, json};

fn prop(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

/// `translateNonStreamingResponse` Claude branch (`nonStreamingHandler.js:170-223`).
pub fn translate_non_streaming_response(
    response_body: Value,
    target_format: &str,
    source_format: &str,
    now_ms: f64,
) -> Result<Value, String> {
    if target_format == source_format {
        return Ok(response_body);
    }
    if response_body.get("choices").is_some() {
        return Ok(response_body);
    }
    if target_format == "claude" && source_format == "openai" {
        return Ok(response_body);
    }
    if target_format != "openai" || source_format != "claude" {
        return Ok(response_body);
    }
    if response_body.get("choices").is_some()
        || (response_body.get("content").is_some()
            && !response_body.get("content").is_some_and(Value::is_array))
    {
        return Ok(response_body);
    }
    let mut text_content = String::new();
    let mut thinking_content = String::new();
    let mut tool_calls = Vec::new();
    for block in prop(&response_body, "content")
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => text_content.push_str(prop(&block, "text").as_str().unwrap_or("")),
            Some("thinking") => thinking_content.push_str(prop(&block, "thinking").as_str().unwrap_or("")),
            Some("tool_use") => tool_calls.push(json!({
                "id": prop(&block, "id"), "type": "function",
                "function": {"name": prop(&block, "name"), "arguments": nr_jsw::stringify(&prop(&block, "input"))}
            })),
            _ => {}
        }
    }
    let mut message = json!({"role":"assistant"});
    if !text_content.is_empty() {
        message["content"] = json!(text_content);
    }
    if !thinking_content.is_empty() {
        message["reasoning_content"] = json!(thinking_content);
    }
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls);
    }
    if message.get("content").is_none() && message.get("tool_calls").is_none() {
        message["content"] = json!("");
    }
    let mut finish = prop(&response_body, "stop_reason");
    if !nr_jsw::truthy(&finish) {
        finish = json!("stop");
    }
    if finish == json!("end_turn") {
        finish = json!("stop");
    }
    if finish == json!("tool_use") {
        finish = json!("tool_calls");
    }
    let id = format!(
        "chatcmpl-{}",
        prop(&response_body, "id").as_str().unwrap_or("")
    );
    let model = if nr_jsw::truthy(&prop(&response_body, "model")) {
        prop(&response_body, "model")
    } else {
        json!("claude")
    };
    let mut result = json!({"id":id,"object":"chat.completion","created":(now_ms/1000.0).floor(),"model":model,"choices":[{"index":0,"message":message,"finish_reason":finish}]});
    if let Some(usage) = response_body.get("usage") {
        let input = prop(usage, "input_tokens").as_i64().unwrap_or(0);
        let output = prop(usage, "output_tokens").as_i64().unwrap_or(0);
        result["usage"] =
            json!({"prompt_tokens":input,"completion_tokens":output,"total_tokens":input+output});
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claude_shape() {
        let out = translate_non_streaming_response(json!({"id":"m","content":[{"type":"text","text":"x"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":2}}), "openai", "claude", 1700000000000.0).unwrap();
        assert_eq!(out["object"], "chat.completion");
        assert_eq!(out["choices"][0]["message"]["content"], "x");
        assert_eq!(out["choices"][0]["finish_reason"], "stop");
    }
}
