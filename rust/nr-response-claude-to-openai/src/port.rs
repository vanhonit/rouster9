//! Port of `open-sse/translator/response/claude-to-openai.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn str_prop(v: &Value, key: &str) -> Option<String> {
    prop(v, key).as_str().map(str::to_owned)
}

fn num_prop(v: &Value, key: &str) -> f64 {
    prop(v, key).as_f64().unwrap_or(0.0)
}

fn map_entries(v: &Value) -> Option<&Vec<Value>> {
    v.get("$map")?.as_array()
}

fn map_get(v: &Value, key: &Value) -> Option<Value> {
    map_entries(v)?.iter().find_map(|entry| {
        let pair = entry.as_array()?;
        (pair.first()? == key)
            .then(|| pair.get(1).cloned())
            .flatten()
    })
}

fn map_set(v: &mut Value, key: Value, value: Value) {
    if let Some(entries) = v.get_mut("$map").and_then(Value::as_array_mut) {
        if let Some(pair) = entries.iter_mut().find(|entry| entry[0] == key) {
            pair[1] = value;
        } else {
            entries.push(json!([key, value]));
        }
    }
}

fn create_chunk(state: &Value, delta: Value, finish: Value) -> Result<Value, String> {
    // response/claude-to-openai.js:12: `chatcmpl-${state.messageId}`.
    let id = format!(
        "chatcmpl-{}",
        nr_jsw::js_to_string(&prop(state, "messageId"))
    );
    // response/claude-to-openai.js:12: `created: Math.floor(Date.now() / 1000)`.
    let created = (nr_xlate_shared::rng::now_ms() / 1000.0).floor() as i64;
    let meta = json!({
        "id": id,
        "created": created,
        "model": prop(state, "model")
    });
    nr_xlate_shared::concerns_chunk::build_chunk(meta, delta, finish)
}

fn usage_object(state: &Value) -> Value {
    let usage = prop(state, "usage");
    json!({
        "input_tokens": num_prop(&usage, "input_tokens"),
        "output_tokens": num_prop(&usage, "output_tokens"),
        "cache_read_input_tokens": prop(&usage, "cache_read_input_tokens"),
        "cache_creation_input_tokens": prop(&usage, "cache_creation_input_tokens")
    })
}

fn set_state(state: &mut Value, key: &str, value: Value) {
    nr_jsw::set(state, key, value);
}

