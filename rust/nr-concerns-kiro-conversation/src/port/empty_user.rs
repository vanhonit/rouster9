// file.js:19
use serde_json::{Value, json};
pub const KIRO_TOOL_RESULTS_PLACEHOLDER: &str = "Tool results provided."; // source file.js:15
pub const KIRO_EMPTY_USER_PLACEHOLDER: &str = "continue"; // source file.js:16
pub fn kiro_empty_user_content(value: Value) -> Result<Value, String> {
    let has = match value {
        Value::Null => false,
        Value::Bool(b) => b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    };
    Ok(json!(if has {
        KIRO_TOOL_RESULTS_PLACEHOLDER
    } else {
        KIRO_EMPTY_USER_PLACEHOLDER
    }))
}
