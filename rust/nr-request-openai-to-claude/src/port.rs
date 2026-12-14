//! Rust port of open-sse/translator/request/openai-to-claude.js.
#![forbid(unsafe_code)]

use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, ROLE};
use serde_json::{Value, json};

fn prop(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn str_prop(v: &Value, key: &str) -> Option<String> {
    prop(v, key).as_str().map(ToOwned::to_owned)
}

fn array(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}

fn parse_uri(v: &Value) -> Option<(String, String)> {
    let parsed = nr_xlate_shared::concerns_image::parse_data_uri(v.clone()).ok()?;
    let object = parsed.as_object()?;
    Some((
        object.get("mimeType")?.as_str()?.to_owned(),
        object.get("base64")?.as_str()?.to_owned(),
    ))
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve explicit JS branch structure"
)]
fn convert_tool_result_content(content: Value) -> Value {
    let Some(parts) = content.as_array() else {
        return content;
    };
    let mut converted = Vec::new();
    for part in parts {
        let kind = str_prop(part, "type");
        if kind.as_deref() == Some(OPENAI_BLOCK::TEXT) && nr_jsw::truthy(&prop(part, "text")) {
            converted.push(json!({
                "type": CLAUDE_BLOCK::TEXT,
                "text": prop(part, "text")
            }));
        } else if kind.as_deref() == Some(OPENAI_BLOCK::IMAGE_URL) {
            let url = prop(&prop(part, "image_url"), "url");
            if let Some((mime, data)) = parse_uri(&url) {
                converted.push(json!({
                    "type": CLAUDE_BLOCK::IMAGE,
                    "source": {"type": "base64", "media_type": mime, "data": data}
                }));
            } else if let Some(url) = url.as_str() {
                if url.starts_with("http://") || url.starts_with("https://") {
                    converted.push(json!({
                        "type": CLAUDE_BLOCK::IMAGE,
                        "source": {"type": "url", "url": url}
                    }));
                }
            }
        } else if kind.as_deref() == Some(CLAUDE_BLOCK::IMAGE)
            && !nr_jsw::is_undefined(&prop(part, "source"))
            && !prop(part, "source").is_null()
        {
            converted.push(json!({
                "type": CLAUDE_BLOCK::IMAGE,
                "source": prop(part, "source")
            }));
        }
    }
    if converted.is_empty() {
        content
    } else {
        Value::Array(converted)
    }
}

fn result_is_error(source: &Value) -> bool {
    prop(source, "is_error") == Value::Bool(true) || prop(source, "status") == json!("error")
}

