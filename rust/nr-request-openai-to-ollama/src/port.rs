//! The Rust port of `open-sse/translator/request/openai-to-ollama.js`.

#![forbid(unsafe_code)]

use serde_json::{Map, Value, json};

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(value, key)
}

fn js_string(value: &Value) -> Option<&str> {
    value.as_str()
}

fn normalize_content(content: &Value) -> String {
    if let Some(text) = js_string(content) {
        return text.to_string();
    }
    let Some(blocks) = content.as_array() else {
        return String::new();
    };
    blocks
        .iter()
        .filter_map(|block| {
            if block.is_null() || nr_jsw::is_undefined(block) {
                return None;
            }
            if prop(block, "type").as_str() != Some(nr_xlate_consts::OPENAI_BLOCK::TEXT) {
                return None;
            }
            let text = prop(block, "text");
            if !nr_jsw::truthy(&text) {
                return None;
            }
            text.as_str().map(str::to_string)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_images(content: &Value) -> Vec<Value> {
    let Some(blocks) = content.as_array() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter_map(|block| {
            if block.is_null() || nr_jsw::is_undefined(block) {
                return None;
            }
            if prop(block, "type").as_str() != Some(nr_xlate_consts::OPENAI_BLOCK::IMAGE_URL) {
                return None;
            }
            let image_url = prop(block, "image_url");
            let url = image_url
                .as_str()
                .map(str::to_string)
                .or_else(|| prop(&image_url, "url").as_str().map(str::to_string))?;
            if url.is_empty() {
                return None;
            }
            let parsed = nr_xlate_shared::concerns_image::parse_data_uri(Value::String(url))
                .ok()?
                .filter_object()?;
            parsed.get("base64").cloned()
        })
        .collect()
}

trait FilterObject {
    fn filter_object(self) -> Option<Map<String, Value>>;
}

impl FilterObject for Value {
    fn filter_object(self) -> Option<Map<String, Value>> {
        self.as_object().cloned()
    }
}

fn normalize_messages(messages: &Value) -> Value {
    let Some(messages) = messages.as_array() else {
        return messages.clone();
    };
    let mut tool_map = Map::new();
    for msg in messages {
        if prop(msg, "role").as_str() == Some(nr_xlate_consts::ROLE::ASSISTANT) {
            let calls = prop(msg, "tool_calls");
            if let Some(calls) = calls.as_array() {
                for tc in calls {
                    let id = prop(tc, "id");
                    let function = prop(tc, "function");
                    let name = prop(&function, "name");
                    if nr_jsw::truthy(&id)
                        && nr_jsw::truthy(&name)
                        && id.as_str().is_some()
                        && name.as_str().is_some()
                    {
                        let (Some(id), Some(name)) = (id.as_str(), name.as_str()) else {
                            continue;
                        };
                        tool_map.insert(id.to_string(), Value::String(name.to_string()));
                    }
                }
            }
        }
    }
    let mut result = Vec::new();
    for msg in messages {
        let role = prop(msg, "role");
        if role.as_str() == Some(nr_xlate_consts::ROLE::TOOL) {
            let content = prop(msg, "content");
            let tool_result = normalize_content(&content);
            if tool_result.is_empty() {
                continue;
            }
            let id = prop(msg, "tool_call_id");
            let name = tool_map
                .get(id.as_str().unwrap_or_default())
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| prop(msg, "name").as_str().map(str::to_string))
                .unwrap_or_else(|| "unknown_tool".to_string());
            result.push(
                json!({"role": nr_xlate_consts::ROLE::TOOL, "tool_name": name,
                "content": tool_result}),
            );
            continue;
        }
        if role.as_str() == Some(nr_xlate_consts::ROLE::ASSISTANT) {
            let calls = prop(msg, "tool_calls");
            if let Some(calls) = calls.as_array() {
                let converted = calls.iter().map(|tc| {
                    let function = prop(tc, "function");
                    let args = prop(&function, "arguments");
                    let arguments = if let Some(text) = args.as_str() {
                        nr_xlate_shared::concerns_json::safe_parse_json(
                            Value::String(text.to_string()), json!({})).unwrap_or(json!({}))
                    } else if nr_jsw::truthy(&args) { args } else { json!({}) };
                    json!({"type": nr_xlate_consts::OPENAI_BLOCK::FUNCTION,
                        "function": {"index": prop(tc, "index").as_i64().filter(|n| *n != 0).unwrap_or(0),
                        "name": prop(&function, "name").as_str().unwrap_or(""), "arguments": arguments}})
                }).collect::<Vec<_>>();
                result.push(json!({"role": nr_xlate_consts::ROLE::ASSISTANT,
                    "content": normalize_content(&prop(msg, "content")), "tool_calls": converted}));
                continue;
            }
        }
        let content = prop(msg, "content");
        let text = normalize_content(&content);
        if text.is_empty() && role.as_str() != Some(nr_xlate_consts::ROLE::ASSISTANT) {
            continue;
        }
        let images = extract_images(&content);
        let mut out = Map::new();
        out.insert("role".to_string(), role);
        out.insert("content".to_string(), Value::String(text));
        if !images.is_empty() {
            out.insert("images".to_string(), Value::Array(images));
        }
        result.push(Value::Object(out));
    }
    Value::Array(result)
}

/// Port of `openaiToOllamaRequest` (`open-sse/translator/request/openai-to-ollama.js:21`).
pub fn openai_to_ollama_request(
    model: serde_json::Value,
    body: serde_json::Value,
    stream: serde_json::Value,
) -> Result<serde_json::Value, String> {
    if body.is_null() || nr_jsw::is_undefined(&body) {
        let label = if body.is_null() { "null" } else { "undefined" };
        return Err(format!(
            "TypeError: Cannot read properties of {label} (reading 'messages')"
        ));
    }
    let raw_messages = prop(&body, "messages");
    if let Some(items) = raw_messages.as_array() {
        for item in items {
            if item.is_null() || nr_jsw::is_undefined(item) {
                let label = if item.is_null() { "null" } else { "undefined" };
                return Err(format!(
                    "TypeError: Cannot read properties of {label} (reading 'role')"
                ));
            }
        }
    }
    let messages = normalize_messages(&raw_messages);
    let mut result = Map::new();
    result.insert("model".to_string(), model);
    result.insert("messages".to_string(), messages);
    result.insert("stream".to_string(), stream);
    let mut options = Map::new();
    if !nr_jsw::is_undefined(&prop(&body, "temperature")) {
        options.insert("temperature".to_string(), prop(&body, "temperature"));
    }
    if !nr_jsw::is_undefined(&prop(&body, "max_tokens")) {
        options.insert("num_predict".to_string(), prop(&body, "max_tokens"));
    }
    if !nr_jsw::is_undefined(&prop(&body, "top_p")) {
        options.insert("top_p".to_string(), prop(&body, "top_p"));
    }
    if !options.is_empty() {
        result.insert("options".to_string(), Value::Object(options));
    }
    let tools = prop(&body, "tools");
    if nr_jsw::truthy(&tools) && tools.is_array() {
        result.insert("tools".to_string(), tools);
    }
    let tool_choice = prop(&body, "tool_choice");
    if nr_jsw::truthy(&tool_choice) {
        result.insert("tool_choice".to_string(), tool_choice);
    }
    Ok(Value::Object(result))
}
