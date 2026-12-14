//! Port of `open-sse/translator/response/gemini-to-openai.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Value, json};

fn prop<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(key))
}

fn clone_prop(v: &Value, key: &str) -> Value {
    prop(v, key).cloned().unwrap_or_else(crate::js::undefined)
}

fn truthy_prop(v: &Value, key: &str) -> bool {
    prop(v, key).is_some_and(nr_jsw::truthy)
}

fn chunk_meta(state: &Value) -> Value {
    let id = clone_prop(state, "messageId");
    let created = crate::js::number((pinned::now_ms() / 1000.0).floor());
    let model = clone_prop(state, "model");
    json!({"id": format!("chatcmpl-{}", nr_jsw::js_to_string(&id)), "created": created, "model": model})
}

#[expect(clippy::collapsible_if, reason = "preserve JS lookup order")]
fn tool_name(state: &Value, raw: &str) -> String {
    let Some(map) = prop(state, "toolNameMap") else {
        return raw.to_owned();
    };
    let Some(entries) = map
        .as_object()
        .and_then(|o| o.get("$map"))
        .and_then(Value::as_array)
    else {
        return raw.to_owned();
    };
    for entry in entries {
        if let Some(pair) = entry.as_array() {
            if pair.first().and_then(Value::as_str) == Some(raw) {
                if let Some(name) = pair.get(1).and_then(Value::as_str) {
                    return name.to_owned();
                }
            }
        }
    }
    raw.to_owned()
}

fn emit_function_call(
    function_call: &Value,
    state: &mut Value,
    signature: Option<&str>,
) -> Result<Value, String> {
    let raw_name = clone_prop(function_call, "name");
    let raw_name_string = nr_jsw::js_to_string(&raw_name);
    let fc_name = tool_name(state, &raw_name_string);
    let args = prop(function_call, "args")
        .filter(|v| nr_jsw::truthy(v))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let index = prop(state, "functionIndex")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let tool_index = index as i64;
    let call_id = prop(function_call, "id")
        .filter(|v| nr_jsw::truthy(v))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("{}-{}-{}", fc_name, pinned::now_ms() as i64, tool_index));
    // JS stores this signature in a process-wide service. The crate has no shared state
    // boundary; the signature is therefore intentionally consumed but not persisted.
    let _ = signature;
    if let Some(obj) = state.as_object_mut() {
        obj.insert("functionIndex".into(), crate::js::number(index + 1.0));
        let count = obj
            .get("geminiToolCallCount")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        obj.insert("geminiToolCallCount".into(), crate::js::number(count + 1.0));
    }
    let tool_call = json!({
        "id": call_id,
        "index": tool_index,
        "type": nr_xlate_consts::OPENAI_BLOCK::FUNCTION,
        "function": {"name": fc_name, "arguments": nr_jsw::to_json_text(&args)},
    });
    nr_xlate_shared::concerns_chunk::build_chunk(
        chunk_meta(state),
        json!({"tool_calls": [tool_call]}),
        Value::Null,
    )
}

fn first_candidate(response: &Value) -> Option<Value> {
    prop(response, "candidates")?.as_array()?.first().cloned()
}

