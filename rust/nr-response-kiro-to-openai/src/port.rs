//! Rust port of `open-sse/translator/response/kiro-to-openai.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Value, json};

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn set(v: &mut Value, key: &str, value: Value) -> Result<(), String> {
    match v {
        Value::Object(_) => nr_jsw::props::set(v, key, value),
        Value::Array(_) | Value::Number(_) => Ok(()),
        Value::Null => Err("TypeError: Cannot create property 'responseId' on null".into()),
        Value::Bool(b) => Err(format!(
            "TypeError: Cannot create property 'responseId' on boolean '{b}'."
        )),
        Value::String(s) => Err(format!(
            "TypeError: Cannot create property 'responseId' on string '{s}'."
        )),
    }
}

fn map_lookup(state: &Value, name: &Value) -> Option<Value> {
    let map = prop(state, "toolNameMap");
    let key = name.as_str()?;
    map.get("$map")
        .and_then(Value::as_array)
        .and_then(|pairs| {
            pairs
                .iter()
                .find(|pair| pair.get(0).and_then(Value::as_str) == Some(key))
        })
        .and_then(|pair| pair.get(1).cloned())
}

fn restore_tool_name(state: &Value, name: Value) -> Value {
    match (nr_jsw::truthy(&name), map_lookup(state, &name)) {
        (true, Some(mapped)) => mapped,
        _ => name,
    }
}

fn chunk_meta(state: &Value) -> Value {
    json!({
        "id": prop(state, "responseId"),
        "created": prop(state, "created"),
        "model": if nr_jsw::truthy(&prop(state, "model")) { prop(state, "model") } else { Value::String("kiro".into()) },
    })
}

fn build_chunk(state: &Value, delta: Value, finish: Value) -> Result<Value, String> {
    nr_xlate_shared::concerns_chunk::build_chunk(chunk_meta(state), delta, finish)
}

fn parse_sse(chunk: &str) -> Value {
    let mut event_type = String::new();
    let mut event_data = String::new();
    for line in chunk.split('\n') {
        if let Some(value) = line.strip_prefix("event:") {
            event_type = value.trim().to_owned();
        } else if let Some(value) = line.strip_prefix(":event-type:") {
            event_type = value.trim().to_owned();
        } else if let Some(value) = line.strip_prefix("data:") {
            event_data = value.trim().to_owned();
        } else if line.starts_with(":content-type:") {
        } else if !line.trim().is_empty() && !line.starts_with(':') {
            event_data = line.trim().to_owned();
        }
    }
    if event_data.is_empty() {
        return crate::js::undefined();
    }
    let mut data =
        serde_json::from_str::<Value>(&event_data).unwrap_or_else(|_| json!({"text": event_data}));
    if let Value::Object(object) = &mut data {
        object.insert("_eventType".into(), Value::String(event_type));
    }
    data
}

fn event_type(data: &Value) -> Value {
    let event = prop(data, "_eventType");
    if nr_jsw::truthy(&event) {
        event
    } else {
        prop(data, "event")
    }
}

fn object_or_null(v: &Value) -> Result<(), String> {
    if v.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'responseId')".into());
    }
    if v.is_array() {
        return Ok(());
    }
    if !v.is_object() {
        let kind = match v {
            Value::Bool(_) => "boolean",
            Value::String(_) => "string",
            _ => "number",
        };
        return Err(format!(
            "TypeError: Cannot create property 'responseId' on {kind} '{}'.",
            nr_jsw::to_string(v)
        ));
    }
    Ok(())
}

