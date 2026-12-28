//! Port of `open-sse/handlers/chatCore/nonStreamingHandler.js:97-230`.
use serde_json::{Value, json};

fn prop(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

/// `translateNonStreamingResponse` (`nonStreamingHandler.js:92-228`): the upstream's answer
/// (`target_format`) in the client's format (`source_format`). `None` where the source answers
/// the same object. A pair that is not ported is an error, never an untranslated answer.
pub fn translate_non_streaming_response(
    response_body: &Value,
    target_format: &str,
    source_format: &str,
    custom_tool_names: &Value,
    tool_name_map: &Value,
    now_ms: &mut dyn FnMut() -> f64,
) -> Result<Option<Value>, String> {
    if target_format == source_format {
        return Ok(None);
    }
    let namespaces = nr_xlate_shared::response_openai_responses::namespaces_of(tool_name_map);
    let grouped = nr_jsw::truthy(&namespaces);
    if source_format == "openai-responses" && (target_format == "openai" || grouped) {
        let none = Value::Null;
        let chat = translate_non_streaming_response(
            response_body,
            target_format,
            "openai",
            &none,
            tool_name_map,
            now_ms,
        )?;
        let body = chat.as_ref().unwrap_or(response_body);
        let choice = &body["choices"][0];
        if !nr_jsw::truthy(choice) {
            return Ok(chat);
        }
        // `tool_calls` and `stop` are a completed answer; `length` stays as it is.
        let reason = prop(choice, "finish_reason");
        let status = if nr_jsw::truthy(&reason) && reason != "tool_calls" && reason != "stop" {
            reason
        } else {
            json!("completed")
        };
        return crate::forced_sse::chat_completion_to_responses(
            body,
            custom_tool_names,
            tool_name_map,
            status,
            now_ms,
        )
        .map(Some);
    }
    match (target_format, source_format) {
        ("openai", "claude") => {
            if !nr_jsw::truthy(&response_body["choices"][0]) {
                return Ok(None);
            }
            return nr_xlate_shared::concerns_claude_message::open_ai_completion_to_claude_message(
                response_body.clone(),
            )
            .map(Some);
        }
        ("openai", _) => return Ok(None),
        ("claude", _) => return Ok(claude_message_to_openai(response_body, now_ms)),
        _ => {}
    }
    Err(format!(
        "non-streaming answer translation {target_format} to {source_format} is not ported"
    ))
}

/// `raw.replace(/^\s*```\s*json\s*\n?/i, "").replace(/\n?\s*```\s*$/i, "")`.
fn strip_json_fence(raw: &str) -> &str {
    let is_space = |c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}');
    let opened = raw
        .trim_start_matches(is_space)
        .strip_prefix("```")
        .map(|rest| rest.trim_start_matches(is_space))
        .filter(|rest| {
            rest.get(..4)
                .is_some_and(|word| word.eq_ignore_ascii_case("json"))
        })
        .map(|rest| rest[4..].trim_start_matches(is_space));
    let text = opened.unwrap_or(raw);
    text.trim_end_matches(is_space)
        .strip_suffix("```")
        .map_or(text, |rest| rest.trim_end_matches(is_space))
}