fn tool_result(id: Value, content: Value, source: &Value) -> Value {
    json!({
        "type": CLAUDE_BLOCK::TOOL_RESULT,
        "tool_use_id": id,
        "content": content,
        "is_error": result_is_error(source)
    })
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve explicit JS branch structure"
)]
fn content_blocks(msg: &Value) -> Result<Vec<Value>, String> {
    let role = str_prop(msg, "role");
    let mut blocks = Vec::new();
    if role.as_deref() == Some(ROLE::TOOL) {
        blocks.push(tool_result(
            prop(msg, "tool_call_id"),
            convert_tool_result_content(prop(msg, "content")),
            msg,
        ));
    } else if role.as_deref() == Some(ROLE::USER) {
        let content = prop(msg, "content");
        if let Some(text) = content.as_str() {
            if !text.is_empty() {
                blocks.push(json!({"type": CLAUDE_BLOCK::TEXT, "text": text}));
            }
        } else if let Some(parts) = array(&content) {
            for part in parts {
                let kind = str_prop(part, "type");
                if kind.as_deref() == Some(OPENAI_BLOCK::TEXT)
                    && nr_jsw::truthy(&prop(part, "text"))
                {
                    blocks.push(json!({
                        "type": CLAUDE_BLOCK::TEXT,
                        "text": prop(part, "text")
                    }));
                } else if kind.as_deref() == Some(CLAUDE_BLOCK::TOOL_RESULT) {
                    blocks.push(tool_result(
                        prop(part, "tool_use_id"),
                        prop(part, "content"),
                        part,
                    ));
                } else if kind.as_deref() == Some(OPENAI_BLOCK::IMAGE_URL) {
                    let url = prop(&prop(part, "image_url"), "url");
                    if let Some((mime, data)) = parse_uri(&url) {
                        blocks.push(json!({
                            "type": CLAUDE_BLOCK::IMAGE,
                            "source": {"type": "base64", "media_type": mime, "data": data}
                        }));
                    } else if let Some(url) = url.as_str() {
                        if url.starts_with("http://") || url.starts_with("https://") {
                            blocks.push(json!({
                                "type": CLAUDE_BLOCK::IMAGE,
                                "source": {"type": "url", "url": url}
                            }));
                        }
                    }
                } else if kind.as_deref() == Some(OPENAI_BLOCK::IMAGE)
                    && !nr_jsw::is_undefined(&prop(part, "source"))
                    && !prop(part, "source").is_null()
                {
                    blocks.push(json!({
                        "type": CLAUDE_BLOCK::IMAGE,
                        "source": prop(part, "source")
                    }));
                } else if kind.as_deref() == Some(OPENAI_BLOCK::FILE) {
                    let data = prop(&prop(part, "file"), "file_data");
                    if let Some((mime, encoded)) = parse_uri(&data) {
                        if mime == "application/pdf" {
                            blocks.push(json!({
                                "type": CLAUDE_BLOCK::DOCUMENT,
                                "source": {
                                    "type": "base64",
                                    "media_type": mime,
                                    "data": encoded
                                }
                            }));
                        }
                    }
                }
            }
        }
    } else if role.as_deref() == Some(ROLE::ASSISTANT) {
        let content = prop(msg, "content");
        if let Some(parts) = array(&content) {
            for part in parts {
                match str_prop(part, "type").as_deref() {
                    Some(OPENAI_BLOCK::TEXT) if nr_jsw::truthy(&prop(part, "text")) => {
                        blocks.push(json!({
                            "type": CLAUDE_BLOCK::TEXT,
                            "text": prop(part, "text")
                        }));
                    }
                    Some(CLAUDE_BLOCK::TOOL_USE) => {
                        blocks.push(json!({
                            "type": CLAUDE_BLOCK::TOOL_USE,
                            "id": prop(part, "id"),
                            "name": prop(part, "name"),
                            "input": prop(part, "input")
                        }));
                    }
                    Some(CLAUDE_BLOCK::THINKING) => {
                        let mut thinking = part.as_object().cloned().unwrap_or_default();
                        thinking.shift_remove("cache_control");
                        blocks.push(Value::Object(thinking));
                    }
                    _ => {}
                }
            }
        } else if nr_jsw::truthy(&content) {
            let text = if content.is_string() {
                content
            } else {
                nr_xlate_shared::formats_gemini::extract_text_content(content, Some("\n".into()))?
            };
            if nr_jsw::truthy(&text) {
                blocks.push(json!({"type": CLAUDE_BLOCK::TEXT, "text": text}));
            }
        }
        if let Some(calls) = array(&prop(msg, "tool_calls")) {
            for call in calls {
                if str_prop(call, "type").as_deref() == Some(OPENAI_BLOCK::FUNCTION) {
                    let function = prop(call, "function");
                    let arguments = prop(&function, "arguments");
                    let input = nr_xlate_shared::concerns_json::safe_parse_json(
                        arguments.clone(),
                        arguments,
                    )?;
                    blocks.push(json!({
                        "type": CLAUDE_BLOCK::TOOL_USE,
                        "id": prop(call, "id"),
                        "name": prop(&function, "name"),
                        "input": input
                    }));
                }
            }
        }
    }
    Ok(blocks)
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve explicit JS branch structure"
)]
fn tool_choice(choice: &Value) -> Value {
    if !nr_jsw::truthy(choice) {
        return json!({"type": "auto"});
    }
    if choice.is_string() {
        return if choice.as_str() == Some("required") {
            json!({"type": "any"})
        } else {
            json!({"type": "auto"})
        };
    }
    let function = prop(choice, "function");
    if let Some(name) = function.get("name") {
        if nr_jsw::truthy(name) {
            return json!({"type": "tool", "name": name});
        }
    }
    if let Some(kind) = str_prop(choice, "type") {
        if ["auto", "any", "tool", "none"].contains(&kind.as_str()) {
            return choice.clone();
        }
    }
    json!({"type": "auto"})
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve explicit JS branch structure"
)]
fn add_tools(result: &mut Value, body: &mut Value) {
    let Some(tools) = body.get("tools").and_then(Value::as_array) else {
        return;
    };
    let mut tool_names = Vec::new();
    let mut converted = Vec::new();
    let mut last_passthrough = false;
    for tool in tools {
        let tool_type = prop(tool, "type");
        last_passthrough =
            nr_jsw::truthy(&tool_type) && tool_type.as_str() != Some(OPENAI_BLOCK::FUNCTION);
        if last_passthrough {
            converted.push(tool.clone());
            continue;
        }
        let data = {
            let function = prop(tool, "function");
            if nr_jsw::is_undefined(&function) || function.is_null() {
                tool.clone()
            } else {
                function
            }
        };
        let name = prop(&data, "name");
        if let Some(name) = name.as_str() {
            tool_names.push((name.to_owned(), name.to_owned()));
        }
        let description = prop(&data, "description");
        let description = if nr_jsw::truthy(&description) {
            description
        } else {
            json!("")
        };
        let parameters = prop(&data, "parameters");
        let input_schema = if nr_jsw::truthy(&parameters) {
            parameters
        } else {
            let schema = prop(&data, "input_schema");
            if nr_jsw::truthy(&schema) {
                schema
            } else {
                json!({"type": "object", "properties": {}, "required": []})
            }
        };
        converted.push(json!({
            "name": name,
            "description": description,
            "input_schema": input_schema
        }));
    }
    if let Some(last) = converted.last_mut() {
        if let Some(object) = last.as_object_mut() {
            object.insert(
                "cache_control".into(),
                json!({"type": "ephemeral", "ttl": "1h"}),
            );
        }
    }
    if last_passthrough {
        if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
            if let Some(last) = tools.last_mut() {
                if let Some(object) = last.as_object_mut() {
                    object.insert(
                        "cache_control".into(),
                        json!({"type": "ephemeral", "ttl": "1h"}),
                    );
                }
            }
        }
    }
    result["tools"] = Value::Array(converted);
    if !tool_names.is_empty() {
        result["_toolNameMap"] = json!({"$map": tool_names});
    }
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve explicit JS branch structure"
)]
fn request(model: Value, body: &mut Value, stream: Value) -> Result<Value, String> {
    let caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
        Value::Null,
        model.clone(),
        Some(crate::js::undefined()),
    )?;
    let ceiling = caps.get("maxOutput").and_then(Value::as_f64);
    let max_tokens = nr_xlate_shared::formats_max_tokens::adjust_max_tokens(body.clone(), ceiling)?;
    let mut result = json!({
        "model": model,
        "max_tokens": max_tokens,
        "stream": stream
    });
    if !nr_jsw::is_undefined(&prop(body, "temperature")) {
        result["temperature"] = prop(body, "temperature");
    }
    result["messages"] = Value::Array(Vec::new());
    let mut system_parts = Vec::new();
    let messages = prop(body, "messages");
    if let Some(items) = array(&messages) {
        for message in items {
            if str_prop(message, "role").as_deref() == Some(ROLE::SYSTEM) {
                let content = prop(message, "content");
                if let Some(parts) = array(&content) {
                    for part in parts {
                        if str_prop(part, "type").as_deref() == Some(OPENAI_BLOCK::TEXT) {
                            let text =
                                nr_xlate_shared::concerns_message::strip_anthropic_billing_header(
                                    prop(part, "text"),
                                )?;
                            if nr_jsw::truthy(&text) {
                                system_parts.push(text);
                            }
                        }
                    }
                } else {
                    let text =
                        nr_xlate_shared::concerns_message::strip_anthropic_billing_header(content)?;
                    if nr_jsw::truthy(&text) {
                        system_parts.push(text);
                    }
                }
            }
        }
        let mut role: Option<&str> = None;
        let mut current = Vec::new();
        for message in items {
            if str_prop(message, "role").as_deref() == Some(ROLE::SYSTEM) {
                continue;
            }
            let new_role = if [ROLE::USER, ROLE::TOOL]
                .contains(&str_prop(message, "role").unwrap_or_default().as_str())
            {
                ROLE::USER
            } else {
                ROLE::ASSISTANT
            };
            let blocks = content_blocks(message)?;
            let has_use = blocks
                .iter()
                .any(|block| str_prop(block, "type").as_deref() == Some(CLAUDE_BLOCK::TOOL_USE));
            let results: Vec<Value> = blocks
                .iter()
                .filter(|block| {
                    str_prop(block, "type").as_deref() == Some(CLAUDE_BLOCK::TOOL_RESULT)
                })
                .cloned()
                .collect();
            let other: Vec<Value> = blocks
                .into_iter()
                .filter(|block| {
                    str_prop(block, "type").as_deref() != Some(CLAUDE_BLOCK::TOOL_RESULT)
                })
                .collect();
            if !results.is_empty() {
                flush(&mut result, &mut role, &mut current);
                if let Some(messages) = result["messages"].as_array_mut() {
                    messages.push(json!({"role": ROLE::USER, "content": results}));
                }
                if !other.is_empty() {
                    role = Some(new_role);
                    current.extend(other);
                }
                continue;
            }
            if role != Some(new_role) {
                flush(&mut result, &mut role, &mut current);
                role = Some(new_role);
            }
            current.extend(other);
            if has_use {
                flush(&mut result, &mut role, &mut current);
            }
        }
        flush(&mut result, &mut role, &mut current);
        add_last_assistant_cache(&mut result);
    }
    if let Some(format) = prop(body, "response_format").as_object() {
        if format.get("type").and_then(Value::as_str) == Some("json_object") {
            system_parts.push(json!(
                "You must respond with valid JSON. Respond ONLY with a JSON object, no other text."
            ));
        } else if format.get("type").and_then(Value::as_str) == Some("json_schema") {
            if let Some(schema) = format.get("json_schema").and_then(|v| v.get("schema")) {
                let text = serde_json::to_string_pretty(schema).map_err(|e| e.to_string())?;
                system_parts.push(json!(format!(
                    "You must respond with valid JSON that strictly follows this JSON schema:\n```json\n{text}\n```\nRespond ONLY with the JSON object, no other text."
                )));
            }
        }
    }
    let mut system = vec![json!({
        "type": CLAUDE_BLOCK::TEXT,
        "text": nr_xlate_consts::config::CLAUDE_SYSTEM_PROMPT
    })];
    if !system_parts.is_empty() {
        let text = system_parts
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n");
        system.push(json!({
            "type": CLAUDE_BLOCK::TEXT,
            "text": text,
            "cache_control": {"type": "ephemeral", "ttl": "1h"}
        }));
    }
    result["system"] = Value::Array(system);
    add_tools(&mut result, body);
    let choice = prop(body, "tool_choice");
    if nr_jsw::truthy(&choice) {
        result["tool_choice"] = tool_choice(&choice);
    }
    if let Some(map) = result
        .as_object_mut()
        .and_then(|object| object.shift_remove("_toolNameMap"))
    {
        if let Some(object) = result.as_object_mut() {
            object.insert("_toolNameMap".into(), map);
        }
    }
    Ok(result)
}

