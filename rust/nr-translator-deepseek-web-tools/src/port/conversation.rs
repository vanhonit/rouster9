use nr_jsw::to_string;
use serde_json::{Value, json};

fn text(content: &Value) -> String {
    if let Some(items) = content.as_array() {
        return items
            .iter()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("text"))
            .map(|item| to_string(item.get("text").unwrap_or(&Value::Null)))
            .collect::<Vec<_>>()
            .join("\n");
    }
    if content.is_null() {
        String::new()
    } else {
        to_string(content)
    }
}

// file.js:119-188
pub fn run(messages: Value, tool_system_prompt: Value) -> Result<Value, String> {
    let Some(messages) = messages.as_array() else {
        if messages.is_string() {
            return Ok(json!(if nr_jsw::truthy(&tool_system_prompt) {
                to_string(&tool_system_prompt)
            } else {
                String::new()
            }));
        }
        return Err("TypeError: messages is not iterable".into());
    };
    let mut systems = Vec::new();
    if nr_jsw::truthy(&tool_system_prompt) {
        systems.push(to_string(&tool_system_prompt));
    }
    let mut lines = Vec::new();
    let mut names = serde_json::Map::new();
    let mut activity = false;
    for message in messages {
        match message.get("role").and_then(Value::as_str) {
            Some("system") => {
                let t = text(message.get("content").unwrap_or(&Value::Null))
                    .trim()
                    .to_owned();
                if !t.is_empty() {
                    systems.push(t);
                }
            }
            Some("user") => {
                let t = text(message.get("content").unwrap_or(&Value::Null))
                    .trim()
                    .to_owned();
                if !t.is_empty() {
                    lines.push(format!("User: {t}"));
                }
            }
            Some("assistant") => {
                let t = text(message.get("content").unwrap_or(&Value::Null))
                    .trim()
                    .to_owned();
                let mut parts = Vec::new();
                if !t.is_empty() {
                    parts.push(t);
                }
                if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
                    for call in calls {
                        let name = call
                            .get("function")
                            .and_then(|f| f.get("name"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if let Some(id) = call.get("id").and_then(Value::as_str) {
                            names.insert(id.into(), json!(name));
                        }
                        let raw = call.get("function").and_then(|f| f.get("arguments"));
                        let args = raw
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .unwrap_or_else(|| {
                                stringify_value(raw.unwrap_or(&Value::Object(Default::default())))
                            });
                        parts.push(format!(
                            "<tool>{{\"name\": {}, \"arguments\": {args}}}</tool>",
                            serde_json::to_string(name).map_err(|e| e.to_string())?
                        ));
                        activity = true;
                    }
                }
                if !parts.is_empty() {
                    lines.push(format!("Assistant: {}", parts.join("\n")));
                }
            }
            Some("tool") => {
                let t = text(message.get("content").unwrap_or(&Value::Null))
                    .trim()
                    .to_owned();
                let name = message
                    .get("tool_call_id")
                    .and_then(Value::as_str)
                    .and_then(|id| names.get(id))
                    .and_then(Value::as_str)
                    .or_else(|| message.get("name").and_then(Value::as_str))
                    .unwrap_or("tool");
                lines.push(format!(
                    "Tool result ({name}): {}",
                    if t.is_empty() { "(no output)" } else { &t }
                ));
                activity = true;
            }
            _ => {}
        }
    }
    let mut parts = Vec::new();
    if !systems.is_empty() {
        parts.push(systems.join("\n\n"));
    }
    if !lines.is_empty() {
        parts.push(lines.join("\n\n"));
    }
    if activity {
        parts.push(
            "Continue the task using the tool results above. Do NOT repeat tool calls that already \
             succeeded; perform the next step or give the final answer."
                .into(),
        );
    }
    let value = parts.join("\n\n").replace("![]()", "");
    Ok(json!(value))
}
fn stringify_value(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "null".into())
}
