//! Rust port of `open-sse/rtk/customPrompt.js`.
#![forbid(unsafe_code)]
use serde_json::Value;
pub mod inject_system_prompt;
/// file.js:9
pub fn inject_custom_prompt(body: &mut Value, format: Value, text: Value) -> Result<Value, String> {
    let Some(prompt) = text.as_str() else {
        return Ok(Value::Bool(false));
    };
    if prompt.trim().is_empty() {
        return Ok(Value::Bool(false));
    }
    inject_system_prompt::inject(body, &format, prompt);
    Ok(Value::Bool(true))
}
