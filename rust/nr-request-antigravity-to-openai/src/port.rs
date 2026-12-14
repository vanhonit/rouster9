//! The Rust port of `open-sse/translator/request/antigravity-to-openai.js`.
#![forbid(unsafe_code)]

use serde_json::{Map, Value};

fn prop(v: &Value, key: &str) -> Result<Value, String> {
    nr_jsw::props::get(v, key)
}

fn get(v: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}

fn array(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}

fn normalize_schema(schema: Value) -> Value {
    if !nr_jsw::is_object(&schema) {
        return schema;
    }
    let mut result = schema;
    if let Value::Object(ref mut m) = result {
        if let Some(Value::String(s)) = m.get_mut("type") {
            *s = s.to_lowercase();
        }
        m.shift_remove("enumDescriptions");
        if let Some(Value::Object(properties)) = m.get("properties").cloned() {
            let mut normalized = Map::new();
            for (key, value) in properties {
                normalized.insert(key, normalize_schema(value));
            }
            m.insert("properties".into(), Value::Object(normalized));
        }
        if let Some(items) = m.get("items").cloned() {
            m.insert("items".into(), normalize_schema(items));
        }
    }
    result
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0u8;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32;
        buf = (buf << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    if bits >= 6 || (input.contains('=') && !input.ends_with('=')) {
        return None;
    }
    Some(out)
}

fn convert_content(content: &Value) -> Result<Option<Value>, String> {
    let role_value = get(content, "role");
    let role = if role_value == Value::String(nr_xlate_consts::GEMINI_ROLE::MODEL.into()) {
        nr_xlate_consts::ROLE::ASSISTANT
    } else if role_value == Value::String(nr_xlate_consts::GEMINI_ROLE::USER.into()) {
        nr_xlate_consts::ROLE::USER
    } else {
        role_value.as_str().unwrap_or("")
    };
    let parts_value = get(content, "parts");
    let Some(parts) = array(&parts_value) else {
        return Ok(None);
    };
    let mut text_parts = Vec::new();
    let mut tool_calls = Vec::new();
    let mut tool_results = Vec::new();
    let mut reasoning = String::new();
    for part in parts {
        let thought = get(part, "thought");
        let text = get(part, "text");
        if thought == Value::Bool(true) && nr_jsw::truthy(&text) {
            if let Some(s) = text.as_str() {
                reasoning.push_str(s);
            }
            continue;
        }
        if nr_jsw::truthy(&get(part, "thoughtSignature")) && !nr_jsw::is_undefined(&text) {
            if nr_jsw::truthy(&text) {
                text_parts.push(
                    serde_json::json!({"type": nr_xlate_consts::OPENAI_BLOCK::TEXT, "text": text}),
                );
            }
            continue;
        }
        if !nr_jsw::is_undefined(&text) && text != Value::String(String::new()) {
            text_parts.push(
                serde_json::json!({"type": nr_xlate_consts::OPENAI_BLOCK::TEXT, "text": text}),
            );
        }
        let inline = get(part, "inlineData");
        if nr_jsw::truthy(&inline) {
            let mime_value = get(&inline, "mimeType");
            let data = get(&inline, "data");
            let mime_original = mime_value.as_str().unwrap_or("");
            let mime = mime_original
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let is_text = mime.starts_with("text/")
                || mime == "application/json"
                || mime.ends_with("+json")
                || mime == "application/xml"
                || mime.ends_with("+xml")
                || mime == "application/yaml"
                || mime == "application/x-yaml";
            let Some(data) = data.as_str() else {
                return Err("AntigravityInlineDataError: Invalid inline data payload".into());
            };
            if mime.starts_with("image/") {
                let uri = nr_xlate_shared::concerns_image::encode_data_uri(
                    Value::String(mime),
                    Value::String(data.into()),
                )?;
                text_parts.push(
                    serde_json::json!({"type": nr_xlate_consts::OPENAI_BLOCK::IMAGE_URL,
                    "image_url": {"url": uri}}),
                );
            } else if is_text {
                let Some(bytes) = decode_base64(data) else {
                    return Err(
                        "AntigravityInlineDataError: Invalid inline text data or charset".into(),
                    );
                };
                let text = if mime_original.to_lowercase().contains("iso-8859-1")
                    || mime_original.to_lowercase().contains("latin1")
                {
                    bytes.iter().map(|byte| char::from(*byte)).collect()
                } else {
                    String::from_utf8(bytes).map_err(|_| {
                        "AntigravityInlineDataError: Invalid inline text data or charset"
                            .to_string()
                    })?
                };
                text_parts.push(
                    serde_json::json!({"type": nr_xlate_consts::OPENAI_BLOCK::TEXT, "text": text}),
                );
            } else {
                return Err(
                    "AntigravityInlineDataError: Unsupported inline data media type".into(),
                );
            }
        }
        let call = get(part, "functionCall");
        if nr_jsw::truthy(&call) {
            let name = get(&call, "name");
            let id = get(&call, "id");
            let id = if nr_jsw::truthy(&id) {
                id
            } else {
                Value::String(format!("call_{}", name.as_str().unwrap_or("")))
            };
            let args = get(&call, "args");
            let args = if nr_jsw::truthy(&args) {
                args
            } else {
                Value::Object(Map::new())
            };
            tool_calls.push(serde_json::json!({"id": id, "type": nr_xlate_consts::OPENAI_BLOCK::FUNCTION,
                "function": {"name": name, "arguments": serde_json::to_string(&args).unwrap_or_else(|_| "{}".into())}}));
        }
        let response = get(part, "functionResponse");
        if nr_jsw::truthy(&response) {
            let name = get(&response, "name");
            let id = get(&response, "id");
            let id = if nr_jsw::truthy(&id) {
                id
            } else {
                Value::String(format!("call_{}", name.as_str().unwrap_or("")))
            };
            let result = get(&response, "response");
            let result = if nr_jsw::truthy(&get(&result, "result")) {
                get(&result, "result")
            } else if !nr_jsw::is_undefined(&result) {
                result
            } else {
                Value::Object(Map::new())
            };
            tool_results.push(
                serde_json::json!({"role": nr_xlate_consts::ROLE::TOOL, "tool_call_id": id,
                "content": serde_json::to_string(&result).unwrap_or_else(|_| "{}".into())}),
            );
        }
    }
    let collapsed = || {
        nr_xlate_shared::concerns_message::collapse_text_parts(
            Value::Array(text_parts.clone()),
            None,
        )
    };
    if !tool_results.is_empty() {
        if !tool_calls.is_empty() || !text_parts.is_empty() || !reasoning.is_empty() {
            let mut assistant = Map::new();
            assistant.insert(
                "role".into(),
                Value::String(nr_xlate_consts::ROLE::ASSISTANT.into()),
            );
            if !text_parts.is_empty() {
                assistant.insert("content".into(), collapsed()?);
            }
            if !reasoning.is_empty() {
                assistant.insert("reasoning_content".into(), Value::String(reasoning));
            }
            if !tool_calls.is_empty() {
                assistant.insert("tool_calls".into(), Value::Array(tool_calls));
            }
            tool_results.push(Value::Object(assistant));
        }
        return Ok(Some(Value::Array(tool_results)));
    }
    if !tool_calls.is_empty() {
        let mut msg = Map::new();
        msg.insert(
            "role".into(),
            Value::String(nr_xlate_consts::ROLE::ASSISTANT.into()),
        );
        if !text_parts.is_empty() {
            msg.insert("content".into(), collapsed()?);
        }
        if !reasoning.is_empty() {
            msg.insert("reasoning_content".into(), Value::String(reasoning));
        }
        msg.insert("tool_calls".into(), Value::Array(tool_calls));
        return Ok(Some(Value::Object(msg)));
    }
    if !text_parts.is_empty() || !reasoning.is_empty() {
        let mut msg = Map::new();
        msg.insert("role".into(), Value::String(role.into()));
        if !text_parts.is_empty() {
            msg.insert("content".into(), collapsed()?);
        }
        if !reasoning.is_empty() {
            msg.insert("reasoning_content".into(), Value::String(reasoning));
        }
        return Ok(Some(Value::Object(msg)));
    }
    Ok(None)
}

fn extract_text(instruction: &Value) -> String {
    if let Some(s) = instruction.as_str() {
        return s.into();
    }
    array(&get(instruction, "parts"))
        .map(|parts| {
            parts.iter().fold(String::new(), |mut text, part| {
                if let Some(value) = get(part, "text").as_str() {
                    text.push_str(value);
                }
                text
            })
        })
        .unwrap_or_default()
}

// file.js:12-86
pub fn antigravity_to_open_ai_request(
    model: Value,
    body: Value,
    stream: Value,
) -> Result<Value, String> {
    let request = prop(&body, "request")?;
    let req = if nr_jsw::truthy(&request) {
        request
    } else {
        body
    };
    let mut result = Map::new();
    result.insert("model".into(), model);
    result.insert("messages".into(), Value::Array(Vec::new()));
    result.insert("stream".into(), stream);
    let config = get(&req, "generationConfig");
    if nr_jsw::truthy(&config) {
        let max = get(&config, "maxOutputTokens");
        if nr_jsw::truthy(&max) {
            let temp = serde_json::json!({"max_tokens": max, "tools": get(&req, "tools")});
            let value = nr_xlate_shared::formats_max_tokens::adjust_max_tokens(temp, None)?;
            result.insert("max_tokens".into(), nr_jsw::number(value));
        }
        for (source, target) in [
            ("temperature", "temperature"),
            ("topP", "top_p"),
            ("topK", "top_k"),
        ] {
            let value = get(&config, source);
            if !nr_jsw::is_undefined(&value) {
                result.insert(target.into(), value);
            }
        }
        let thinking = get(&config, "thinkingConfig");
        if nr_jsw::truthy(&thinking) {
            let budget = get(&thinking, "thinkingBudget");
            let budget = if nr_jsw::truthy(&budget) {
                budget
            } else {
                Value::from(0)
            };
            let effort = nr_xlate_shared::concerns_thinking::budget_to_effort(budget)?;
            if nr_jsw::truthy(&effort) {
                result.insert("reasoning_effort".into(), effort);
            }
        }
    }
    let instruction = get(&req, "systemInstruction");
    if nr_jsw::truthy(&instruction) {
        let text = extract_text(&instruction);
        if !text.is_empty()
            && let Some(messages) = result.get_mut("messages").and_then(Value::as_array_mut)
        {
            messages
                .push(serde_json::json!({"role": nr_xlate_consts::ROLE::SYSTEM, "content": text}));
        }
    }
    let contents = get(&req, "contents");
    if let Some(contents) = array(&contents) {
        for content in contents {
            if let Some(converted) = convert_content(content)? {
                if let Some(items) = converted.as_array() {
                    if let Some(messages) = result.get_mut("messages").and_then(Value::as_array_mut)
                    {
                        messages.extend(items.iter().cloned());
                    }
                } else {
                    if let Some(messages) = result.get_mut("messages").and_then(Value::as_array_mut)
                    {
                        messages.push(converted);
                    }
                }
            }
        }
    }
    let tools = get(&req, "tools");
    if let Some(tools) = array(&tools) {
        let mut output = Vec::new();
        for tool in tools {
            if let Some(declarations) = array(&get(tool, "functionDeclarations")) {
                for func in declarations {
                    let description = get(func, "description");
                    let description = if nr_jsw::truthy(&description) {
                        description
                    } else {
                        Value::String(String::new())
                    };
                    let parameters = normalize_schema(get(func, "parameters"));
                    let parameters = if nr_jsw::truthy(&parameters) {
                        parameters
                    } else {
                        serde_json::json!({"type":"object","properties":{}})
                    };
                    output.push(serde_json::json!({"type": nr_xlate_consts::OPENAI_BLOCK::FUNCTION,
                        "function": {"name": get(func, "name"), "description": description, "parameters": parameters}}));
                }
            }
        }
        result.insert("tools".into(), Value::Array(output));
    }
    Ok(Value::Object(result))
}
