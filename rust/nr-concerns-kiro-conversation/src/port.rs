//! Rust port of the Kiro conversation concerns.
#![forbid(unsafe_code)]

mod canonicalize;
mod empty_user;
mod jsh;
mod tool_specs;
mod validate;

use serde_json::Value;

/// `kiroEmptyUserContent(hasToolResults)`.
pub fn kiro_empty_user_content(value: Value) -> Result<Value, String> {
    empty_user::kiro_empty_user_content(value)
}

/// `normalizeKiroToolSpecs(tools)`.
pub fn normalize_kiro_tool_specs(tools: Value) -> Result<Value, String> {
    tool_specs::normalize_kiro_tool_specs(tools)
}

/// `validateKiroConversation(history, currentMessage, toolSpecs = [])`: an omitted argument
/// arrives as the undefined marker, a null one as null (the two differ in the source).
pub fn validate_kiro_conversation(
    history: Value,
    current: Value,
    specs: Value,
) -> Result<Value, String> {
    validate::validate_kiro_conversation(history, current, specs)
}

/// `canonicalizeKiroConversation({ ... } = {})`: an omitted argument arrives as the undefined
/// marker, a null one as null.
pub fn canonicalize_kiro_conversation(arg: Value) -> Result<Value, String> {
    canonicalize::canonicalize_kiro_conversation(arg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn empty() {
        assert_eq!(
            kiro_empty_user_content(json!(false)).unwrap(),
            json!("continue")
        );
    }

    #[test]
    fn specs() {
        assert_eq!(
            normalize_kiro_tool_specs(json!([])).unwrap()["specs"],
            json!([])
        );
    }

    #[test]
    fn validation() {
        assert_eq!(
            validate_kiro_conversation(
                json!([]),
                json!({"userInputMessage": {"content": "x"}}),
                json!([])
            )
            .unwrap()["valid"],
            json!(true)
        );
    }

    #[test]
    fn an_omitted_and_a_null_spec_list_differ() {
        assert_eq!(
            validate_kiro_conversation(json!([]), json!(null), nr_jsw::undefined()).unwrap()["errors"],
            json!(["current"])
        );
        assert!(validate_kiro_conversation(json!([]), json!(null), json!(null)).is_err());
    }

    #[test]
    fn canonical() {
        assert_eq!(
            canonicalize_kiro_conversation(json!({})).unwrap()["valid"],
            json!(true)
        );
    }

    #[test]
    fn a_null_and_an_omitted_argument_differ() {
        assert!(canonicalize_kiro_conversation(json!(null)).is_err());
        assert_eq!(
            canonicalize_kiro_conversation(nr_jsw::undefined()).unwrap()["valid"],
            json!(true)
        );
    }
}