/// Port of `geminiToOpenAIResponse` (`open-sse/translator/response/gemini-to-openai.js:41`).
pub fn gemini_to_open_ai_response(
    chunk: serde_json::Value,
    state: &mut serde_json::Value,
) -> Result<serde_json::Value, String> {
    if !nr_jsw::truthy(&chunk) {
        return Ok(Value::Null);
    }
    let response = prop(&chunk, "response")
        .filter(|v| nr_jsw::truthy(v))
        .cloned()
        .unwrap_or_else(|| chunk.clone());
    let Some(candidate) = first_candidate(&response) else {
        return Ok(Value::Null);
    };
    let mut results = Vec::new();
    if !truthy_prop(state, "messageId") {
        let message_id = prop(&response, "responseId")
            .filter(|v| nr_jsw::truthy(v))
            .cloned()
            .unwrap_or_else(|| Value::String(format!("msg_{}", pinned::now_ms() as i64)));
        let model = prop(&response, "modelVersion")
            .filter(|v| nr_jsw::truthy(v))
            .cloned()
            .or_else(|| prop(state, "model").filter(|v| nr_jsw::truthy(v)).cloned())
            .unwrap_or_else(|| Value::String("gemini".into()));
        if let Some(obj) = state.as_object_mut() {
            obj.insert("messageId".into(), message_id);
            obj.insert("model".into(), model);
            obj.insert("functionIndex".into(), crate::js::number(0.0));
            obj.insert("geminiToolCallCount".into(), crate::js::number(0.0));
        }
        results.push(nr_xlate_shared::concerns_chunk::build_chunk(
            chunk_meta(state),
            json!({"role": nr_xlate_consts::ROLE::ASSISTANT}),
            Value::Null,
        )?);
    }
    if let Some(parts) = prop(&candidate, "content")
        .and_then(|v| prop(v, "parts"))
        .and_then(Value::as_array)
    {
        for part in parts {
            let sig = prop(part, "thoughtSignature").or_else(|| prop(part, "thought_signature"));
            if let Some(Value::String(s)) = sig {
                let value = Value::String(s.clone());
                if let Some(obj) = state.as_object_mut() {
                    obj.insert("pendingThoughtSignature".into(), value);
                }
            }
            let is_thought = prop(part, "thought").and_then(Value::as_bool) == Some(true);
            let has_sig = sig.is_some_and(nr_jsw::truthy);
            let has_text = prop(part, "text").is_some_and(|v| !nr_jsw::is_undefined(v) && v != "");
            let fc = prop(part, "functionCall");
            if has_sig {
                if has_text {
                    let text = clone_prop(part, "text");
                    let delta = if is_thought {
                        nr_xlate_shared::concerns_reasoning::reasoning_delta(
                            text,
                            Value::Bool(false),
                        )?
                    } else {
                        json!({"content": text})
                    };
                    results.push(nr_xlate_shared::concerns_chunk::build_chunk(
                        chunk_meta(state),
                        delta,
                        Value::Null,
                    )?);
                }
                if let Some(call) = fc {
                    results.push(emit_function_call(
                        call,
                        state,
                        sig.and_then(Value::as_str),
                    )?);
                    if let Some(obj) = state.as_object_mut() {
                        obj.insert("pendingThoughtSignature".into(), Value::Null);
                    }
                }
                continue;
            }
            if has_text {
                let text = clone_prop(part, "text");
                let delta = if is_thought {
                    nr_xlate_shared::concerns_reasoning::reasoning_delta(text, Value::Bool(false))?
                } else {
                    json!({"content": text})
                };
                results.push(nr_xlate_shared::concerns_chunk::build_chunk(
                    chunk_meta(state),
                    delta,
                    Value::Null,
                )?);
            }
            if let Some(call) = fc {
                let pending = prop(state, "pendingThoughtSignature")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                results.push(emit_function_call(call, state, pending.as_deref())?);
                if let Some(obj) = state.as_object_mut() {
                    obj.insert("pendingThoughtSignature".into(), Value::Null);
                }
            }
            let inline = prop(part, "inlineData").or_else(|| prop(part, "inline_data"));
            if let Some(data) = inline
                .and_then(|v| prop(v, "data"))
                .filter(|v| nr_jsw::truthy(v))
            {
                let mime = prop(inline.unwrap_or(&Value::Null), "mimeType")
                    .or_else(|| prop(inline.unwrap_or(&Value::Null), "mime_type"))
                    .filter(|v| nr_jsw::truthy(v))
                    .cloned()
                    .unwrap_or_else(|| Value::String(nr_xlate_consts::DEFAULT_IMAGE_MIME.into()));
                let url = nr_xlate_shared::concerns_image::encode_data_uri(mime, data.clone())?;
                let images = json!({
                    "images": [{
                        "type": nr_xlate_consts::OPENAI_BLOCK::IMAGE_URL,
                        "image_url": {"url": url},
                    }],
                });
                results.push(nr_xlate_shared::concerns_chunk::build_chunk(
                    chunk_meta(state),
                    images,
                    Value::Null,
                )?);
            }
        }
    }
    let usage = prop(&response, "usageMetadata")
        .or_else(|| prop(&chunk, "usageMetadata"))
        .cloned()
        .unwrap_or(Value::Null);
    let open_usage =
        nr_xlate_shared::concerns_usage::to_open_ai_usage(usage, Value::String("gemini".into()))?;
    if !open_usage.is_null() {
        let usage = open_usage;
        if let Some(obj) = state.as_object_mut() {
            obj.insert("usage".into(), usage);
        }
    }
    if let Some(reason) = prop(&candidate, "finishReason").filter(|v| nr_jsw::truthy(v)) {
        let mut finish = nr_xlate_shared::concerns_finish_reason::to_open_ai_finish(
            reason.clone(),
            Value::String("gemini".into()),
        )?;
        if finish == nr_xlate_consts::OPENAI_FINISH::STOP
            && prop(state, "geminiToolCallCount")
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
                > 0.0
        {
            finish = Value::String(nr_xlate_consts::OPENAI_FINISH::TOOL_CALLS.into());
        }
        let mut final_chunk = nr_xlate_shared::concerns_chunk::build_chunk(
            chunk_meta(state),
            json!({}),
            finish.clone(),
        )?;
        if let Some(usage) = prop(state, "usage").filter(|v| nr_jsw::truthy(v)).cloned() {
            let usage_value = usage;
            if let Some(obj) = final_chunk.as_object_mut() {
                obj.insert("usage".into(), usage_value);
            }
        }
        results.push(final_chunk);
        if let Some(obj) = state.as_object_mut() {
            obj.insert("finishReason".into(), finish);
        }
    }
    Ok(if results.is_empty() {
        Value::Null
    } else {
        Value::Array(results)
    })
}
