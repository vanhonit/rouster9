//! Rust port of `open-sse/translator/request/openai-to-commandcode.js`.
#![forbid(unsafe_code)]

mod pinned;

use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, ROLE};
use serde_json::{Map, Value, json};

fn prop(value: &Value, key: &str) -> Value {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .cloned()
        .unwrap_or_else(nr_jsw::undefined)
}

fn text(value: &Value) -> String {
    if value.is_null() || nr_jsw::is_undefined(value) {
        return String::new();
    }
    if let Some(s) = value.as_str() {
        return s.to_owned();
    }
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .filter_map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .or_else(|| prop(item, "text").as_str().map(str::to_owned))
            })
            .collect::<Vec<_>>()
            .join("\n");
    }
    nr_jsw::to_string(value)
}

fn parse_data_uri(value: &Value) -> Option<(String, String)> {
    let url = value.as_str()?;
    let rest = url.strip_prefix("data:")?;
    let marker = ";base64,";
    let index = rest.find(marker)?;
    let mime = &rest[..index];
    let data = &rest[index + marker.len()..];
    if mime.is_empty() || mime.contains(';') || data.is_empty() {
        return None;
    }
    Some((mime.to_owned(), data.to_owned()))
}

#[expect(
    clippy::collapsible_if,
    reason = "Nested conditions mirror JavaScript property checks"
)]
fn encoded_image(part: &Value) -> Option<Value> {
    if !part.is_object() {
        return None;
    }
    let typ = prop(part, "type");
    if typ == OPENAI_BLOCK::IMAGE_URL {
        let image_url = prop(part, "image_url");
        let url = if let Some(s) = image_url.as_str() {
            Value::String(s.to_owned())
        } else {
            prop(&image_url, "url")
        };
        let (mime, data) = parse_data_uri(&url)?;
        return Some(json!({
            "type": OPENAI_BLOCK::IMAGE,
            "image": format!("data:{mime};base64,{data}"),
            "mimeType": mime,
            "mediaType": mime,
        }));
    }
    if typ != OPENAI_BLOCK::IMAGE && typ != CLAUDE_BLOCK::IMAGE {
        return None;
    }
    let image = prop(part, "image");
    if let Some(raw) = image.as_str().filter(|s| s.starts_with("data:")) {
        let parsed = parse_data_uri(&Value::String(raw.to_owned()));
        let mime = prop(part, "mimeType")
            .as_str()
            .map(str::to_owned)
            .or_else(|| parsed.as_ref().map(|(mime, _)| mime.clone()))
            .unwrap_or_else(|| "image/png".to_owned());
        return Some(json!({
            "type": OPENAI_BLOCK::IMAGE,
            "image": raw,
            "mimeType": mime,
            "mediaType": mime,
        }));
    }
    let source = prop(part, "source");
    if prop(&source, "type") == "base64" {
        if let Some(data) = prop(&source, "data").as_str() {
            let mime = prop(&source, "media_type")
                .as_str()
                .unwrap_or("image/png")
                .to_owned();
            return Some(json!({
                "type": OPENAI_BLOCK::IMAGE,
                "image": format!("data:{mime};base64,{data}"),
                "mimeType": mime,
                "mediaType": mime,
            }));
        }
    }
    None
}

#[expect(
    clippy::collapsible_if,
    reason = "Nested conditions mirror JavaScript property checks"
)]
fn content_blocks(content: &Value) -> Value {
    if content.is_null() || nr_jsw::is_undefined(content) {
        return json!([{"type": OPENAI_BLOCK::TEXT, "text": ""}]);
    }
    if let Some(s) = content.as_str() {
        return json!([{"type": OPENAI_BLOCK::TEXT, "text": s}]);
    }
    if let Some(parts) = content.as_array() {
        let mut blocks = Vec::new();
        for part in parts {
            if let Some(s) = part.as_str() {
                blocks.push(json!({"type": OPENAI_BLOCK::TEXT, "text": s}));
            } else if part.is_object() {
                if prop(part, "type") == OPENAI_BLOCK::TEXT {
                    if let Some(s) = prop(part, "text").as_str() {
                        blocks.push(json!({"type": OPENAI_BLOCK::TEXT, "text": s}));
                        continue;
                    }
                }
                if let Some(image) = encoded_image(part) {
                    blocks.push(image);
                } else if let Some(s) = prop(part, "text").as_str() {
                    blocks.push(json!({"type": OPENAI_BLOCK::TEXT, "text": s}));
                }
            }
        }
        return if blocks.is_empty() {
            json!([{"type": OPENAI_BLOCK::TEXT, "text": ""}])
        } else {
            Value::Array(blocks)
        };
    }
    json!([{"type": OPENAI_BLOCK::TEXT, "text": nr_jsw::to_string(content)}])
}

