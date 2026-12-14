//! Rust port of thinkingUnified.js.
#![forbid(unsafe_code)]

mod apply;
mod capture;
mod extract;
mod parse;
mod strip;

// file.js:26-30
pub fn strip_thinking_suffix(model: serde_json::Value) -> Result<serde_json::Value, String> {
    strip::strip_thinking_suffix(model)
}

// file.js:34-46
pub fn parse_suffix(model: serde_json::Value) -> Result<serde_json::Value, String> {
    parse::parse_suffix(model)
}

// file.js:50-103
pub fn extract_thinking(body: serde_json::Value) -> Result<serde_json::Value, String> {
    extract::extract_thinking(body)
}

// file.js:109-125
pub fn capture_thinking(body: serde_json::Value) -> Result<serde_json::Value, String> {
    capture::capture_thinking(body)
}

// file.js:463-485
pub fn apply_thinking(
    target_format: serde_json::Value,
    model: serde_json::Value,
    body: &mut serde_json::Value,
    provider: serde_json::Value,
    intent: serde_json::Value,
) -> Result<serde_json::Value, String> {
    apply::apply_thinking(target_format, model, body, provider, intent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn exported_strip_is_tested() {
        assert_eq!(strip_thinking_suffix(json!("m(high)")).unwrap(), json!("m"));
    }
    #[test]
    fn exported_parse_is_tested() {
        assert_eq!(
            parse_suffix(json!("m(8192)")).unwrap()["override"]["budget"],
            json!(8192)
        );
    }
    #[test]
    fn exported_extract_is_tested() {
        assert_eq!(
            extract_thinking(json!({"enable_thinking": false})).unwrap(),
            json!({"mode":"none"})
        );
    }
    #[test]
    fn exported_capture_is_tested() {
        assert_eq!(
            capture_thinking(json!({"reasoning_effort":"high"})).unwrap()["mode"],
            json!("level")
        );
    }
    #[test]
    fn exported_apply_is_tested() {
        assert_eq!(
            apply_thinking(
                json!("openai"),
                json!("m"),
                &mut json!(null),
                crate::js::undefined(),
                crate::js::undefined(),
            )
            .unwrap(),
            json!(null)
        );
    }
}
