//! Port of `open-sse/translator/response/openai-to-claude.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_xlate_consts::{CLAUDE_BLOCK, MODEL_FALLBACK, ROLE};
use serde_json::{Value, json};

const PREFIX: &str = "proxy_";

fn undef() -> Value {
    json!({"$undefined": true})
}
fn prop(v: &Value, key: &str) -> Value {
    v.as_object()
        .and_then(|o| o.get(key))
        .cloned()
        .unwrap_or_else(undef)
}
fn is_undef(v: &Value) -> bool {
    v.as_object()
        .is_some_and(|o| o.len() == 1 && o.contains_key("$undefined"))
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => !is_undef(v),
    }
}
fn map_entries(state: &Value, key: &str) -> Result<Vec<(Value, Value)>, String> {
    let v = prop(state, key);
    let Some(o) = v.as_object() else {
        return Err("TypeError: Cannot read properties of undefined (reading 'has')".into());
    };
    let Some(Value::Array(items)) = o.get("$map") else {
        return Err("TypeError: state.toolCalls is not iterable".into());
    };
    let mut out = Vec::new();
    for item in items {
        match item {
            Value::Array(pair) if pair.len() == 2 => {
                out.push((pair[0].clone(), pair[1].clone()));
            }
            _ => {}
        }
    }
    Ok(out)
}
fn map_has(entries: &[(Value, Value)], key: &Value) -> bool {
    entries.iter().any(|(k, _)| k == key)
}
fn map_get(entries: &[(Value, Value)], key: &Value) -> Option<Value> {
    entries
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}
fn map_set(state: &mut Value, name: &str, key: Value, value: Value) {
    let Some(obj) = state.as_object_mut() else {
        return;
    };
    let entry = obj.entry(name).or_insert_with(|| json!({"$map": []}));
    let Some(items) = entry.get_mut("$map").and_then(Value::as_array_mut) else {
        return;
    };
    if let Some(pair) = items.iter_mut().find(|p| p.get(0) == Some(&key)) {
        pair[1] = value;
    } else {
        items.push(json!([key, value]));
    }
}
fn stop_thinking(state: &mut Value, results: &mut Vec<Value>) {
    if truthy(&prop(state, "thinkingBlockStarted")) {
        results.push(json!({"type":"content_block_stop","index":prop(state,"thinkingBlockIndex")}));
        set(state, "thinkingBlockStarted", json!(false));
    }
}
fn stop_text(state: &mut Value, results: &mut Vec<Value>) {
    if truthy(&prop(state, "textBlockStarted")) && !truthy(&prop(state, "textBlockClosed")) {
        set(state, "textBlockClosed", json!(true));
        results.push(json!({"type":"content_block_stop","index":prop(state,"textBlockIndex")}));
        set(state, "textBlockStarted", json!(false));
    }
}
fn set(state: &mut Value, key: &str, value: Value) {
    if let Some(object) = state.as_object_mut() {
        object.insert(key.into(), value);
    }
}
fn sanitize(name: &str, input: &str) -> String {
    let parsed: Result<Value, _> = serde_json::from_str(input);
    let Ok(mut args) = parsed else {
        return input.into();
    };
    let clean = name.strip_prefix(PREFIX).unwrap_or(name);
    if clean == "Read" {
        sanitize_read(&mut args);
    }
    serde_json::to_string(&args).unwrap_or_else(|_| input.into())
}
fn sanitize_read(args: &mut Value) {
    let Some(o) = args.as_object_mut() else {
        return;
    };
    for key in ["limit", "offset"] {
        if let Some(Value::String(s)) = o.get(key).cloned() {
            let valid = (key == "limit" && s.chars().all(|c| c.is_ascii_digit()))
                || (key == "offset" && s.parse::<i64>().is_ok());
            if let Some(n) = s.parse::<i64>().ok().filter(|_| valid) {
                o.insert(key.into(), json!(n));
            }
        }
    }
    if let Some(n) = o.get("limit").and_then(Value::as_i64) {
        if n > 2000 {
            o.insert("limit".into(), json!(2000));
        } else if n < 1 {
            o.shift_remove("limit");
        }
    }
    if o.get("offset")
        .and_then(Value::as_i64)
        .is_some_and(|n| n < 0)
    {
        o.insert("offset".into(), json!(0));
    }
    if o.contains_key("pages") {
        let valid = o
            .get("file_path")
            .and_then(Value::as_str)
            .is_some_and(|p| p.to_ascii_lowercase().ends_with(".pdf"))
            && o.get("pages").and_then(Value::as_str).is_some_and(|p| {
                let a: Vec<_> = p.split('-').collect();
                (a.len() == 1 || a.len() == 2)
                    && a.iter()
                        .all(|x| !x.is_empty() && x.chars().all(|c| c.is_ascii_digit()))
            });
        if !valid {
            o.shift_remove("pages");
        }
    }
}

