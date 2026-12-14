//! The Rust port of `open-sse/translator/response/cursor-to-openai.js`.
//!
//! The function below is the port of the source function. Return `Err` where the source throws or
//! raises: the caller gets an error there too. After changing a signature, run `rust-anything
//! refresh` to regenerate the bindings. `rust-anything diff` checks behavior against what the
//! source recorded.

#![forbid(unsafe_code)]

fn js_truthy(value: &serde_json::Value) -> bool {
    if crate::js::is_undefined(value) {
        return false;
    }
    match value {
        serde_json::Value::Null => false,
        serde_json::Value::Bool(value) => *value,
        serde_json::Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        serde_json::Value::String(value) => !value.is_empty(),
        serde_json::Value::Array(_) | serde_json::Value::Object(_) => true,
    }
}

/// Port of `cursorToOpenAIResponse` (`open-sse/translator/response/cursor-to-openai.js:13`).
pub fn cursor_to_open_ai_response(
    chunk: serde_json::Value,
    state: serde_json::Value,
) -> Result<serde_json::Value, String> {
    let _ = state;
    // file.js:14
    if !js_truthy(&chunk) {
        return Ok(serde_json::Value::Null);
    }

    // file.js:17
    if let serde_json::Value::Object(object) = &chunk
        && object.get("object")
            == Some(&serde_json::Value::String(
                "chat.completion.chunk".to_string(),
            ))
        && object.get("choices").is_some_and(js_truthy)
    {
        return Ok(chunk);
    }

    // file.js:22
    if let serde_json::Value::Object(object) = &chunk
        && object.get("object") == Some(&serde_json::Value::String("chat.completion".to_string()))
        && object.get("choices").is_some_and(js_truthy)
    {
        return Ok(chunk);
    }

    // file.js:26
    Ok(chunk)
}
