use serde_json::Value;

// file.js:26-30
pub fn strip_thinking_suffix(model: Value) -> Result<Value, String> {
    let Some(text) = model.as_str() else {
        return Ok(model);
    };
    let Some(open) = text.rfind('(') else {
        return Ok(model);
    };
    let Some(close) = text[open + 1..].find(')') else {
        return Ok(model);
    };
    let close = open + 1 + close;
    if close + 1 != text.trim_end().len() {
        return Ok(model);
    }
    if text[open + 1..close].contains(['(', ')']) {
        return Ok(model);
    }
    Ok(Value::String(text[..open].trim().to_string()))
}
