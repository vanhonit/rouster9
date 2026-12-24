//! Port of `open-sse/translator/request/openai-responses.js`.
#![forbid(unsafe_code)]

mod helpers;
mod namespaces;

use helpers::{arr, obj, prop, str_prop, text_of, truthy};
use nr_xlate_consts::{OPENAI_BLOCK, RESPONSES_ITEM, ROLE};
use serde_json::{Map, Value};

/// file.js:22-253
pub fn openai_responses_to_open_ai_request(
    model: Value,
    body: Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let _ = (model, stream, credentials);
    if body.is_null() || nr_jsw::is_undefined(&body) {
        let kind = if body.is_null() { "null" } else { "undefined" };
        return Err(format!(
            "TypeError: Cannot read properties of {kind} (reading 'input')"
        ));
    }
    let mut result = helpers::spread(body);
    let map = result
        .as_object_mut()
        .ok_or_else(|| "TypeError: body is not an object".to_string())?;
    // Only the translator may fill these lookups.
    for key in ["_toolNameMap", "_customToolNames", "_namespaceToolMap"] {
        map.shift_remove(key);
    }
    let input = map.get("input").cloned().unwrap_or(Value::Null);
    if input.is_null() || nr_jsw::is_undefined(&input) {
        return Ok(result);
    }
    let Some(items) = helpers::normalize_input(&input) else {
        return Ok(result);
    };
    map.insert("messages".into(), Value::Array(Vec::new()));
    if truthy(map.get("instructions").unwrap_or(&Value::Null)) {
        let instruction = map.get("instructions").cloned().unwrap_or(Value::Null);
        push_message(
            map,
            obj([
                ("role", Value::String(ROLE::SYSTEM.into())),
                ("content", instruction),
            ]),
        );
    }
    let mut assistant: Option<Value> = None;
    let mut reasoning = String::new();
    let mut encrypted = String::new();
    let mut custom = Vec::new();
    let mut response_tools = match map.get("tools") {
        Some(Value::Array(tools)) => tools.clone(),
        _ => Vec::new(),
    };
    for item in &items {
        if prop(item, "type") == RESPONSES_ITEM::ADDITIONAL_TOOLS
            && let Value::Array(tools) = prop(item, "tools")
        {
            response_tools.extend(tools);
        }
    }
    let choice = prop(&Value::Object(map.clone()), "tool_choice");
    let Some(mut prepared) = namespaces::prepare_tools(&response_tools, &choice) else {
        return Ok(Value::Null);
    };
    for item in items {
        if !matches!(item, Value::Object(_) | Value::Array(_)) || nr_jsw::is_undefined(&item) {
            continue;
        }
        let typ = prop(&item, "type");
        let typ = if truthy(&typ) {
            typ
        } else if truthy(&prop(&item, "role")) {
            Value::String(RESPONSES_ITEM::MESSAGE.into())
        } else {
            Value::Null
        };
        let name = typ.as_str().unwrap_or("");
        match name {
            RESPONSES_ITEM::REASONING => {
                let t = text_of(prop(&item, "summary"))
                    .or_else(|| text_of(prop(&item, "content")))
                    .unwrap_or_default();
                if !t.is_empty() {
                    if !reasoning.is_empty() {
                        reasoning.push('\n');
                    }
                    reasoning.push_str(&t);
                }
                if let Some(s) = str_prop(&item, "encrypted_content").filter(|s| !s.is_empty()) {
                    encrypted = s;
                }
            }
            RESPONSES_ITEM::MESSAGE => {
                flush(map, &mut assistant);
                let raw_content = prop(&item, "content");
                let content = if raw_content.is_array() {
                    convert_content(raw_content)
                } else {
                    raw_content
                };
                let role = prop(&item, "role");
                let mut msg = obj([("role", role.clone()), ("content", content)]);
                if role.as_str() == Some(ROLE::ASSISTANT) {
                    attach(&mut msg, &mut reasoning, &mut encrypted);
                } else {
                    reasoning.clear();
                    encrypted.clear();
                }
                push_message(map, msg);
            }
            RESPONSES_ITEM::FUNCTION_CALL | RESPONSES_ITEM::CUSTOM_TOOL_CALL => {
                if assistant.is_none() {
                    let mut msg = obj([
                        ("role", Value::String(ROLE::ASSISTANT.into())),
                        ("content", Value::Null),
                        ("tool_calls", arr(Vec::new())),
                    ]);
                    attach(&mut msg, &mut reasoning, &mut encrypted);
                    assistant = Some(msg);
                }
                let Some(n) = str_prop(&item, "name") else {
                    continue;
                };
                if n.trim().is_empty() {
                    continue;
                }
                let n = prepared.flatten(&prop(&item, "namespace"), &n);
                let argument = if name == RESPONSES_ITEM::CUSTOM_TOOL_CALL {
                    helpers::custom_arguments(prop(&item, "input"))
                } else {
                    prop(&item, "arguments")
                };
                let argument = if name == RESPONSES_ITEM::CUSTOM_TOOL_CALL {
                    Value::String(helpers::json_string(&argument))
                } else if argument.is_string() {
                    argument
                } else {
                    Value::String(helpers::json_string(&argument))
                };
                if let Some(a) = assistant
                    .as_mut()
                    .and_then(Value::as_object_mut)
                    .and_then(|m| m.get_mut("tool_calls"))
                    .and_then(Value::as_array_mut)
                {
                    a.push(obj([
                        ("id", prop(&item, "call_id")),
                        ("type", Value::String(OPENAI_BLOCK::FUNCTION.into())),
                        (
                            "function",
                            obj([("name", Value::String(n)), ("arguments", argument)]),
                        ),
                    ]));
                }
            }
            RESPONSES_ITEM::FUNCTION_CALL_OUTPUT | RESPONSES_ITEM::CUSTOM_TOOL_CALL_OUTPUT => {
                if let Some(a) = assistant.take() {
                    push_message(map, a);
                }
                let output = prop(&item, "output");
                let output = if output.is_string() {
                    output
                } else {
                    Value::String(helpers::json_string(&output))
                };
                push_message(
                    map,
                    obj([
                        ("role", Value::String(ROLE::TOOL.into())),
                        ("tool_call_id", prop(&item, "call_id")),
                        ("content", output),
                    ]),
                );
            }
            _ => {}
        }
    }
    flush(map, &mut assistant);
    if !response_tools.is_empty() {
        let tools = std::mem::take(&mut prepared.tools);
        let tools = tools.into_iter();
        let tools = tools.filter_map(|tool| tool_to_chat(tool, &mut custom));
        map.insert("tools".into(), arr(tools.collect()));
    }
    if !custom.is_empty() {
        map.insert(
            "_customToolNames".into(),
            arr(custom.into_iter().map(Value::String).collect()),
        );
    }
    let choice = prepared.choice.take();
    if let Some(names) = prepared.tool_name_map() {
        map.insert("_toolNameMap".into(), names);
    }
    if let Some(choice) = choice {
        map.insert("tool_choice".into(), choice);
    }
    let has_max_tokens = map.contains_key("max_tokens");
    if has_max_tokens {
        map.shift_remove("max_output_tokens");
    } else if let Some(v) = map.shift_remove("max_output_tokens") {
        map.insert("max_tokens".into(), v);
    }
    for k in [
        "input",
        "instructions",
        "include",
        "prompt_cache_key",
        "store",
        "client_metadata",
    ] {
        map.shift_remove(k);
    }
    if let Some(e) = prop(map.get("reasoning").unwrap_or(&Value::Null), "effort").as_str() {
        map.insert("reasoning_effort".into(), Value::String(e.into()));
    }
    map.shift_remove("reasoning");
    Ok(result)
}

