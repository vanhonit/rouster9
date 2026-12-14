use serde_json::Value;

const MISTRAL_THINKING_PART: &str = "thinking";

fn property(value: &Value, key: &str) -> Option<Value> {
    value
        .as_object()
        .and_then(|object| object.get(key))
        .cloned()
}

fn nonempty_string(value: Option<Value>) -> Option<String> {
    match value {
        Some(Value::String(text)) if !text.is_empty() => Some(text),
        _ => None,
    }
}

// file.js:33-47
pub fn run(delta: Value) -> Result<Value, String> {
    if !nr_jsw::is_object(&delta) {
        return Ok(Value::String(String::new()));
    }
    if let Some(text) = nonempty_string(property(&delta, "reasoning_content")) {
        return Ok(Value::String(text));
    }
    if let Some(text) = nonempty_string(property(&delta, "reasoning")) {
        return Ok(Value::String(text));
    }
    if let Some(Value::Array(details)) = property(&delta, "reasoning_details") {
        let mut result = String::new();
        for detail in details {
            let selected = match detail {
                Value::String(text) => Some(Value::String(text)),
                other => property(&other, "text")
                    .filter(nr_jsw::truthy)
                    .or_else(|| property(&other, "content"))
                    .filter(nr_jsw::truthy),
            };
            if let Some(value) = selected {
                result.push_str(&nr_jsw::to_string(&value));
            }
        }
        return Ok(Value::String(result));
    }
    if let Some(Value::Array(content)) = property(&delta, "content") {
        let mut result = String::new();
        for part in content {
            if property(&part, "type").as_ref().and_then(Value::as_str)
                != Some(MISTRAL_THINKING_PART)
            {
                continue;
            }
            let thinking = property(&part, "thinking").unwrap_or_else(nr_jsw::undefined);
            let text = nr_xlate_shared::formats_gemini::extract_text_content(thinking, None)?;
            result.push_str(text.as_str().unwrap_or(""));
        }
        return Ok(Value::String(result));
    }
    Ok(Value::String(String::new()))
}