// open-sse/translator/response/kiro-to-openai.js:31-181
pub fn kiro_to_open_ai_response(
    chunk: serde_json::Value,
    state: &mut serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !nr_jsw::truthy(&chunk) {
        return Ok(Value::Null);
    }

    if chunk.get("object") == Some(&Value::String("chat.completion.chunk".into()))
        && chunk.get("choices").is_some()
    {
        let map = prop(state, "toolNameMap");
        if !map.get("$map").is_some() || map.get("$map").and_then(Value::as_array).is_none() {
            return Ok(chunk);
        }
        let mut out = chunk.clone();
        if let Some(choices) = out.get_mut("choices").and_then(Value::as_array_mut) {
            for choice in choices {
                if let Some(calls) = choice
                    .get_mut("delta")
                    .and_then(|d| d.get_mut("tool_calls"))
                    .and_then(Value::as_array_mut)
                {
                    for call in calls {
                        let name = call.get("function").and_then(|f| f.get("name")).cloned();
                        if let Some(name) = name {
                            let restored = restore_tool_name(state, name);
                            if let Some(function) =
                                call.get_mut("function").and_then(Value::as_object_mut)
                            {
                                function.insert("name".into(), restored);
                            }
                        }
                    }
                }
            }
        }
        return Ok(out);
    }

    let data = if let Some(text) = chunk.as_str() {
        parse_sse(text)
    } else {
        chunk
    };
    if nr_jsw::is_undefined(&data) {
        return Ok(Value::Null);
    }
    object_or_null(state)?;
    if !nr_jsw::truthy(&prop(state, "responseId")) {
        let now = pinned::now_ms();
        set(
            state,
            "responseId",
            Value::String(format!("chatcmpl-{}", nr_jsw::number_to_string(now))),
        )?;
        set(state, "created", crate::js::number((now / 1000.0).floor()))?;
        set(state, "chunkIndex", crate::js::number(0.0))?;
    }
    let typ = event_type(&data);
    let index = prop(state, "chunkIndex");
    let first = index.as_f64().unwrap_or(0.0) == 0.0;

    if typ == "assistantResponseEvent" || data.get("assistantResponseEvent").is_some() {
        let nested = prop(&data, "assistantResponseEvent");
        let content = if nr_jsw::is_object(&nested) {
            prop(&nested, "content")
        } else {
            prop(&data, "content")
        };
        if !nr_jsw::truthy(&content) {
            return Ok(Value::Null);
        }
        let delta = if first {
            json!({"role": nr_xlate_consts::ROLE::ASSISTANT, "content": content})
        } else {
            json!({"content": content})
        };
        let out = build_chunk(state, delta, Value::Null)?;
        set(
            state,
            "chunkIndex",
            crate::js::number(index.as_f64().unwrap_or(0.0) + 1.0),
        )?;
        return Ok(out);
    }
    if typ == "reasoningContentEvent" || data.get("reasoningContentEvent").is_some() {
        let reasoning = prop(&data, "reasoningContentEvent");
        let content = if reasoning.is_string() {
            reasoning
        } else {
            let text = prop(&reasoning, "text");
            if nr_jsw::truthy(&text) {
                text
            } else {
                let content = prop(&reasoning, "content");
                if nr_jsw::truthy(&content) {
                    content
                } else {
                    prop(&data, "content")
                }
            }
        };
        if !nr_jsw::truthy(&content) {
            return Ok(Value::Null);
        }
        let delta =
            nr_xlate_shared::concerns_reasoning::reasoning_delta(content, Value::Bool(first))?;
        let out = build_chunk(state, delta, Value::Null)?;
        set(
            state,
            "chunkIndex",
            crate::js::number(index.as_f64().unwrap_or(0.0) + 1.0),
        )?;
        return Ok(out);
    }
    if typ == "toolUseEvent" || data.get("toolUseEvent").is_some() {
        set(state, "hadToolUse", Value::Bool(true))?;
        let tool = prop(&data, "toolUseEvent");
        let id = prop(&tool, "toolUseId");
        let id = if nr_jsw::truthy(&id) {
            id
        } else {
            nr_xlate_shared::concerns_tool_call::fallback_tool_call_id(index.clone())?
        };
        let name = restore_tool_name(state, prop(&tool, "name"));
        let input = prop(&tool, "input");
        let input = if nr_jsw::truthy(&input) {
            input
        } else {
            json!({})
        };
        let arguments = serde_json::to_string(&input).map_err(|e| e.to_string())?;
        let call = json!({
            "index": 0,
            "id": id,
            "type": nr_xlate_consts::OPENAI_BLOCK::FUNCTION,
            "function": {"name": name, "arguments": arguments},
        });
        let delta = if first {
            json!({"role": nr_xlate_consts::ROLE::ASSISTANT, "tool_calls": [call]})
        } else {
            json!({"tool_calls": [call]})
        };
        let out = build_chunk(state, delta, Value::Null)?;
        set(
            state,
            "chunkIndex",
            crate::js::number(index.as_f64().unwrap_or(0.0) + 1.0),
        )?;
        return Ok(out);
    }
    if typ == "messageStopEvent" || typ == "done" || data.get("messageStopEvent").is_some() {
        let reason = if nr_jsw::truthy(&prop(state, "hadToolUse")) {
            "tool_use"
        } else {
            "stop"
        };
        let finish = nr_xlate_shared::concerns_finish_reason::to_open_ai_finish(
            Value::String(reason.into()),
            Value::String("kiro".into()),
        )?;
        set(state, "finishReason", finish.clone())?;
        let mut out = build_chunk(state, json!({}), finish)?;
        let usage = prop(state, "usage");
        if let (true, Value::Object(object)) = (nr_jsw::is_object(&usage), &mut out) {
            object.insert("usage".into(), usage);
        }
        return Ok(out);
    }
    if typ == "usageEvent" || data.get("usageEvent").is_some() {
        let usage = nr_xlate_shared::concerns_usage::to_open_ai_usage(
            prop(&data, "usageEvent"),
            Value::String("kiro".into()),
        )?;
        if !usage.is_null() {
            set(state, "usage", usage)?;
        }
        return Ok(Value::Null);
    }
    Ok(Value::Null)
}
