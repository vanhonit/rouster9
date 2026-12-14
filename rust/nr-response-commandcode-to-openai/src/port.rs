//! The Rust port of `open-sse/translator/response/commandcode-to-openai.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_xlate_consts::{OPENAI_BLOCK, ROLE};
use serde_json::{Map, Value, json};

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}
fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}
fn num(v: &Value) -> f64 {
    nr_jsw::to_number(v)
}
fn map_entries(v: &Value) -> Vec<(Value, Value)> {
    prop(v, "$map")
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|pair| {
            let a = pair.as_array()?;
            Some((a.first()?.clone(), a.get(1)?.clone()))
        })
        .collect()
}
fn map_get(v: &Value, key: &Value) -> Option<Value> {
    map_entries(v)
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, value)| value)
}
fn map_set(state: &mut Value, key: Value, value: Value) {
    let mut entries = map_entries(&prop(state, "toolIndexById"));
    if let Some((_, old)) = entries.iter_mut().find(|(k, _)| *k == key) {
        *old = value;
    } else {
        entries.push((key, value));
    }
    let pairs: Vec<Value> = entries.into_iter().map(|(k, v)| json!([k, v])).collect();
    if let Some(object) = state.as_object_mut() {
        object.insert("toolIndexById".into(), json!({"$map": pairs}));
    }
}
fn set_add(state: &mut Value, key: Value) {
    let mut values = prop(state, "openTools")
        .get("$set")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !values.iter().any(|v| v == &key) {
        values.push(key);
    }
    if let Some(object) = state.as_object_mut() {
        object.insert("openTools".into(), json!({"$set": values}));
    }
}
fn ensure_state(state: &mut Value, model: Value) {
    if truthy(&prop(state, "responseId")) {
        return;
    }
    let existing = prop(state, "model");
    if let Some(object) = state.as_object_mut() {
        let now = pinned::now_ms();
        object.insert(
            "responseId".into(),
            Value::String(format!("chatcmpl-{now:.0}")),
        );
        object.insert("created".into(), json!((now / 1000.0).floor()));
        object.insert(
            "model".into(),
            if truthy(&existing) {
                existing
            } else if truthy(&model) {
                model
            } else {
                Value::String("commandcode".into())
            },
        );
        object.insert("chunkIndex".into(), json!(0));
        object.insert("toolIndex".into(), json!(0));
        object.insert("toolIndexById".into(), json!({"$map": []}));
        object.insert("openTools".into(), json!({"$set": []}));
        object.insert("openText".into(), json!(false));
        object.insert("finishReason".into(), Value::Null);
        object.insert("usage".into(), Value::Null);
    }
}
fn make_chunk(state: &Value, delta: Value, finish: Value) -> Result<Value, String> {
    nr_xlate_shared::concerns_chunk::build_chunk(
        json!({"id": prop(state, "responseId"), "created": prop(state, "created"),
            "model": prop(state, "model")}),
        delta,
        finish,
    )
}
fn finish_reason(reason: Value) -> Result<Value, String> {
    nr_xlate_shared::concerns_finish_reason::to_open_ai_finish(reason, json!("commandcode"))
}
fn parse_chunk(chunk: Value) -> Option<Value> {
    if let Value::String(text) = chunk {
        let line = text.trim().to_string();
        if line.is_empty() {
            return None;
        }
        let json_text = line.strip_prefix("data:").map(str::trim).unwrap_or(&line);
        if json_text.is_empty() || json_text == "[DONE]" {
            return None;
        }
        return nr_jsw::parse(json_text);
    }
    Some(chunk)
}

