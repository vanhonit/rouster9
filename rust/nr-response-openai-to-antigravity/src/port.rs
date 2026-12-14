//! The Rust port of `open-sse/translator/response/openai-to-antigravity.js`.
#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

mod pinned;

fn opt(value: &Value, key: &str) -> Value {
    nr_jsw::props::opt(value, key)
}

fn string_prop(value: &Value, key: &str) -> Option<String> {
    opt(value, key).as_str().map(ToOwned::to_owned)
}

fn truthy_prop(value: &Value, key: &str) -> bool {
    nr_jsw::truthy(&opt(value, key))
}

fn map_lookup(map: &Value, key: &str) -> Result<Option<Value>, String> {
    if map.is_null() || nr_jsw::is_undefined(map) {
        return Ok(None);
    }
    let Some(entries) = map
        .as_object()
        .and_then(|object| object.get("$map"))
        .and_then(Value::as_array)
    else {
        return Err("TypeError: state.toolNameMap?.get is not a function".into());
    };
    Ok(entries.iter().find_map(|entry| {
        let pair = entry.as_array()?;
        (pair.first()?.as_str()? == key)
            .then(|| pair.get(1).cloned().unwrap_or_else(nr_jsw::undefined))
    }))
}

// file.js:10-125
pub fn openai_to_antigravity_response(chunk: Value, state: &mut Value) -> Result<Value, String> {
    if !nr_jsw::truthy(&chunk) {
        return Ok(Value::Null);
    }

    let choice = opt(&chunk, "choices");
    let choice = choice.as_array().and_then(|choices| choices.first());
    let Some(choice) = choice else {
        let usage = opt(&chunk, "usage");
        if nr_jsw::truthy(&usage) {
            nr_jsw::props::set(state, "_usage", usage)?;
        }
        return Ok(Value::Null);
    };

    let delta_value = opt(choice, "delta");
    let delta = if nr_jsw::truthy(&delta_value) {
        delta_value
    } else {
        json!({})
    };
    let finish_reason = opt(choice, "finish_reason");

    if !truthy_prop(state, "_toolCallAccum") {
        nr_jsw::props::set(state, "_toolCallAccum", json!({}))?;
    }
    if !truthy_prop(state, "_responseId") {
        let id = opt(&chunk, "id");
        let response_id = if nr_jsw::truthy(&id) {
            id
        } else {
            Value::String(format!("resp_{:.0}", pinned::now_ms()))
        };
        nr_jsw::props::set(state, "_responseId", response_id)?;
    }
    if !truthy_prop(state, "_modelVersion") {
        let model = opt(&chunk, "model");
        nr_jsw::props::set(
            state,
            "_modelVersion",
            if nr_jsw::truthy(&model) {
                model
            } else {
                Value::String(String::new())
            },
        )?;
    }

    let mut parts = Vec::new();
    let reasoning = nr_xlate_shared::concerns_reasoning::extract_reasoning_text(delta.clone())?;
    if nr_jsw::truthy(&reasoning) {
        parts.push(json!({"thought": true, "text": reasoning}));
    }
    let content = opt(&delta, "content");
    if nr_jsw::truthy(&content) {
        parts.push(json!({"text": content}));
    }

    let tool_calls = opt(&delta, "tool_calls");
    if let Some(calls) = tool_calls.as_array() {
        for tc in calls {
            let index = opt(tc, "index");
            let index = if nr_jsw::truthy(&index) {
                index
            } else {
                json!(0)
            };
            let index_key = nr_jsw::to_string(&index);
            let accum = opt(&opt(state, "_toolCallAccum"), &index_key);
            if !nr_jsw::truthy(&accum) {
                nr_jsw::props::at(state, "_toolCallAccum", |table| {
                    nr_jsw::props::set(
                        table,
                        &index_key,
                        json!({"id":"", "name":"", "arguments":""}),
                    )
                })?;
            }
            let mut accum = opt(&opt(state, "_toolCallAccum"), &index_key);
            let id = opt(tc, "id");
            if nr_jsw::truthy(&id) {
                nr_jsw::props::set(&mut accum, "id", id)?;
            }
            let function = opt(tc, "function");
            let name = opt(&function, "name");
            if nr_jsw::truthy(&name) {
                let old = string_prop(&accum, "name").unwrap_or_default();
                nr_jsw::props::set(
                    &mut accum,
                    "name",
                    Value::String(old + name.as_str().unwrap_or("")),
                )?;
            }
            let arguments = opt(&function, "arguments");
            if nr_jsw::truthy(&arguments) {
                let old = string_prop(&accum, "arguments").unwrap_or_default();
                nr_jsw::props::set(
                    &mut accum,
                    "arguments",
                    Value::String(old + arguments.as_str().unwrap_or("")),
                )?;
            }
            nr_jsw::props::at(state, "_toolCallAccum", |table| {
                nr_jsw::props::set(table, &index_key, accum)
            })?;
        }
        if parts.is_empty() && !nr_jsw::truthy(&finish_reason) {
            return Ok(Value::Null);
        }
    }

    if nr_jsw::truthy(&finish_reason) {
        let accum_table = opt(state, "_toolCallAccum");
        if let Some(table) = accum_table.as_object() {
            for accum in table.values() {
                let arg_text = string_prop(accum, "arguments").unwrap_or_default();
                let args = nr_jsw::parse(&arg_text).unwrap_or_else(|| json!({}));
                let name = string_prop(accum, "name").unwrap_or_default();
                let mapped = map_lookup(&opt(state, "toolNameMap"), &name)?
                    .and_then(|value| value.as_str().map(ToOwned::to_owned))
                    .unwrap_or(name);
                parts.push(json!({"functionCall": {"name": mapped, "args": args}}));
            }
        }
    }

    if parts.is_empty() && !nr_jsw::truthy(&finish_reason) {
        return Ok(Value::Null);
    }
    if parts.is_empty() && nr_jsw::truthy(&finish_reason) {
        parts.push(json!({"text": ""}));
    }

    let mut candidate = Map::new();
    candidate.insert(
        "content".into(),
        json!({"role": nr_xlate_consts::GEMINI_ROLE::MODEL, "parts": parts}),
    );
    if nr_jsw::truthy(&finish_reason) {
        let reason = match finish_reason.as_str() {
            Some(nr_xlate_consts::OPENAI_FINISH::STOP) => nr_xlate_consts::GEMINI_FINISH::STOP,
            Some(nr_xlate_consts::OPENAI_FINISH::LENGTH) => {
                nr_xlate_consts::GEMINI_FINISH::MAX_TOKENS
            }
            Some(nr_xlate_consts::OPENAI_FINISH::TOOL_CALLS) => {
                nr_xlate_consts::GEMINI_FINISH::STOP
            }
            Some(nr_xlate_consts::OPENAI_FINISH::CONTENT_FILTER) => {
                nr_xlate_consts::GEMINI_FINISH::SAFETY
            }
            _ => nr_xlate_consts::GEMINI_FINISH::STOP,
        };
        candidate.insert("finishReason".into(), Value::String(reason.into()));
    }

    let mut response = Map::new();
    response.insert(
        "candidates".into(),
        Value::Array(vec![Value::Object(candidate)]),
    );
    response.insert("modelVersion".into(), opt(state, "_modelVersion"));
    response.insert("responseId".into(), opt(state, "_responseId"));
    let usage = {
        let current = opt(&chunk, "usage");
        if nr_jsw::truthy(&current) {
            current
        } else {
            opt(state, "_usage")
        }
    };
    if nr_jsw::truthy(&usage) {
        let mut metadata = Map::new();
        metadata.insert(
            "promptTokenCount".into(),
            opt(&usage, "prompt_tokens")
                .as_i64()
                .map(Value::from)
                .unwrap_or(json!(0)),
        );
        metadata.insert(
            "candidatesTokenCount".into(),
            opt(&usage, "completion_tokens")
                .as_i64()
                .map(Value::from)
                .unwrap_or(json!(0)),
        );
        metadata.insert(
            "totalTokenCount".into(),
            opt(&usage, "total_tokens")
                .as_i64()
                .map(Value::from)
                .unwrap_or(json!(0)),
        );
        let details = opt(&usage, "completion_tokens_details");
        if truthy_prop(&details, "reasoning_tokens") {
            metadata.insert(
                "thoughtsTokenCount".into(),
                opt(&details, "reasoning_tokens"),
            );
        }
        let details = opt(&usage, "prompt_tokens_details");
        if truthy_prop(&details, "cached_tokens") {
            metadata.insert(
                "cachedContentTokenCount".into(),
                opt(&details, "cached_tokens"),
            );
        }
        response.insert("usageMetadata".into(), Value::Object(metadata));
    }
    Ok(json!({"response": Value::Object(response)}))
}
