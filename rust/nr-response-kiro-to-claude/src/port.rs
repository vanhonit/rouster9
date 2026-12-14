//! Rust port of `open-sse/translator/response/kiro-to-claude.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

mod pinned;

fn opt(v: &Value, key: &str) -> Value {
    nr_jsw::props::opt(v, key)
}

fn truthy_prop(v: &Value, key: &str) -> bool {
    nr_jsw::truthy(&opt(v, key))
}

fn set(v: &mut Value, key: &str, value: Value) -> Result<(), String> {
    nr_jsw::props::set(v, key, value)
}

fn map_entries(v: &Value) -> Option<&Vec<Value>> {
    v.as_object()?.get("$map")?.as_array()
}

fn map_get(v: &Value, key: &Value) -> Option<Value> {
    map_entries(v)?.iter().find_map(|pair| {
        let pair = pair.as_array()?;
        (pair.first()? == key).then(|| pair.get(1).cloned().unwrap_or(Value::Null))
    })
}

fn map_set(v: &mut Value, key: &Value, value: Value) {
    if let Some(entries) = v.get_mut("$map").and_then(Value::as_array_mut) {
        if let Some(pair) = entries
            .iter_mut()
            .find(|pair| pair.get(0) == Some(key))
            .and_then(Value::as_array_mut)
        {
            if pair.len() > 1 {
                pair[1] = value;
            } else {
                pair.push(value);
            }
            return;
        }
        entries.push(json!([key, value]));
    }
}

fn empty_map() -> Value {
    json!({"$map": []})
}

fn restore_tool_name(state: &Value, name: Value) -> Value {
    let raw = if nr_jsw::truthy(&name) {
        name
    } else {
        Value::String(String::new())
    };
    let map = opt(state, "toolNameMap");
    let map = if nr_jsw::truthy(&map) {
        map
    } else {
        opt(state, "_toolNameMap")
    };
    if let Some(key) = raw.as_str() {
        let key = Value::String(key.to_owned());
        if let Some(mapped) = map_get(&map, &key) {
            return mapped;
        }
    }
    raw
}

fn stop_thinking(state: &mut Value, results: &mut Vec<Value>) -> Result<(), String> {
    if truthy_prop(state, "thinkingBlockStarted") {
        results.push(json!({"type":"content_block_stop", "index":opt(state,"thinkingBlockIndex")}));
        set(state, "thinkingBlockStarted", Value::Bool(false))?;
    }
    Ok(())
}

fn stop_text(state: &mut Value, results: &mut Vec<Value>) -> Result<(), String> {
    if !truthy_prop(state, "textBlockStarted") || truthy_prop(state, "textBlockClosed") {
        return Ok(());
    }
    set(state, "textBlockClosed", Value::Bool(true))?;
    results.push(json!({"type":"content_block_stop", "index":opt(state,"textBlockIndex")}));
    set(state, "textBlockStarted", Value::Bool(false))?;
    Ok(())
}

fn finish_reason(reason: &Value) -> &'static str {
    match reason.as_str() {
        Some("stop") => "end_turn",
        Some("length") => "max_tokens",
        Some("tool_calls") => "tool_use",
        _ => "end_turn",
    }
}

fn parse_chunk(text: &str) -> Option<Value> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed == "[DONE]" {
        return None;
    }
    let body = trimmed.strip_prefix("data:").map_or(trimmed, str::trim);
    serde_json::from_str(body).ok()
}

fn numeric_or_zero(v: &Value) -> Value {
    if v.is_number() { v.clone() } else { json!(0) }
}

