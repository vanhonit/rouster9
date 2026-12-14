//! The Rust port of `open-sse/utils/clientDetector.js`.

#![forbid(unsafe_code)]

use nr_jsw::{is_undefined, to_string, truthy};
use serde_json::{Value, json};

mod native_pairs;

fn property(value: &Value, key: &str) -> Result<Value, String> {
    nr_jsw::props::get(value, key)
}

fn lower_property(value: Value, key: &str) -> Result<String, String> {
    let value = property(&value, key)?;
    if !truthy(&value) {
        return Ok(String::new());
    }
    match value {
        Value::String(text) => Ok(text.to_lowercase()),
        _ => Err(format!(
            "TypeError: {}.toLowerCase is not a function",
            to_string(&value)
        )),
    }
}

fn includes(text: &str, needle: &str) -> bool {
    text.contains(needle)
}

/// Port of `detectClientTool` (`open-sse/utils/clientDetector.js:20`).
pub fn detect_client_tool(headers: Value, body: Value) -> Result<Value, String> {
    let headers = if is_undefined(&headers) {
        json!({})
    } else {
        headers
    };
    let body = if is_undefined(&body) { json!({}) } else { body };
    if property(&body, "userAgent")?.as_str() == Some("antigravity") {
        return Ok(json!("antigravity"));
    }
    let ua = lower_property(headers.clone(), "user-agent")?;
    let x_app = lower_property(headers.clone(), "x-app")?;
    let openai_intent = lower_property(headers.clone(), "openai-intent")?;
    let initiator = {
        let first = property(&headers, "x-initiator")?;
        if truthy(&first) {
            match first {
                Value::String(s) => s.to_lowercase(),
                _ => return Err("TypeError: x.toLowerCase is not a function".into()),
            }
        } else {
            lower_property(headers.clone(), "X-Initiator")?
        }
    };
    let originator = lower_property(headers, "originator")?;
    if includes(&ua, "githubcopilotchat")
        || openai_intent == "conversation-panel"
        || initiator == "user"
    {
        return Ok(json!("github-copilot"));
    }
    if includes(&ua, "claude-cli") || includes(&ua, "claude-code") || x_app == "cli" {
        return Ok(json!("claude"));
    }
    if includes(&ua, "gemini-cli") {
        return Ok(json!("gemini-cli"));
    }
    if includes(&ua, "codex-tui")
        || includes(&ua, "codex-cli")
        || includes(&ua, "codex_cli_rs")
        || includes(&ua, "codex desktop")
        || originator.starts_with("codex_")
    {
        return Ok(json!("codex"));
    }
    if includes(&ua, "deepseek-tui") {
        return Ok(json!("deepseek-tui"));
    }
    Ok(Value::Null)
}

/// Port of `isNativePassthrough` (`open-sse/utils/clientDetector.js:57`).
pub fn is_native_passthrough(client_tool: Value, provider: Value) -> Result<Value, String> {
    if !truthy(&client_tool) {
        return Ok(json!(false));
    }
    let client = to_string(&client_tool);
    let Some(native) = native_pairs::providers(&client) else {
        return Ok(json!(false));
    };
    let provider = match provider {
        Value::String(s) => s,
        _ => return Err("TypeError: provider.startsWith is not a function".into()),
    };
    let normalized = if provider.starts_with("anthropic-compatible") {
        "anthropic"
    } else {
        provider.as_str()
    };
    Ok(json!(native.contains(&normalized)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_claude() {
        let headers = json!({"user-agent": "Claude-Code"});
        assert_eq!(
            detect_client_tool(headers, json!({})).ok(),
            Some(json!("claude"))
        );
    }
    #[test]
    fn detects_antigravity() {
        assert_eq!(
            detect_client_tool(json!({}), json!({"userAgent": "antigravity"})).ok(),
            Some(json!("antigravity"))
        );
    }
    #[test]
    fn native_pair() {
        assert_eq!(
            is_native_passthrough(json!("claude"), json!("anthropic")).ok(),
            Some(json!(true))
        );
    }
}
