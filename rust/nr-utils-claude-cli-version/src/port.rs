//! The Rust port of `open-sse/utils/claudeCliVersion.js`.
#![forbid(unsafe_code)]

use serde_json::Value;
const FALLBACK: &str = "2.1.322";

// open-sse/utils/claudeCliVersion.js:37
pub fn get_claude_cli_version() -> Result<Value, String> {
    Ok(Value::String(FALLBACK.into()))
}

// open-sse/utils/claudeCliVersion.js:61
pub async fn ensure_claude_cli_version(_fetch_impl: Value) -> Result<Value, String> {
    get_claude_cli_version()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fallback() {
        assert_eq!(
            get_claude_cli_version().unwrap(),
            Value::String("2.1.322".into())
        );
    }
    #[test]
    fn ensure() {
        assert_eq!(
            futures::executor::block_on(ensure_claude_cli_version(Value::Null)).unwrap(),
            Value::String("2.1.322".into())
        );
    }
    #[test]
    fn stable() {
        assert_eq!(FALLBACK.split('.').count(), 3);
    }
}