// file.js:57-228
pub fn kiro_to_claude_response(chunk: Value, state: &mut Value) -> Result<Value, String> {
    let data = if let Some(text) = chunk.as_str() {
        match parse_chunk(text) {
            Some(v) => v,
            None => return Ok(Value::Null),
        }
    } else {
        chunk
    };
    let choices = opt(&data, "choices");
    let Some(choice) = choices.as_array().and_then(|a| a.first()) else {
        return Ok(Value::Null);
    };
    let mut results = Vec::new();
    let delta = {
        let d = opt(choice, "delta");
        if nr_jsw::truthy(&d) { d } else { json!({}) }
    };

    let usage = opt(&data, "usage");
    if nr_jsw::is_object(&usage) && !usage.is_null() {
        let prompt = opt(&usage, "prompt_tokens");
        let output = opt(&usage, "completion_tokens");
        let mut u = json!({"input_tokens":numeric_or_zero(&prompt),"output_tokens":numeric_or_zero(&output)});
        let cache_read = {
            let x = opt(&usage, "cache_read_input_tokens");
            if !nr_jsw::is_undefined(&x) && !x.is_null() {
                x
            } else {
                opt(&opt(&usage, "prompt_tokens_details"), "cached_tokens")
            }
        };
        let cache_creation = {
            let x = opt(&usage, "cache_creation_input_tokens");
            if !nr_jsw::is_undefined(&x) && !x.is_null() {
                x
            } else {
                opt(
                    &opt(&usage, "prompt_tokens_details"),
                    "cache_creation_tokens",
                )
            }
        };
        if cache_read.is_number() {
            set(&mut u, "cache_read_input_tokens", cache_read)?;
        }
        if cache_creation.is_number() {
            set(&mut u, "cache_creation_input_tokens", cache_creation)?;
        }
        set(state, "usage", u)?;
    }

    if !truthy_prop(state, "messageStartSent") {
        set(state, "messageStartSent", Value::Bool(true))?;
        let id = opt(&data, "id");
        let id = if let Some(s) = id.as_str() {
            Value::String(s.replacen("chatcmpl-", "", 1))
        } else {
            Value::String(format!("msg_{:.0}", pinned::now_ms()))
        };
        let id = if nr_jsw::truthy(&id) {
            id
        } else {
            Value::String(format!("msg_{:.0}", pinned::now_ms()))
        };
        let model = {
            let x = opt(&data, "model");
            if nr_jsw::truthy(&x) {
                x
            } else {
                Value::String("kiro".into())
            }
        };
        set(state, "messageId", id.clone())?;
        set(state, "model", model.clone())?;
        set(state, "nextBlockIndex", json!(0))?;
        results.push(json!({
            "type":"message_start",
            "message":{"id":id,"type":"message","role":"assistant","model":model,
            "content":[],"stop_reason":null,"stop_sequence":null,
            "usage":{"input_tokens":0,"output_tokens":0}}
        }));
    }

    let reasoning = {
        let x = opt(&delta, "reasoning_content");
        if nr_jsw::truthy(&x) {
            x
        } else {
            opt(&delta, "reasoning")
        }
    };
    if nr_jsw::truthy(&reasoning) {
        stop_text(state, &mut results)?;
        if !truthy_prop(state, "thinkingBlockStarted") {
            let index = opt(state, "nextBlockIndex");
            set(state, "thinkingBlockIndex", index.clone())?;
            set(
                state,
                "nextBlockIndex",
                json!(index.as_i64().unwrap_or(0) + 1),
            )?;
            set(state, "thinkingBlockStarted", Value::Bool(true))?;
            results.push(json!({"type":"content_block_start","index":index,"content_block":{"type":"thinking","thinking":""}}));
        }
        results.push(json!({
            "type":"content_block_delta", "index":opt(state,"thinkingBlockIndex"),
            "delta":{"type":"thinking_delta","thinking":reasoning}
        }));
    }

    let content = opt(&delta, "content");
    if nr_jsw::truthy(&content) {
        stop_thinking(state, &mut results)?;
        if !truthy_prop(state, "textBlockStarted") {
            let index = opt(state, "nextBlockIndex");
            set(state, "textBlockIndex", index.clone())?;
            set(
                state,
                "nextBlockIndex",
                json!(index.as_i64().unwrap_or(0) + 1),
            )?;
            set(state, "textBlockStarted", Value::Bool(true))?;
            set(state, "textBlockClosed", Value::Bool(false))?;
            results.push(json!({"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}));
        }
        results.push(json!({
            "type":"content_block_delta", "index":opt(state,"textBlockIndex"),
            "delta":{"type":"text_delta","text":content}
        }));
    }

    let calls = opt(&delta, "tool_calls");
    if let Some(calls) = calls.as_array() {
        if !truthy_prop(state, "toolCalls") {
            set(state, "toolCalls", empty_map())?;
        }
        if !truthy_prop(state, "toolArgBuffers") {
            set(state, "toolArgBuffers", empty_map())?;
        }
        for tc in calls {
            let idx = opt(tc, "index");
            let idx = if nr_jsw::is_undefined(&idx) || idx.is_null() {
                json!(0)
            } else {
                idx
            };
            let key = idx.clone();
            let id = opt(tc, "id");
            if nr_jsw::truthy(&id) {
                stop_thinking(state, &mut results)?;
                stop_text(state, &mut results)?;
                let block = opt(state, "nextBlockIndex");
                set(
                    state,
                    "nextBlockIndex",
                    json!(block.as_i64().unwrap_or(0) + 1),
                )?;
                let name = restore_tool_name(state, opt(&opt(tc, "function"), "name"));
                let mut tool_calls = opt(state, "toolCalls");
                map_set(
                    &mut tool_calls,
                    &key,
                    json!({"id":id,"name":name,"blockIndex":block}),
                );
                set(state, "toolCalls", tool_calls)?;
                results.push(json!({
                    "type":"content_block_start", "index":block,
                    "content_block":{"type":"tool_use","id":id,"name":name,"input":{}}
                }));
            }
            let arguments = opt(&opt(tc, "function"), "arguments");
            if nr_jsw::truthy(&arguments) {
                let mut buffers = opt(state, "toolArgBuffers");
                let old = map_get(&buffers, &key)
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default();
                let arg = arguments.as_str().unwrap_or("");
                map_set(&mut buffers, &key, Value::String(format!("{old}{arg}")));
                set(state, "toolArgBuffers", buffers)?;
            }
        }
    }

    let reason = opt(choice, "finish_reason");
    if nr_jsw::truthy(&reason) {
        stop_thinking(state, &mut results)?;
        stop_text(state, &mut results)?;
        let calls = opt(state, "toolCalls");
        if let Some(entries) = map_entries(&calls) {
            for pair in entries {
                let info = pair.get(1).cloned().unwrap_or(Value::Null);
                let idx = opt(&info, "blockIndex");
                let key = pair
                    .as_array()
                    .and_then(|values| values.first())
                    .cloned()
                    .unwrap_or(Value::Null);
                if let Some(buffered) =
                    map_get(&opt(state, "toolArgBuffers"), &key).filter(nr_jsw::truthy)
                {
                    results.push(json!({
                        "type":"content_block_delta", "index":idx,
                        "delta":{"type":"input_json_delta","partial_json":buffered}
                    }));
                }
                results.push(json!({"type":"content_block_stop","index":idx}));
            }
        }
        set(state, "finishReason", reason.clone())?;
        let usage = {
            let x = opt(state, "usage");
            if nr_jsw::truthy(&x) {
                x
            } else {
                json!({"input_tokens":0,"output_tokens":0})
            }
        };
        results.push(json!({"type":"message_delta","delta":{"stop_reason":finish_reason(&reason)},"usage":usage}));
        results.push(json!({"type":"message_stop"}));
    }
    Ok(if results.is_empty() {
        Value::Null
    } else {
        Value::Array(results)
    })
}

// file.js:235-282
pub fn kiro_to_claude_non_streaming(data: Value) -> Result<Value, String> {
    let mut content = Vec::new();
    let choice = opt(&data, "choices")
        .as_array()
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or(Value::Null);
    let message = {
        let x = opt(&choice, "message");
        if nr_jsw::truthy(&x) { x } else { json!({}) }
    };
    let text = opt(&message, "content");
    if nr_jsw::truthy(&text) {
        content.push(json!({"type":"text","text":text}));
    }
    if let Some(calls) = opt(&message, "tool_calls").as_array() {
        for tc in calls {
            let args = opt(&opt(tc, "function"), "arguments");
            let input = if let Some(s) = args.as_str() {
                serde_json::from_str(s).unwrap_or_else(|_| json!({}))
            } else if nr_jsw::truthy(&args) {
                args
            } else {
                json!({})
            };
            let id = {
                let x = opt(tc, "id");
                if nr_jsw::truthy(&x) {
                    x
                } else {
                    Value::String(format!("toolu_{:.0}", pinned::now_ms()))
                }
            };
            let name = restore_tool_name(&data, opt(&opt(tc, "function"), "name"));
            content.push(json!({
                "type":"tool_use", "id":id, "name":name, "input":input
            }));
        }
    }
    let usage = opt(&data, "usage");
    let prompt = opt(&usage, "prompt_tokens");
    let output = opt(&usage, "completion_tokens");
    let cr = {
        let x = opt(&usage, "cache_read_input_tokens");
        if !nr_jsw::is_undefined(&x) && !x.is_null() {
            x
        } else {
            opt(&opt(&usage, "prompt_tokens_details"), "cached_tokens")
        }
    };
    let cc = {
        let x = opt(&usage, "cache_creation_input_tokens");
        if !nr_jsw::is_undefined(&x) && !x.is_null() {
            x
        } else {
            opt(
                &opt(&usage, "prompt_tokens_details"),
                "cache_creation_tokens",
            )
        }
    };
    let model = {
        let x = opt(&data, "model");
        if nr_jsw::truthy(&x) {
            x
        } else {
            Value::String("kiro".into())
        }
    };
    let reason = {
        let x = opt(&choice, "finish_reason");
        if nr_jsw::truthy(&x) {
            x
        } else {
            Value::String("stop".into())
        }
    };
    let mut usage_out = json!({
        "input_tokens": if nr_jsw::truthy(&prompt) { prompt } else { json!(0) },
        "output_tokens": if nr_jsw::truthy(&output) { output } else { json!(0) },
    });
    if cr.is_number() {
        set(&mut usage_out, "cache_read_input_tokens", cr)?;
    }
    if cc.is_number() {
        set(&mut usage_out, "cache_creation_input_tokens", cc)?;
    }
    Ok(json!({
        "id": format!("msg_{:.0}", pinned::now_ms()), "type": "message", "role": "assistant",
        "content": content, "model": model, "stop_reason": finish_reason(&reason), "usage": usage_out,
    }))
}