// response/claude-to-openai.js:10-16,19-204
#[expect(
    clippy::collapsible_if,
    clippy::collapsible_match,
    reason = "preserve source branch order"
)]
pub fn claude_to_open_ai_response(chunk: Value, state: &mut Value) -> Result<Value, String> {
    if !nr_jsw::truthy(&chunk) {
        return Ok(Value::Null);
    }
    let mut results = Vec::new();
    let event = str_prop(&chunk, "type");
    match event.as_deref() {
        Some("message_start") => {
            let message = prop(&chunk, "message");
            // response/claude-to-openai.js:27: `chunk.message?.id || \`msg_${Date.now()}\``.
            let id = prop(&message, "id");
            let id = if nr_jsw::truthy(&id) {
                id
            } else {
                let now = nr_jsw::number_to_string(nr_xlate_shared::rng::now_ms());
                Value::String(format!("msg_{now}"))
            };
            set_state(state, "messageId", id);
            set_state(state, "model", prop(&message, "model"));
            set_state(state, "toolCallIndex", json!(0));
            let start = prop(&message, "usage");
            if nr_jsw::is_object(&start) && !crate::js::is_undefined(&start) {
                let input = num_prop(&start, "input_tokens");
                let read = num_prop(&start, "cache_read_input_tokens");
                let creation = num_prop(&start, "cache_creation_input_tokens");
                let prompt = input + read + creation;
                let mut usage = json!({
                    "prompt_tokens": prompt,
                    "completion_tokens": 0,
                    "total_tokens": prompt,
                    "input_tokens": input,
                    "output_tokens": 0,
                });
                if read > 0.0 {
                    usage["cache_read_input_tokens"] = json!(read);
                }
                if creation > 0.0 {
                    usage["cache_creation_input_tokens"] = json!(creation);
                }
                set_state(state, "usage", usage);
            }
            results.push(create_chunk(
                state,
                json!({"role": nr_xlate_consts::ROLE::ASSISTANT}),
                Value::Null,
            )?);
        }
        Some("content_block_start") => {
            let block = prop(&chunk, "content_block");
            let block_type = str_prop(&block, "type");
            if block_type.as_deref() == Some(nr_xlate_consts::CLAUDE_BLOCK::SERVER_TOOL_USE) {
                set_state(state, "serverToolBlockIndex", prop(&chunk, "index"));
            } else if block_type.as_deref() == Some(nr_xlate_consts::CLAUDE_BLOCK::TEXT) {
                set_state(state, "textBlockStarted", json!(true));
            } else if block_type.as_deref() == Some(nr_xlate_consts::CLAUDE_BLOCK::TOOL_USE) {
                let index = num_prop(state, "toolCallIndex");
                set_state(state, "toolCallIndex", json!(index + 1.0));
                let name = str_prop(&block, "name").unwrap_or_default();
                let tool_name = prop(state, "toolNameMap");
                let tool_name = map_get(&tool_name, &Value::String(name.clone()))
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or(name);
                let call = json!({
                    "index": index,
                    "id": prop(&block, "id"),
                    "type": nr_xlate_consts::OPENAI_BLOCK::FUNCTION,
                    "function": {"name": tool_name, "arguments": ""},
                });
                let mut calls = prop(state, "toolCalls");
                map_set(&mut calls, prop(&chunk, "index"), call.clone());
                set_state(state, "toolCalls", calls);
                results.push(create_chunk(
                    state,
                    json!({"tool_calls": [call]}),
                    Value::Null,
                )?);
            }
        }
        Some("content_block_delta") => {
            if prop(&chunk, "index") == prop(state, "serverToolBlockIndex") {
                return Ok(Value::Null);
            }
            let delta = prop(&chunk, "delta");
            match str_prop(&delta, "type").as_deref() {
                Some("text_delta") => {
                    if let Some(text) = str_prop(&delta, "text") {
                        if !text.is_empty() {
                            results.push(create_chunk(
                                state,
                                json!({"content": text}),
                                Value::Null,
                            )?);
                        }
                    }
                }
                Some("thinking_delta") => {
                    if let Some(text) = str_prop(&delta, "thinking") {
                        if !text.is_empty() {
                            let reasoning = nr_xlate_shared::concerns_reasoning::reasoning_delta(
                                Value::String(text),
                                json!(false),
                            )?;
                            results.push(create_chunk(state, reasoning, Value::Null)?);
                        }
                    }
                }
                Some("input_json_delta") => {
                    if let Some(partial) = str_prop(&delta, "partial_json") {
                        if partial.is_empty() {
                            return Ok(Value::Null);
                        }
                        let index = prop(&chunk, "index");
                        let mut calls = prop(state, "toolCalls");
                        if let Some(mut call) = map_get(&calls, &index) {
                            let old = call["function"]["arguments"]
                                .as_str()
                                .unwrap_or_default()
                                .to_owned();
                            call["function"]["arguments"] =
                                Value::String(format!("{old}{partial}"));
                            map_set(&mut calls, index, call.clone());
                            set_state(state, "toolCalls", calls);
                            let arguments = json!({
                                "tool_calls": [
                                    {"index": call["index"], "id": call["id"], "function": {"arguments": partial}},
                                ],
                            });
                            results.push(create_chunk(state, arguments, Value::Null)?);
                        }
                    }
                }
                _ => {}
            }
        }
        Some("content_block_stop") => {
            if prop(&chunk, "index") == prop(state, "serverToolBlockIndex") {
                set_state(state, "serverToolBlockIndex", json!(-1));
                return Ok(Value::Null);
            }
            let index = prop(&chunk, "index");
            let calls = prop(state, "toolCalls");
            if let Some(mut call) = map_get(&calls, &index) {
                if call["function"]["arguments"] == "" {
                    call["function"]["arguments"] = Value::String("{}".into());
                    let empty = json!({
                        "tool_calls": [
                            {"index": call["index"], "id": call["id"], "function": {"arguments": "{}"}},
                        ],
                    });
                    results.push(create_chunk(state, empty, Value::Null)?);
                    let mut updated = calls;
                    map_set(&mut updated, index, call);
                    set_state(state, "toolCalls", updated);
                }
            }
            set_state(state, "textBlockStarted", json!(false));
            set_state(state, "thinkingBlockStarted", json!(false));
        }
        Some("message_delta") => {
            let usage = prop(&chunk, "usage");
            if nr_jsw::is_object(&usage) && !crate::js::is_undefined(&usage) {
                let prev = prop(state, "usage");
                let input = if prop(&usage, "input_tokens").is_number() {
                    num_prop(&usage, "input_tokens")
                } else {
                    num_prop(&prev, "input_tokens")
                };
                let output = num_prop(&usage, "output_tokens");
                let read = if prop(&usage, "cache_read_input_tokens").is_number() {
                    num_prop(&usage, "cache_read_input_tokens")
                } else {
                    num_prop(&prev, "cache_read_input_tokens")
                };
                let creation = if prop(&usage, "cache_creation_input_tokens").is_number() {
                    num_prop(&usage, "cache_creation_input_tokens")
                } else {
                    num_prop(&prev, "cache_creation_input_tokens")
                };
                let prompt = input + read + creation;
                let mut merged = json!({
                    "prompt_tokens": prompt,
                    "completion_tokens": output,
                    "total_tokens": prompt + output,
                    "input_tokens": input,
                    "output_tokens": output,
                });
                if read > 0.0 {
                    merged["cache_read_input_tokens"] = json!(read);
                }
                if creation > 0.0 {
                    merged["cache_creation_input_tokens"] = json!(creation);
                }
                set_state(state, "usage", merged);
            }
            let delta = prop(&chunk, "delta");
            if let Some(reason) = str_prop(&delta, "stop_reason") {
                let finish = nr_xlate_shared::concerns_finish_reason::to_open_ai_finish(
                    Value::String(reason.clone()),
                    Value::String("claude".into()),
                )?;
                set_state(state, "finishReason", finish.clone());
                if reason == "refusal" {
                    if let Some(note) = str_prop(&prop(&delta, "stop_details"), "explanation") {
                        results.push(create_chunk(state, json!({"content": note}), Value::Null)?);
                    }
                }
                let mut final_chunk = create_chunk(state, json!({}), finish)?;
                if prop(state, "usage").is_object() {
                    final_chunk["usage"] = nr_xlate_shared::concerns_usage::to_open_ai_usage(
                        usage_object(state),
                        Value::String("claude".into()),
                    )?;
                }
                results.push(final_chunk);
                set_state(state, "finishReasonSent", json!(true));
            }
        }
        Some("message_stop") => {
            if !nr_jsw::truthy(&prop(state, "finishReasonSent")) {
                let finish = prop(state, "finishReason");
                let finish = if crate::js::is_undefined(&finish) || finish.is_null() {
                    Value::String(nr_xlate_consts::OPENAI_FINISH::STOP.into())
                } else {
                    finish
                };
                let mut chunk = create_chunk(state, json!({}), finish)?;
                if prop(state, "usage").is_object() {
                    chunk["usage"] = json!({
                        "prompt_tokens": num_prop(&prop(state, "usage"), "input_tokens"),
                        "completion_tokens": num_prop(&prop(state, "usage"), "output_tokens"),
                        "total_tokens": num_prop(&prop(state, "usage"), "input_tokens")
                            + num_prop(&prop(state, "usage"), "output_tokens"),
                    });
                }
                results.push(chunk);
                set_state(state, "finishReasonSent", json!(true));
            }
        }
        _ => {}
    }
    if results.is_empty() {
        Ok(Value::Null)
    } else {
        Ok(Value::Array(results))
    }
}
