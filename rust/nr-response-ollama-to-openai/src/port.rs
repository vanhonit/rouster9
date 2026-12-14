//! Port of `open-sse/translator/response/ollama-to-openai.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_xlate_consts::{OPENAI_BLOCK, OPENAI_FINISH, ROLE};
use serde_json::{Map, Value, json};

fn prop(value: &Value, key: &str) -> Value {
    value
        .as_object()
        .and_then(|o| o.get(key))
        .cloned()
        .unwrap_or_else(crate::js::undefined)
}

fn js_object(value: &Value) -> bool {
    value.is_object() || value.is_array()
}

fn truthy(value: &Value) -> bool {
    if crate::js::is_undefined(value) || value.is_null() {
        return false;
    }
    match value {
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().is_some_and(|n| n != 0.0 && !n.is_nan()),
        Value::String(v) => !v.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
        Value::Null => false,
    }
}

fn string_prop(value: &Value, key: &str) -> String {
    match prop(value, key) {
        Value::String(s) => s,
        _ => String::new(),
    }
}

fn convert_tool_calls(tool_calls: &[Value]) -> Result<Value, String> {
    let mut result = Vec::with_capacity(tool_calls.len());
    for (i, tc) in tool_calls.iter().enumerate() {
        let function = prop(tc, "function");
        let index = match prop(&function, "index") {
            v if !crate::js::is_undefined(&v) && !v.is_null() => v,
            _ => json!(i),
        };
        let id = match prop(tc, "id") {
            v if truthy(&v) => v,
            _ => nr_xlate_shared::concerns_tool_call::fallback_tool_call_id(json!(i))?,
        };
        let name = match prop(&function, "name") {
            Value::String(s) if !s.is_empty() => Value::String(s),
            _ => Value::String(String::new()),
        };
        let args = prop(&function, "arguments");
        let arguments = match args {
            Value::String(s) => s,
            v if truthy(&v) => nr_jsw::stringify(&v),
            _ => "{}".to_string(),
        };
        result.push(json!({
            "index": index,
            "id": id,
            "type": OPENAI_BLOCK::FUNCTION,
            "function": { "name": name, "arguments": arguments }
        }));
    }
    Ok(Value::Array(result))
}

fn extract_usage(chunk: &Value) -> Result<Value, String> {
    nr_xlate_shared::concerns_usage::to_open_ai_usage(chunk.clone(), json!("ollama"))
}

// file.js:20-79
pub fn ollama_to_open_ai_response(chunk: Value, state: &mut Value) -> Result<Value, String> {
    if !truthy(&chunk) || !js_object(&chunk) {
        return Ok(Value::Null);
    }
    if state.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'ollama')".into());
    }
    if state.is_array() {
        return Ok(Value::Null);
    }
    if !state.is_object() {
        let (kind, value) = match state {
            Value::Bool(v) => ("boolean", v.to_string()),
            Value::Number(v) => ("number", v.to_string()),
            Value::String(v) => ("string", v.clone()),
            _ => ("object", String::new()),
        };
        return Err(format!(
            "TypeError: Cannot create property 'ollama' on {kind} '{value}'"
        ));
    }
    if !state.get("ollama").is_some_and(truthy) {
        let model = prop(&chunk, "model");
        let model = if truthy(&model) {
            model
        } else {
            prop(state, "model")
        };
        state["ollama"] = json!({
            "id": format!("chatcmpl-{}", nr_jsw::number_to_string(pinned::now_ms())),
            "created": (pinned::now_ms() / 1000.0).floor(),
            "model": model
        });
    }
    let ollama = prop(state, "ollama");
    let id = prop(&ollama, "id");
    let created = prop(&ollama, "created");
    let model = prop(&ollama, "model");
    if truthy(&prop(&chunk, "done")) {
        let usage = extract_usage(&chunk)?;
        let mut finish = nr_xlate_shared::concerns_finish_reason::to_open_ai_finish(
            prop(&chunk, "done_reason"),
            json!("ollama"),
        )?;
        if prop(&chunk, "done_reason") == json!(OPENAI_FINISH::TOOL_CALLS)
            || state.get("hadToolCalls").is_some_and(truthy)
        {
            finish = Value::String(OPENAI_FINISH::TOOL_CALLS.into());
        }
        let base = json!({ "id": id, "created": created, "model": model });
        let mut done = nr_xlate_shared::concerns_chunk::build_chunk(base, json!({}), finish)?;
        done["usage"] = usage;
        return Ok(done);
    }
    let message = prop(&chunk, "message");
    if !truthy(&message) {
        return Ok(Value::Null);
    }
    let content = string_prop(&message, "content");
    let thinking = string_prop(&message, "thinking");
    let tool_calls = match prop(&message, "tool_calls") {
        Value::Array(v) => Some(v),
        _ => None,
    };
    if content.is_empty() && thinking.is_empty() && tool_calls.is_none() {
        return Ok(Value::Null);
    }
    if !content.is_empty() {
        let old = string_prop(state, "accumulatedContent");
        state["accumulatedContent"] = Value::String(format!("{old}{content}"));
    }
    if !thinking.is_empty() {
        let old = string_prop(state, "accumulatedThinking");
        state["accumulatedThinking"] = Value::String(format!("{old}{thinking}"));
    }
    let mut delta = Map::new();
    if !content.is_empty() {
        delta.insert("content".into(), Value::String(content));
    }
    if !thinking.is_empty() {
        delta.insert("reasoning_content".into(), Value::String(thinking));
    }
    if let Some(calls) = tool_calls {
        state["hadToolCalls"] = Value::Bool(true);
        delta.insert("tool_calls".into(), convert_tool_calls(&calls)?);
    }
    nr_xlate_shared::concerns_chunk::build_chunk(
        json!({ "id": id, "created": created, "model": model }),
        Value::Object(delta),
        Value::Null,
    )
}

// file.js:108-130
pub fn ollama_body_to_open_ai(body: Value) -> Result<Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'message')".into());
    }
    let msg = match prop(&body, "message") {
        Value::Object(v) => Value::Object(v),
        _ => json!({}),
    };
    let content = string_prop(&msg, "content");
    let thinking = string_prop(&msg, "thinking");
    let calls = match prop(&msg, "tool_calls") {
        Value::Array(v) => v,
        _ => Vec::new(),
    };
    let mut message = Map::new();
    message.insert("role".into(), Value::String(ROLE::ASSISTANT.into()));
    if !content.is_empty() {
        message.insert("content".into(), Value::String(content));
    }
    if !thinking.is_empty() {
        message.insert("reasoning_content".into(), Value::String(thinking));
    }
    if !calls.is_empty() {
        message.insert("tool_calls".into(), convert_tool_calls(&calls)?);
    }
    if !message.contains_key("content") && !message.contains_key("tool_calls") {
        message.insert("content".into(), Value::String(String::new()));
    }
    let mut finish = nr_xlate_shared::concerns_finish_reason::to_open_ai_finish(
        prop(&body, "done_reason"),
        json!("ollama"),
    )?;
    if !calls.is_empty() {
        finish = Value::String(OPENAI_FINISH::TOOL_CALLS.into());
    }
    Ok(json!({
        "id": format!("chatcmpl-{}", nr_jsw::number_to_string(pinned::now_ms())),
        "object": "chat.completion",
        "created": (pinned::now_ms() / 1000.0).floor(),
        "model": if truthy(&prop(&body, "model")) { prop(&body, "model") } else { json!("ollama") },
        "choices": [{ "index": 0, "message": Value::Object(message), "finish_reason": finish }],
        "usage": extract_usage(&body)?
    }))
}