/// file.js:321-462
pub fn openai_to_open_ai_responses_request(
    model: Value,
    body: Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    let _ = (stream, credentials);
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'input')".into());
    }
    if body.get("input").is_some_and(truthy) {
        let mut out = body;
        let m = out
            .as_object_mut()
            .ok_or_else(|| "TypeError: body is not an object".to_string())?;
        m.insert("model".into(), model);
        m.insert("stream".into(), Value::Bool(true));
        if !m.contains_key("max_output_tokens") {
            let v = m
                .get("max_completion_tokens")
                .cloned()
                .or_else(|| m.get("max_tokens").cloned());
            if let Some(v) = v {
                m.insert("max_output_tokens".into(), v);
            }
        }
        m.shift_remove("max_tokens");
        m.shift_remove("max_completion_tokens");
        return Ok(out);
    }
    let mut out = obj([
        ("model", model),
        ("input", arr(Vec::new())),
        ("stream", Value::Bool(true)),
        ("store", Value::Bool(false)),
    ]);
    let messages = body
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut instruction = false;
    for msg in messages {
        let role = str_prop(&msg, "role").unwrap_or_default();
        if role == ROLE::SYSTEM || role == ROLE::DEVELOPER {
            if !instruction {
                out["instructions"] = Value::String(helpers::instructions(prop(&msg, "content")));
                instruction = true;
            }
            continue;
        }
        if role == ROLE::USER || role == ROLE::ASSISTANT {
            if role == ROLE::ASSISTANT {
                let reasoning = helpers::reasoning_item(&msg);
                if let Some(r) = reasoning {
                    let input = out["input"].as_array_mut();
                    if let Some(a) = input {
                        a.push(r);
                    }
                }
            }
            let ct = if role == ROLE::USER {
                RESPONSES_ITEM::INPUT_TEXT
            } else {
                RESPONSES_ITEM::OUTPUT_TEXT
            };
            let content = convert_chat_content(prop(&msg, "content"), ct);
            if !content.is_empty() {
                let input = out["input"].as_array_mut();
                if let Some(a) = input {
                    a.push(obj([
                        ("type", Value::String(RESPONSES_ITEM::MESSAGE.into())),
                        ("role", Value::String(role.clone())),
                        ("content", arr(content)),
                    ]));
                }
            }
        }
        if role == ROLE::ASSISTANT {
            for call in prop(&msg, "tool_calls")
                .as_array()
                .cloned()
                .unwrap_or_default()
            {
                let n = str_prop(&prop(&call, "function"), "name")
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if n.is_empty() {
                    continue;
                }
                if let Some(a) = out["input"].as_array_mut() {
                    a.push(obj([
                        ("type", Value::String(RESPONSES_ITEM::FUNCTION_CALL.into())),
                        ("call_id", helpers::clamp(prop(&call, "id"))),
                        ("name", Value::String(n.chars().take(128).collect())),
                        (
                            "arguments",
                            helpers::coerce_args(prop(&prop(&call, "function"), "arguments")),
                        ),
                    ]));
                }
            }
        }
        if role == ROLE::TOOL {
            let input = out["input"].as_array_mut();
            if let Some(a) = input {
                a.push(obj([
                    (
                        "type",
                        Value::String(RESPONSES_ITEM::FUNCTION_CALL_OUTPUT.into()),
                    ),
                    ("call_id", helpers::clamp(prop(&msg, "tool_call_id"))),
                    ("output", helpers::coerce_output(prop(&msg, "content"))),
                ]));
            }
        }
    }
    if !instruction {
        out["instructions"] = Value::String(String::new());
    }
    if let Some(tools) = body.get("tools").and_then(Value::as_array) {
        out["tools"] = arr(tools
            .iter()
            .filter_map(helpers::tool_to_responses)
            .collect());
    }
    if let Some(v) = body
        .get("max_output_tokens")
        .or_else(|| body.get("max_completion_tokens"))
        .or_else(|| body.get("max_tokens"))
    {
        out["max_output_tokens"] = v.clone();
    }
    if let Some(v) = body.get("reasoning") {
        out["reasoning"] = v.clone();
    } else if let Some(v) = body.get("reasoning_effort") {
        out["reasoning"] = obj([
            ("effort", v.clone()),
            ("summary", Value::String("auto".into())),
        ]);
    }
    if let Some(v) = body.get("temperature") {
        out["temperature"] = v.clone();
    }
    if let Some(v) = body.get("top_p") {
        out["top_p"] = v.clone();
    }
    if let Some(v) = body.get("service_tier") {
        out["service_tier"] = v.clone();
    }
    if let Some(v) = body.get("prompt_cache_key") {
        out["prompt_cache_key"] = v.clone();
    }
    let m = out
        .as_object_mut()
        .ok_or_else(|| "TypeError: body is not an object".to_string())?;
    let temperature = m.shift_remove("temperature");
    let top_p = m.shift_remove("top_p");
    let reasoning_value = m.shift_remove("reasoning");
    let service_tier = m.shift_remove("service_tier");
    let prompt_cache_key = m.shift_remove("prompt_cache_key");
    if let Some(v) = temperature {
        m.insert("temperature".into(), v);
    }
    if let Some(v) = top_p {
        m.insert("top_p".into(), v);
    }
    if let Some(v) = reasoning_value {
        m.insert("reasoning".into(), v);
    }
    if let Some(v) = service_tier {
        m.insert("service_tier".into(), v);
    }
    if let Some(v) = prompt_cache_key {
        m.insert("prompt_cache_key".into(), v);
    }
    Ok(out)
}

