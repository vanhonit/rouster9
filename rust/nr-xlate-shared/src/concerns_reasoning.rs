//! Rust port of `open-sse/translator/concerns/reasoning.js`.
#![forbid(unsafe_code)]

mod extract_reasoning_text;
mod lift_reasoning_aliases;
mod reasoning_delta;

/// Thin wrapper for `reasoningDelta`.
pub fn reasoning_delta(
    text: serde_json::Value,
    with_role: serde_json::Value,
) -> Result<serde_json::Value, String> {
    reasoning_delta::run(text, with_role)
}

/// Thin wrapper for `liftReasoningAliases`.
pub fn lift_reasoning_aliases(delta: serde_json::Value) -> Result<serde_json::Value, String> {
    lift_reasoning_aliases::run(delta)
}

/// Thin wrapper for `extractReasoningText`.
pub fn extract_reasoning_text(delta: serde_json::Value) -> Result<serde_json::Value, String> {
    extract_reasoning_text::run(delta)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn reasoning_delta_without_role() {
        let result = super::reasoning_delta(json!("x"), json!(false));
        assert_eq!(result.unwrap(), json!({"reasoning_content": "x"}));
    }

    #[test]
    fn lifts_reasoning_alias() {
        let result = super::lift_reasoning_aliases(json!({"reasoning": "x"}));
        assert_eq!(
            result.unwrap(),
            json!({"reasoning": "x", "reasoning_content": "x"})
        );
    }

    #[test]
    fn extracts_reasoning_details() {
        let result = super::extract_reasoning_text(
            json!({"reasoning_details": [{"text": "a"}, {"content": "b"}]}),
        );
        assert_eq!(result.unwrap(), json!("ab"));
    }
}