/// The Claude branch (`nonStreamingHandler.js:167-220`).
fn claude_message_to_openai(
    response_body: &Value,
    now_ms: &mut dyn FnMut() -> f64,
) -> Option<Value> {
    let raw_content = prop(response_body, "content");
    if nr_jsw::truthy(&prop(response_body, "choices"))
        || (nr_jsw::truthy(&raw_content) && !raw_content.is_array())
    {
        return None;
    }
    let mut text_content = String::new();
    let mut thinking_content = String::new();
    let mut tool_calls = Vec::new();
    for block in raw_content.as_array().into_iter().flatten() {
        match block.get("type").and_then(Value::as_str) {
            Some("text") => {
                let text = prop(block, "text");
                text_content.push_str(strip_json_fence(text.as_str().unwrap_or("")));
            }
            Some("thinking") => {
                thinking_content.push_str(prop(block, "thinking").as_str().unwrap_or(""));
            }
            Some("tool_use") => {
                let input = Some(prop(block, "input"))
                    .filter(nr_jsw::truthy)
                    .unwrap_or_else(|| json!({}));
                tool_calls.push(json!({
                    "id": prop(block, "id"), "type": "function",
                    "function": {"name": prop(block, "name"), "arguments": nr_jsw::stringify(&input)}
                }));
            }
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
    let mut finish = prop(response_body, "stop_reason");
    if !nr_jsw::truthy(&finish) {
        finish = json!("stop");
    }
    if finish == json!("end_turn") {
        finish = json!("stop");
    }
    if finish == json!("tool_use") {
        finish = json!("tool_calls");
    }
    let id = Some(prop(response_body, "id"))
        .filter(nr_jsw::truthy)
        .unwrap_or_else(|| json!(now_ms() as i64));
    let id = format!("chatcmpl-{}", nr_jsw::to_string(&id));
    let model = Some(prop(response_body, "model"))
        .filter(nr_jsw::truthy)
        .unwrap_or_else(|| json!("claude"));
    let created = (now_ms() / 1000.0).floor();
    let mut result = json!({"id":id,"object":"chat.completion","created":created,"model":model,"choices":[{"index":0,"message":message,"finish_reason":finish}]});
    if let Some(usage) = response_body.get("usage").filter(|u| nr_jsw::truthy(u)) {
        // The original counts `input_tokens` only, so the cached part of the prompt is missing
        // (ADR-063). This is the count its own stream translator makes.
        if let Ok(counted) =
            nr_xlate_shared::concerns_usage::to_open_ai_usage(usage.clone(), json!("claude"))
        {
            result["usage"] = counted;
        }
    }
    Some(result)
}

/// `sseToJsonHandler.js:116-184` `parseSSEToOpenAIResponse`: aggregate Chat Completions SSE
/// into one completion, `{"error": ..}` for a stream error, `None` when nothing parsed.
pub fn parse_sse_to_openai_response(
    raw: &str,
    fallback_model: &Value,
    hooks: &mut dyn crate::seams::Hooks,
) -> Option<Value> {
    let js_trim = |s: &str| {
        s.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
            .to_owned()
    };
    let mut chunks = Vec::new();
    let mut stream_error = None;
    for line in raw.split('\n') {
        let line = js_trim(line);
        let Some(payload) = line.strip_prefix("data:").map(js_trim) else {
            continue;
        };
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let Ok(chunk) = serde_json::from_str::<Value>(&payload) else {
            continue;
        };
        if nr_jsw::truthy(&chunk["error"]) {
            stream_error = Some(chunk["error"].clone());
        } else {
            chunks.push(chunk);
        }
    }
    if let Some(error) = stream_error {
        return Some(json!({"error": error}));
    }
    let first = chunks.first()?;
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = std::collections::BTreeMap::<i64, Value>::new();
    let mut finish_reason = json!("stop");
    let mut usage = None;
    for chunk in &chunks {
        let choice = &chunk["choices"][0];
        let delta = &choice["delta"];
        if let Some(text) = delta["content"].as_str() {
            content.push_str(text);
        }
        if let Ok(text) = nr_xlate_shared::concerns_reasoning::extract_reasoning_text(delta.clone())
        {
            reasoning.push_str(text.as_str().unwrap_or(""));
        }
        if nr_jsw::truthy(&choice["finish_reason"]) {
            finish_reason = choice["finish_reason"].clone();
        }
        if chunk["usage"].is_object() {
            usage = Some(chunk["usage"].clone());
        }
        for call in delta["tool_calls"].as_array().into_iter().flatten() {
            let id = &call["id"];
            let existing = tool_calls
                .entry(call["index"].as_i64().unwrap_or(0))
                .or_insert_with(|| {
                    let id = if nr_jsw::truthy(id) {
                        id.clone()
                    } else {
                        json!("")
                    };
                    json!({"id": id, "type": "function", "function": {"name": "", "arguments": ""}})
                });
            if nr_jsw::truthy(id) {
                existing["id"] = id.clone();
            }
            for key in ["name", "arguments"] {
                if let Some(part) = call["function"][key].as_str()
                    && let Some(Value::String(whole)) = existing["function"].get_mut(key)
                {
                    whole.push_str(part);
                }
            }
        }
    }
    let mut message = json!({"role": "assistant", "content": content});
    if content.is_empty() && !tool_calls.is_empty() {
        message["content"] = Value::Null;
    }
    if !reasoning.is_empty() {
        message["reasoning_content"] = json!(reasoning);
    }
    if !tool_calls.is_empty() {
        message["tool_calls"] = Value::Array(tool_calls.into_values().collect());
    }
    let id = if nr_jsw::truthy(&first["id"]) {
        first["id"].clone()
    } else {
        json!(format!("chatcmpl-{}", hooks.now_ms()))
    };
    let created = if nr_jsw::truthy(&first["created"]) {
        first["created"].clone()
    } else {
        json!((hooks.now_ms() / 1000.0).floor() as i64)
    };
    let model = [&first["model"], fallback_model]
        .into_iter()
        .find(|v| nr_jsw::truthy(v))
        .cloned()
        .unwrap_or_else(|| json!("unknown"));
    let mut result = json!({"id": id, "object": "chat.completion", "created": created, "model": model,
        "choices": [{"index": 0, "message": message, "finish_reason": finish_reason}]});
    if let Some(usage) = usage {
        result["usage"] = usage;
    }
    Some(result)
}

/// `nonStreamingHandler.js:250-256`: the status and message of a `parsed.error`.
pub fn sse_stream_error(error: &Value) -> (i64, String) {
    let status = match &error["status"] {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.fract() == 0.0 && (400.0..=599.0).contains(n))
    .map_or(502, |n| n as i64);
    let message = match &error["message"] {
        Value::String(s) if !s.is_empty() => s.clone(),
        other if nr_jsw::truthy(other) => nr_jsw::stringify(other),
        _ => "Upstream SSE stream failed".to_owned(),
    };
    (status, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn claude_shape() {
        let answer = json!({"id":"m","content":[{"type":"text","text":"x"}],"stop_reason":"end_turn","usage":{"input_tokens":1,"output_tokens":2}});
        let out = translate_non_streaming_response(
            &answer,
            "claude",
            "openai",
            &Value::Null,
            &Value::Null,
            &mut || 1700000000000.0,
        )
        .unwrap()
        .unwrap();
        assert_eq!(out["object"], "chat.completion");
        assert_eq!(out["choices"][0]["message"]["content"], "x");
        assert_eq!(out["choices"][0]["finish_reason"], "stop");
    }

    #[test]
    fn claude_usage_counts_the_cached_tokens() {
        let answer = json!({"id":"m","content":[{"type":"text","text":"x"}],"stop_reason":"end_turn","usage":{
            "input_tokens":25,"output_tokens":6,"cache_read_input_tokens":90000,"cache_creation_input_tokens":500
        }});
        let out = translate_non_streaming_response(
            &answer,
            "claude",
            "openai",
            &Value::Null,
            &Value::Null,
            &mut || 0.0,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            nr_jsw::stringify(&out["usage"]),
            r#"{"prompt_tokens":90525,"completion_tokens":6,"total_tokens":90531,"prompt_tokens_details":{"cached_tokens":90000,"cache_creation_tokens":500}}"#
        );
    }

    #[test]
    fn openai_answer_reaches_a_claude_client_as_a_message() {
        let answer = json!({"id":"chatcmpl-1","choices":[{"message":{"content":"x"},"finish_reason":"stop"}]});
        let out = translate_non_streaming_response(
            &answer,
            "openai",
            "claude",
            &Value::Null,
            &Value::Null,
            &mut || 0.0,
        )
        .unwrap()
        .unwrap();
        assert_eq!(out["type"], "message");
        assert_eq!(out["content"][0]["text"], "x");
        assert_eq!(out["stop_reason"], "end_turn");
    }

    #[test]
    fn an_unported_pair_is_refused() {
        let out = translate_non_streaming_response(
            &json!({}),
            "gemini",
            "openai",
            &Value::Null,
            &Value::Null,
            &mut || 0.0,
        );
        assert!(out.is_err());
    }

    #[test]
    fn json_fences_are_stripped_as_in_the_source() {
        assert_eq!(strip_json_fence("```json\n{\"a\":1}\n```"), "{\"a\":1}");
        assert_eq!(strip_json_fence(" plain "), " plain ");
    }
}