fn push_message(map: &mut Map<String, Value>, msg: Value) {
    if let Some(a) = map.get_mut("messages").and_then(Value::as_array_mut) {
        a.push(msg);
    }
}
fn flush(map: &mut Map<String, Value>, assistant: &mut Option<Value>) {
    if let Some(a) = assistant.take() {
        push_message(map, a);
    }
}
fn attach(msg: &mut Value, reasoning: &mut String, encrypted: &mut String) {
    if !reasoning.is_empty() {
        msg["reasoning_content"] = Value::String(std::mem::take(reasoning));
    }
    if !encrypted.is_empty() {
        msg["encrypted_content"] = Value::String(std::mem::take(encrypted));
    }
}
fn convert_content(v: Value) -> Value {
    Value::Array(
        v.as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|c| match str_prop(&c, "type").as_deref() {
                Some(RESPONSES_ITEM::INPUT_TEXT) | Some(RESPONSES_ITEM::OUTPUT_TEXT) => obj([
                    ("type", Value::String(OPENAI_BLOCK::TEXT.into())),
                    ("text", prop(&c, "text")),
                ]),
                Some(RESPONSES_ITEM::INPUT_IMAGE) => obj([
                    ("type", Value::String(OPENAI_BLOCK::IMAGE_URL.into())),
                    (
                        "image_url",
                        obj([
                            (
                                "url",
                                if truthy(&prop(&c, "image_url")) {
                                    prop(&c, "image_url")
                                } else {
                                    prop(&c, "file_id")
                                },
                            ),
                            (
                                "detail",
                                Value::String(str_prop(&c, "detail").unwrap_or("auto".into())),
                            ),
                        ]),
                    ),
                ]),
                _ => c,
            })
            .collect(),
    )
}
fn convert_chat_content(v: Value, typ: &str) -> Vec<Value> {
    if let Some(s) = v.as_str() {
        return vec![obj([
            ("type", Value::String(typ.into())),
            ("text", Value::String(s.into())),
        ])];
    }
    v.as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            if str_prop(&c, "type").as_deref() == Some(OPENAI_BLOCK::TEXT) {
                return obj([
                    ("type", Value::String(typ.into())),
                    ("text", prop(&c, "text")),
                ]);
            }
            if str_prop(&c, "type").as_deref() == Some(RESPONSES_ITEM::INPUT_IMAGE) {
                return c;
            }
            if str_prop(&c, "type").as_deref() == Some(OPENAI_BLOCK::IMAGE_URL) {
                let im = prop(&c, "image_url");
                return obj([
                    ("type", Value::String(RESPONSES_ITEM::INPUT_IMAGE.into())),
                    (
                        "image_url",
                        if im.is_string() {
                            im.clone()
                        } else {
                            prop(&im, "url")
                        },
                    ),
                    (
                        "detail",
                        Value::String(str_prop(&im, "detail").unwrap_or("auto".into())),
                    ),
                ]);
            }
            let t = prop(&c, "text");
            let fallback = prop(&c, "content");
            let serialized = if fallback.is_string() {
                fallback
            } else if !fallback.is_null() && !nr_jsw::is_undefined(&fallback) {
                Value::String(helpers::json_string(&fallback))
            } else {
                Value::String(helpers::json_string(&c))
            };
            obj([
                ("type", Value::String(typ.into())),
                ("text", if t.is_string() { t } else { serialized }),
            ])
        })
        .collect()
}
fn tool_to_chat(t: Value, custom: &mut Vec<String>) -> Option<Value> {
    let kind = prop(&t, "type");
    if !truthy(&t) || (truthy(&kind) && kind != "function" && kind != "custom") {
        return None;
    }
    if truthy(&prop(&t, "function")) {
        return Some(t);
    }
    let n = str_prop(&t, "name")?;
    if n.trim().is_empty() {
        return None;
    }
    if t.get("type").and_then(Value::as_str) == Some("custom") {
        if !custom.contains(&n) {
            custom.push(n.clone());
        }
        return Some(helpers::custom_tool(n, t));
    }
    Some(helpers::function_tool(n, t))
}
