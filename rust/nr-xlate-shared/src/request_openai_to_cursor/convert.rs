use nr_xlate_consts::{CLAUDE_BLOCK, OPENAI_BLOCK, ROLE};
use serde_json::{Map, Value, json};

fn prop(value: &Value, key: &str) -> Value {
    nr_jsw::get_undefined(value, key)
}

fn string_prop(value: &Value, key: &str) -> Option<String> {
    prop(value, key).as_str().map(ToOwned::to_owned)
}

fn extract_content(content: &Value) -> String {
    if let Some(text) = content.as_str() {
        return text.to_owned();
    }
    let Some(parts) = content.as_array() else {
        return String::new();
    };
    parts
        .iter()
        .filter_map(|part| {
            if !part.is_object() || string_prop(part, "type").as_deref() != Some(OPENAI_BLOCK::TEXT)
            {
                return None;
            }
            prop(part, "text").as_str().map(ToOwned::to_owned)
        })
        .collect()
}

fn sanitize(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(*c as u32, 0..=8 | 11..=12 | 14..=31 | 127))
        .collect()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn tool_result(name: &str, id: &str, text: &str) -> String {
    format!(
        "<tool_result>\n<tool_name>{}</tool_name>\n<tool_call_id>{}</tool_call_id>\n<result>{}</result>\n</tool_result>",
        escape(if name.is_empty() { "tool" } else { name }),
        escape(id),
        escape(&sanitize(text)),
    )
}

fn remember(map: &mut Map<String, Value>, id: &Value, name: &Value) {
    let Some(id) = id.as_str() else { return };
    if id.is_empty() {
        return;
    }
    let name = name.as_str().filter(|s| !s.is_empty()).unwrap_or("tool");
    let value = json!({"name": name});
    map.insert(id.to_owned(), value.clone());
    let normalized = id.split('\n').next().unwrap_or("").to_owned();
    if !normalized.is_empty() && normalized != id {
        map.insert(normalized, value);
    }
}

fn tool_name(map: &Map<String, Value>, id: &str) -> String {
    map.get(id)
        .and_then(|v| v.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_owned()
}

fn convert_tool_block(block: &Value, map: &Map<String, Value>) -> Option<String> {
    if string_prop(block, "type").as_deref() != Some(CLAUDE_BLOCK::TOOL_RESULT) {
        return None;
    }
    let id = prop(block, "tool_use_id");
    let id_text = id.as_str().unwrap_or("");
    Some(tool_result(
        &tool_name(map, id_text).to_string(),
        id_text,
        &extract_content(&prop(block, "content")),
    ))
}

#[expect(
    clippy::collapsible_if,
    reason = "preserve explicit JavaScript branch structure"
)]
pub fn convert_messages(messages: &Value) -> Result<Value, String> {
    let Some(messages) = messages.as_array() else {
        return Ok(Value::Array(Vec::new()));
    };
    let mut meta = Map::new();
    for msg in messages {
        if string_prop(msg, "role").as_deref() == Some(ROLE::ASSISTANT) {
            if let Some(calls) = prop(msg, "tool_calls").as_array() {
                for call in calls {
                    remember(
                        &mut meta,
                        &prop(call, "id"),
                        &prop(&prop(call, "function"), "name"),
                    );
                }
            }
            if let Some(parts) = prop(msg, "content").as_array() {
                for part in parts {
                    if string_prop(part, "type").as_deref() == Some(CLAUDE_BLOCK::TOOL_USE) {
                        remember(&mut meta, &prop(part, "id"), &prop(part, "name"));
                    }
                }
            }
        }
    }
    let mut result = Vec::new();
    for msg in messages {
        let role = string_prop(msg, "role");
        if role.as_deref() == Some(ROLE::SYSTEM) {
            result.push(json!({"role": ROLE::USER, "content": format!("[System Instructions]\n{}", extract_content(&prop(msg, "content")))}));
        } else if role.as_deref() == Some(ROLE::TOOL) {
            let id = prop(msg, "tool_call_id");
            let id_text = id.as_str().unwrap_or("");
            let name = string_prop(msg, "name").unwrap_or_else(|| tool_name(&meta, id_text));
            result.push(json!({"role": ROLE::USER, "content": tool_result(&name, id_text, &extract_content(&prop(msg, "content")))}));
        } else if matches!(role.as_deref(), Some(ROLE::USER) | Some(ROLE::ASSISTANT)) {
            if role.as_deref() == Some(ROLE::USER) {
                if let Some(parts) = prop(msg, "content").as_array() {
                    let mut joined = Vec::new();
                    for part in parts {
                        if string_prop(part, "type").as_deref() == Some(CLAUDE_BLOCK::TEXT) {
                            if let Some(text) = prop(part, "text").as_str() {
                                joined.push(text.to_owned());
                            }
                        } else if let Some(text) = convert_tool_block(part, &meta) {
                            joined.push(text);
                        }
                    }
                    let text = joined
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !text.is_empty() {
                        result.push(json!({"role": ROLE::USER, "content": text}));
                    }
                    continue;
                }
            }
            let content = extract_content(&prop(msg, "content"));
            let calls_value = prop(msg, "tool_calls");
            if role.as_deref() == Some(ROLE::ASSISTANT) {
                if let Some(calls) = calls_value.as_array() {
                    if !calls.is_empty() {
                        let mut out_calls = Vec::new();
                        for call in calls {
                            let mut out = call.as_object().cloned().unwrap_or_default();
                            out.shift_remove("index");
                            out_calls.push(Value::Object(out));
                        }
                        result.push(json!({"role": ROLE::ASSISTANT, "content": content, "tool_calls": out_calls}));
                        continue;
                    }
                }
                if let Some(parts) = prop(msg, "content").as_array() {
                    let calls: Vec<Value> = parts.iter().filter(|b| string_prop(b, "type").as_deref() == Some(CLAUDE_BLOCK::TOOL_USE)).filter_map(|b| {
                        let id = prop(b, "id");
                        if !id.as_str().is_some_and(|s| !s.is_empty()) { return None; }
                        let input = prop(b, "input");
                        let arguments = serde_json::to_string(&input).unwrap_or_else(|_| "{}".into());
                        Some(json!({"id": id, "type": OPENAI_BLOCK::FUNCTION, "function": {"name": if nr_jsw::truthy(&prop(b, "name")) { prop(b, "name") } else { json!("tool") }, "arguments": arguments}}))
                    }).collect();
                    if !calls.is_empty() {
                        result.push(json!({"role": ROLE::ASSISTANT, "content": content, "tool_calls": calls}));
                    } else if !content.is_empty() {
                        result.push(json!({"role": ROLE::ASSISTANT, "content": content}));
                    }
                } else if !content.is_empty() {
                    result.push(json!({"role": ROLE::ASSISTANT, "content": content}));
                }
            } else if !content.is_empty() {
                result.push(json!({"role": role.unwrap_or_default(), "content": content}));
            }
        }
    }
    Ok(Value::Array(result))
}