fn safe_json(value: &Value) -> Value {
    if value.is_null() || nr_jsw::is_undefined(value) {
        return json!({});
    }
    let Some(s) = value.as_str() else {
        return value.clone();
    };
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return json!({});
    }
    match nr_jsw::parse(trimmed) {
        Some(parsed) if parsed.is_object() => parsed,
        Some(parsed) => json!({"value": parsed}),
        None => json!({"raw": s}),
    }
}

#[expect(
    clippy::collapsible_if,
    reason = "Nested conditions mirror JavaScript property checks"
)]
fn convert_messages(messages: &Value) -> (Value, String) {
    let items = messages.as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut names = Map::new();
    for message in items {
        if prop(message, "role") == ROLE::ASSISTANT {
            if let Some(calls) = prop(message, "tool_calls").as_array() {
                for call in calls {
                    let id = prop(call, "id");
                    let function = prop(call, "function");
                    let name = prop(&function, "name");
                    let name = if nr_jsw::truthy(&name) {
                        name
                    } else {
                        prop(call, "name")
                    };
                    if let (Some(id), Some(name)) = (id.as_str(), name.as_str()) {
                        if !id.is_empty() && !name.is_empty() {
                            names.insert(id.to_owned(), Value::String(name.to_owned()));
                        }
                    }
                }
            }
        }
    }
    let mut output = Vec::new();
    let mut systems = Vec::new();
    for message in items {
        if message.is_null() || nr_jsw::is_undefined(message) {
            continue;
        }
        let role = prop(message, "role");
        if role == ROLE::SYSTEM {
            let value = text(&prop(message, "content"));
            if !value.is_empty() {
                systems.push(value);
            }
        } else if role == ROLE::TOOL {
            let content = prop(message, "content");
            let value = if let Some(s) = content.as_str() {
                s.to_owned()
            } else {
                text(&content)
            };
            let error =
                nr_jsw::truthy(&prop(message, "is_error")) || prop(message, "status") == "error";
            let id = prop(message, "tool_call_id");
            let name = if nr_jsw::truthy(&prop(message, "name")) {
                prop(message, "name")
            } else {
                names
                    .get(id.as_str().unwrap_or(""))
                    .cloned()
                    .unwrap_or_else(|| json!("unknown"))
            };
            output.push(json!({
                "role": ROLE::TOOL,
                "content": [{
                    "type": "tool-result",
                    "toolCallId": id.as_str().unwrap_or(""),
                    "toolName": name,
                    "output": { "type": if error { "error-text" } else { "text" }, "value": value },
                }],
            }));
        } else if role == ROLE::ASSISTANT {
            let mut blocks = Vec::new();
            let reasoning = ["reasoning_content", "thought", "reasoning"]
                .iter()
                .map(|key| prop(message, key))
                .find(|v| v.as_str().is_some_and(|s| !s.trim().is_empty()));
            if let Some(value) = reasoning {
                blocks.push(json!({"type": "reasoning", "text": value.as_str().unwrap_or("")}));
            }
            let body = text(&prop(message, "content"));
            if !body.is_empty() {
                blocks.push(json!({"type": OPENAI_BLOCK::TEXT, "text": body}));
            }
            if let Some(calls) = prop(message, "tool_calls").as_array() {
                for call in calls {
                    let function = prop(call, "function");
                    let name = if nr_jsw::truthy(&prop(&function, "name")) {
                        prop(&function, "name")
                    } else {
                        prop(call, "name")
                    };
                    let arguments = prop(&function, "arguments");
                    let arguments = if nr_jsw::is_undefined(&arguments) {
                        prop(call, "input")
                    } else {
                        arguments
                    };
                    blocks.push(json!({
                        "type": "tool-call",
                        "toolCallId": prop(call, "id").as_str().unwrap_or(""),
                        "toolName": name.as_str().unwrap_or(""),
                        "input": safe_json(&arguments),
                    }));
                }
            }
            if blocks.is_empty() {
                blocks.push(json!({"type": OPENAI_BLOCK::TEXT, "text": ""}));
            }
            output.push(json!({"role": ROLE::ASSISTANT, "content": blocks}));
        } else {
            output.push(
                json!({"role": ROLE::USER, "content": content_blocks(&prop(message, "content"))}),
            );
        }
    }
    (Value::Array(output), systems.join("\n\n"))
}

