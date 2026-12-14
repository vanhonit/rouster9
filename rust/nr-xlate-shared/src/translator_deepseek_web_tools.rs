//! The Rust port of `open-sse/translator/deepseekWebTools.js`.
#![forbid(unsafe_code)]

mod conversation;
mod dsml;
mod extract;
mod fullwidth;
mod native;
mod normalize;
mod parse;
mod schema;
mod serialize;
mod tokens;

/// Port of `serializeDeepSeekToolPrompt` (`open-sse/translator/deepseekWebTools.js:60`).
pub fn serialize_deep_seek_tool_prompt(
    tools: serde_json::Value,
) -> Result<serde_json::Value, String> {
    serialize::run(tools)
}

/// Port of `buildToolConversationPrompt` (`open-sse/translator/deepseekWebTools.js:139`).
pub fn build_tool_conversation_prompt(
    messages: serde_json::Value,
    tool_system_prompt: serde_json::Value,
) -> Result<serde_json::Value, String> {
    conversation::run(messages, tool_system_prompt)
}

/// Port of `parseDeepSeekToolCalls` (`open-sse/translator/deepseekWebTools.js:798`).
pub fn parse_deep_seek_tool_calls(
    text: serde_json::Value,
    id_seed: Option<String>,
    requested_tools: serde_json::Value,
) -> Result<serde_json::Value, String> {
    parse::run(text, id_seed, requested_tools)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serialize_empty() {
        assert_eq!(
            serialize_deep_seek_tool_prompt(serde_json::json!([])).unwrap(),
            serde_json::json!("")
        );
    }
    #[test]
    fn conversation_empty() {
        assert_eq!(
            build_tool_conversation_prompt(serde_json::json!([]), serde_json::json!([])).unwrap(),
            serde_json::json!("")
        );
    }
    #[test]
    fn parse_empty() {
        assert_eq!(
            parse_deep_seek_tool_calls(serde_json::json!("x"), None, serde_json::json!([]))
                .unwrap(),
            serde_json::json!({"content":"x","toolCalls":null})
        );
    }
}