// open-sse/translator/response/openai-to-claude.js:72-264
pub fn openai_to_claude_response(chunk: Value, state: &mut Value) -> Result<Value, String> {
    let choices = prop(&chunk, "choices");
    if !truthy(&chunk)
        || !choices.is_array()
        || choices.as_array().and_then(|a| a.first()).is_none()
    {
        return Ok(Value::Null);
    }
    let choice = choices[0].clone();
    let delta = prop(&choice, "delta");
    let mut results = Vec::new();
    let usage = prop(&chunk, "usage");
    if (usage.is_object() || usage.is_array()) && !is_undef(&usage) {
        let p = prop(&usage, "prompt_tokens").as_i64().unwrap_or(0);
        let o = prop(&usage, "completion_tokens").as_i64().unwrap_or(0);
        let details = prop(&usage, "prompt_tokens_details");
        let cr = prop(&details, "cached_tokens").as_i64().unwrap_or(0);
        let cc = prop(&details, "cache_creation_tokens")
            .as_i64()
            .unwrap_or(0);
        let mut u = json!({"input_tokens":p-cr-cc,"output_tokens":o});
        if cr > 0 {
            u["cache_read_input_tokens"] = json!(cr);
        }
        if cc > 0 {
            u["cache_creation_input_tokens"] = json!(cc);
        }
        set(state, "usage", u);
    }
    if !truthy(&prop(state, "messageStartSent")) {
        set(state, "messageStartSent", json!(true));
        let id = prop(&chunk, "id")
            .as_str()
            .map(|s| s.replace("chatcmpl-", ""))
            .unwrap_or_else(|| format!("msg_{}", pinned::now_ms() as i64));
        let id = if id.is_empty() || id == "chat" || id.len() < 8 {
            prop(&prop(&chunk, "extend_fields"), "requestId")
                .as_str()
                .or(prop(&prop(&chunk, "extend_fields"), "traceId").as_str())
                .unwrap_or("")
                .to_string()
        } else {
            id
        };
        let id = if id.is_empty() {
            format!("msg_{}", pinned::now_ms() as i64)
        } else {
            id
        };
        set(state, "messageId", json!(id));
        let model = prop(&chunk, "model")
            .as_str()
            .unwrap_or(MODEL_FALLBACK)
            .to_string();
        set(state, "model", json!(model));
        set(state, "nextBlockIndex", json!(0));
        results.push(json!({
            "type": "message_start",
            "message": {
                "id": id,
                "type": "message",
                "role": ROLE::ASSISTANT,
                "model": model,
                "content": [],
                "stop_reason": null,
                "stop_sequence": null,
                "usage": {"input_tokens": 0, "output_tokens": 0}
            }
        }));
    }
    let reasoning = nr_xlate_shared::concerns_reasoning::extract_reasoning_text(delta.clone())?;
    if truthy(&reasoning) {
        stop_text(state, &mut results);
        if !truthy(&prop(state, "thinkingBlockStarted")) {
            let n = prop(state, "nextBlockIndex").as_i64().unwrap_or(0);
            set(state, "nextBlockIndex", json!(n + 1));
            set(state, "thinkingBlockIndex", json!(n));
            set(state, "thinkingBlockStarted", json!(true));
            results.push(json!({
                "type": "content_block_start",
                "index": n,
                "content_block": {"type": CLAUDE_BLOCK::THINKING, "thinking": ""}
            }));
        }
        results.push(json!({
            "type": "content_block_delta",
            "index": prop(state, "thinkingBlockIndex"),
            "delta": {"type": "thinking_delta", "thinking": reasoning}
        }));
    }
    let text =
        nr_xlate_shared::formats_gemini::extract_text_content(prop(&delta, "content"), None)?;
    if truthy(&text) {
        stop_thinking(state, &mut results);
        if !truthy(&prop(state, "textBlockStarted")) {
            let n = prop(state, "nextBlockIndex").as_i64().unwrap_or(0);
            set(state, "nextBlockIndex", json!(n + 1));
            set(state, "textBlockIndex", json!(n));
            set(state, "textBlockStarted", json!(true));
            set(state, "textBlockClosed", json!(false));
            results.push(json!({"type":"content_block_start","index":n,"content_block":{"type":CLAUDE_BLOCK::TEXT,"text":""}}));
        }
        results.push(json!({
            "type": "content_block_delta",
            "index": prop(state, "textBlockIndex"),
            "delta": {"type": "text_delta", "text": text}
        }));
    }
    let calls = prop(&delta, "tool_calls");
    if let Some(arr) = calls.as_array() {
        let mut entries = map_entries(state, "toolCalls")?;
        for tc in arr {
            let idx = nr_jsw::props::nullish(&prop(tc, "index"), &json!(0));
            if truthy(&prop(tc, "id")) && !map_has(&entries, &idx) {
                stop_thinking(state, &mut results);
                stop_text(state, &mut results);
                let n = prop(state, "nextBlockIndex").as_i64().unwrap_or(0);
                set(state, "nextBlockIndex", json!(n + 1));
                let f = prop(tc, "function");
                let raw = prop(&f, "name").as_str().unwrap_or("").to_string();
                let info = json!({"id":prop(tc,"id"),"name":raw,"blockIndex":n});
                map_set(state, "toolCalls", idx.clone(), info);
                entries = map_entries(state, "toolCalls")?;
                let name = raw.strip_prefix(PREFIX).unwrap_or(&raw);
                results.push(json!({
                    "type": "content_block_start",
                    "index": n,
                    "content_block": {
                        "type": CLAUDE_BLOCK::TOOL_USE,
                        "id": prop(tc, "id"),
                        "name": name,
                        "input": {}
                    }
                }));
            }
            let f = prop(tc, "function");
            let arg = prop(&f, "arguments");
            if let Some(info) = map_get(&entries, &idx).filter(|_| truthy(&arg)) {
                let mut buffers = map_entries(state, "toolArgBuffers").unwrap_or_default();
                let old = map_get(&buffers, &idx)
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default();
                map_set(
                    state,
                    "toolArgBuffers",
                    idx,
                    json!(format!("{}{}", old, arg.as_str().unwrap_or(""))),
                );
                buffers = map_entries(state, "toolArgBuffers").unwrap_or_default();
                let _ = (&info, &buffers);
            }
        }
    }
    let finish = prop(&choice, "finish_reason");
    if truthy(&finish) {
        stop_thinking(state, &mut results);
        stop_text(state, &mut results);
        for (idx, info) in map_entries(state, "toolCalls")? {
            if let Some(buf) = map_get(
                &map_entries(state, "toolArgBuffers").unwrap_or_default(),
                &idx,
            )
            .and_then(|v| v.as_str().map(str::to_string))
            .filter(|buf| !buf.is_empty())
            {
                results.push(json!({
                    "type": "content_block_delta",
                    "index": prop(&info, "blockIndex"),
                    "delta": {
                        "type": "input_json_delta",
                        "partial_json": sanitize(prop(&info, "name").as_str().unwrap_or(""), &buf)
                    }
                }));
            }
            results.push(json!({"type":"content_block_stop","index":prop(&info,"blockIndex")}));
        }
        set(state, "finishReason", finish.clone());
        let u = prop(state, "usage");
        let u = if truthy(&u) {
            u
        } else {
            json!({"input_tokens":0,"output_tokens":0})
        };
        let reason =
            nr_xlate_shared::concerns_finish_reason::from_open_ai_finish(finish, json!("claude"))?;
        results.push(json!({"type":"message_delta","delta":{"stop_reason":reason},"usage":u}));
        results.push(json!({"type":"message_stop"}));
    }
    if results.is_empty() {
        Ok(Value::Null)
    } else {
        Ok(Value::Array(results))
    }
}