// file.js:27-39, 42-50, 52-180
pub fn command_code_to_open_ai_response(chunk: Value, state: &mut Value) -> Result<Value, String> {
    if !truthy(&chunk) {
        return Ok(Value::Null);
    }
    let Some(event) = parse_chunk(chunk) else {
        return Ok(Value::Null);
    };
    if event.is_object() && prop(&event, "object").as_str() == Some("chat.completion.chunk") {
        return Ok(event);
    }
    let event_type = prop(&event, "type");
    if !event.is_object() || !truthy(&event_type) {
        return Ok(Value::Null);
    }
    ensure_state(state, prop(&event, "model"));
    let mut out = Vec::new();
    let index = num(&prop(state, "chunkIndex"));
    match event_type.as_str().unwrap_or("") {
        "text-delta" => {
            let text = if truthy(&prop(&event, "text")) {
                prop(&event, "text")
            } else if truthy(&prop(&event, "delta")) {
                prop(&event, "delta")
            } else {
                Value::String(String::new())
            };
            if truthy(&text) {
                let delta = if index == 0.0 {
                    json!({"role": ROLE::ASSISTANT, "content": text})
                } else {
                    json!({"content": text})
                };
                state["chunkIndex"] = json!(index + 1.0);
                state["openText"] = json!(true);
                out.push(make_chunk(state, delta, Value::Null)?);
            }
        }
        "reasoning-delta" => {
            let text = prop(&event, "text");
            if truthy(&text) {
                let delta = nr_xlate_shared::concerns_reasoning::reasoning_delta(
                    text,
                    json!(index == 0.0),
                )?;
                state["chunkIndex"] = json!(index + 1.0);
                out.push(make_chunk(state, delta, Value::Null)?);
            }
        }
        "tool-input-start" => {
            let id = if truthy(&prop(&event, "id")) {
                prop(&event, "id")
            } else if truthy(&prop(&event, "toolCallId")) {
                prop(&event, "toolCallId")
            } else {
                nr_xlate_shared::concerns_tool_call::fallback_tool_call_id(prop(
                    state,
                    "toolIndex",
                ))?
            };
            let idx = map_get(&prop(state, "toolIndexById"), &id).unwrap_or_else(|| {
                let x = prop(state, "toolIndex");
                state["toolIndex"] = json!(num(&x) + 1.0);
                map_set(state, id.clone(), x.clone());
                x
            });
            set_add(state, id.clone());
            let mut delta = Map::new();
            if index == 0.0 {
                delta.insert("role".into(), json!(ROLE::ASSISTANT));
            }
            delta.insert("tool_calls".into(), json!([{"index": idx, "id": id,
                "type": OPENAI_BLOCK::FUNCTION, "function": {"name":
                if truthy(&prop(&event, "toolName")) { prop(&event, "toolName") } else { json!("") },
                "arguments": ""}}]));
            state["chunkIndex"] = json!(index + 1.0);
            out.push(make_chunk(state, Value::Object(delta), Value::Null)?);
        }
        "tool-input-delta" => {
            let id = if truthy(&prop(&event, "id")) {
                prop(&event, "id")
            } else {
                prop(&event, "toolCallId")
            };
            let Some(idx) = map_get(&prop(state, "toolIndexById"), &id) else {
                return Ok(Value::Null);
            };
            let arg = if truthy(&prop(&event, "delta")) {
                prop(&event, "delta")
            } else if truthy(&prop(&event, "inputTextDelta")) {
                prop(&event, "inputTextDelta")
            } else {
                json!("")
            };
            out.push(make_chunk(
                state,
                json!({"tool_calls": [{"index": idx, "function": {"arguments": arg}}]}),
                Value::Null,
            )?);
        }
        "tool-call" => {
            let id = prop(&event, "toolCallId");
            if map_get(&prop(state, "toolIndexById"), &id).is_none() {
                let idx = prop(state, "toolIndex");
                state["toolIndex"] = json!(num(&idx) + 1.0);
                map_set(state, id.clone(), idx.clone());
                let input = prop(&event, "input");
                let args = if let Some(s) = input.as_str() {
                    s.to_string()
                } else {
                    serde_json::to_string(&if nr_jsw::is_undefined(&input) || input.is_null() {
                        json!({})
                    } else {
                        input
                    })
                    .unwrap_or_default()
                };
                let mut delta = Map::new();
                if index == 0.0 {
                    delta.insert("role".into(), json!(ROLE::ASSISTANT));
                }
                delta.insert("tool_calls".into(), json!([{"index": idx, "id": id, "type": OPENAI_BLOCK::FUNCTION,
                    "function": {"name": if truthy(&prop(&event, "toolName")) { prop(&event, "toolName") } else { json!("") }, "arguments": args}}]));
                state["chunkIndex"] = json!(index + 1.0);
                out.push(make_chunk(state, Value::Object(delta), Value::Null)?);
            }
        }
        "finish-step" => {
            state["finishReason"] = finish_reason(prop(&event, "finishReason"))?;
            if truthy(&prop(&event, "usage")) {
                state["usage"] = prop(&event, "usage");
            }
        }
        "finish" => {
            let saved = prop(state, "finishReason");
            let reason = if truthy(&saved) {
                saved
            } else {
                finish_reason(if truthy(&prop(&event, "finishReason")) {
                    prop(&event, "finishReason")
                } else {
                    json!("stop")
                })?
            };
            let mut final_chunk = make_chunk(state, json!({}), reason)?;
            let raw = if truthy(&prop(&event, "totalUsage")) {
                prop(&event, "totalUsage")
            } else {
                prop(state, "usage")
            };
            let usage =
                nr_xlate_shared::concerns_usage::to_open_ai_usage(raw, json!("commandcode"))?;
            if !usage.is_null() {
                final_chunk["usage"] = usage;
            }
            out.push(final_chunk);
        }
        "error" => {
            let error = if !nr_jsw::is_undefined(&prop(&event, "error")) {
                prop(&event, "error")
            } else if !nr_jsw::is_undefined(&prop(&event, "message")) {
                prop(&event, "message")
            } else {
                json!("unknown")
            };
            let text = error
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| serde_json::to_string(&error).unwrap_or_default());
            return Err(format!("Error: [CommandCode error: {text}]"));
        }
        _ => {}
    }
    if out.is_empty() {
        Ok(Value::Null)
    } else {
        Ok(Value::Array(out))
    }
}