fn convert_tools(tools: &Value) -> Option<Value> {
    let items = tools.as_array()?;
    if items.is_empty() {
        return None;
    }
    let mut result = Vec::new();
    for tool in items {
        if tool.is_null() {
            continue;
        }
        let function = prop(tool, "function");
        if prop(tool, "type") == OPENAI_BLOCK::FUNCTION && function.is_object() {
            let input_schema = if nr_jsw::truthy(&prop(&function, "parameters")) {
                prop(&function, "parameters")
            } else {
                json!({"type": "object"})
            };
            result.push(json!({
                "name": prop(&function, "name"),
                "description": prop(&function, "description"),
                "input_schema": input_schema,
            }));
        } else if nr_jsw::truthy(&prop(tool, "name"))
            && (nr_jsw::truthy(&prop(tool, "input_schema"))
                || nr_jsw::truthy(&prop(tool, "parameters")))
        {
            let schema = if nr_jsw::truthy(&prop(tool, "input_schema")) {
                prop(tool, "input_schema")
            } else {
                prop(tool, "parameters")
            };
            result.push(json!({"name": prop(tool, "name"), "description": prop(tool, "description"), "input_schema": schema}));
        }
    }
    (!result.is_empty()).then_some(Value::Array(result))
}

fn date_string() -> String {
    let days = (pinned::now_ms() / 86_400_000.0).floor() as i64;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Port of `openaiToCommandCodeRequest` (`open-sse/translator/request/openai-to-commandcode.js:212`).
pub fn openai_to_command_code_request(
    model: Value,
    body: Value,
    stream: Value,
    credentials: Value,
) -> Result<Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let (messages, system) = convert_messages(&prop(&body, "messages"));
    let mut params = Map::new();
    params.insert("model".into(), model);
    params.insert("messages".into(), messages);
    params.insert(
        "stream".into(),
        Value::Bool(!matches!(stream, Value::Bool(false))),
    );
    let max = ["max_tokens", "max_output_tokens"]
        .iter()
        .map(|key| prop(&body, key))
        .find(|v| !v.is_null() && !nr_jsw::is_undefined(v))
        .unwrap_or_else(|| json!(64000));
    params.insert("max_tokens".into(), max);
    params.insert(
        "temperature".into(),
        ["temperature"]
            .iter()
            .map(|key| prop(&body, key))
            .find(|v| !v.is_null() && !nr_jsw::is_undefined(v))
            .unwrap_or_else(|| json!(0.3)),
    );
    if !system.is_empty() {
        params.insert("system".into(), Value::String(system));
    }
    if let Some(tools) = convert_tools(&prop(&body, "tools")) {
        params.insert("tools".into(), tools);
    }
    let top_p = prop(&body, "top_p");
    if !top_p.is_null() && !nr_jsw::is_undefined(&top_p) {
        params.insert("top_p".into(), top_p);
    }
    let effort = [
        prop(&body, "reasoning_effort"),
        prop(&prop(&body, "output_config"), "effort"),
        prop(&prop(&body, "reasoning"), "effort"),
    ]
    .into_iter()
    .find(|v| v.as_str().is_some());
    if let Some(effort) = effort {
        params.insert("reasoning_effort".into(), effort);
    }
    let session = prop(&credentials, "_clientSessionId");
    let thread =
        nr_xlate_shared::shared_command_code_headers::to_command_code_session_uuid(session)?;
    Ok(json!({
        "threadId": thread,
        "memory": null,
        "taste": null,
        "skills": null,
        "permissionMode": "standard",
        "config": {
            "workingDir": nr_jsw::env::cwd(),
            "date": date_string(),
            "environment": nr_jsw::env::platform(),
            "structure": [],
            "isGitRepo": false,
            "currentBranch": "",
            "mainBranch": "",
            "gitStatus": "",
            "recentCommits": [],
        },
        "params": params,
    }))
}