fn flush(result: &mut Value, role: &mut Option<&str>, parts: &mut Vec<Value>) {
    if let Some(role) = role.take() {
        if parts.is_empty() {
            return;
        }
        if let Some(messages) = result["messages"].as_array_mut() {
            messages.push(json!({"role": role, "content": std::mem::take(parts)}));
        }
    }
}

fn add_last_assistant_cache(result: &mut Value) {
    let Some(messages) = result["messages"].as_array_mut() else {
        return;
    };
    for message in messages.iter_mut().rev() {
        if message.get("role").and_then(Value::as_str) != Some(ROLE::ASSISTANT) {
            continue;
        }
        let Some(content) = message.get_mut("content").and_then(Value::as_array_mut) else {
            break;
        };
        for block in content.iter_mut().rev() {
            let kind = block.get("type").and_then(Value::as_str);
            if [
                CLAUDE_BLOCK::TEXT,
                CLAUDE_BLOCK::TOOL_USE,
                CLAUDE_BLOCK::TOOL_RESULT,
                CLAUDE_BLOCK::IMAGE,
            ]
            .contains(&kind.unwrap_or(""))
            {
                if let Some(object) = block.as_object_mut() {
                    object.insert("cache_control".into(), json!({"type": "ephemeral"}));
                }
                break;
            }
        }
        break;
    }
}

/// file.js:17-201
pub fn openai_to_claude_request(
    model: Value,
    body: &mut Value,
    stream: Value,
) -> Result<Value, String> {
    request(model, body, stream)
}

/// file.js:372-419
pub fn openai_to_claude_request_for_antigravity(
    model: Value,
    body: &mut Value,
    stream: Value,
) -> Result<Value, String> {
    let mut result = request(model, body, stream)?;
    if let Some(system) = result.get_mut("system").and_then(Value::as_array_mut) {
        system.retain(|block| {
            !block
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| text.contains("You are Claude Code"))
        });
        if system.is_empty() {
            result
                .as_object_mut()
                .map(|object| object.shift_remove("system"));
        }
    }
    if let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) {
        for tool in tools {
            let Some(name) = tool.get("name").and_then(Value::as_str) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
        }
    }
    Ok(result)
}
