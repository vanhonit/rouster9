//! Rust port of `open-sse/translator/concerns/finishReason.js`.
#![forbid(unsafe_code)]

mod finish_reasons;
mod js_semantics;

use finish_reasons::{CLAUDE_STOP, GEMINI_FINISH, OPENAI_FINISH};
use js_semantics::{js_to_string, js_truthy};
use serde_json::Value;

fn value(s: &str) -> Value {
    Value::String(s.to_owned())
}

// file.js:6-52
pub fn to_open_ai_finish(reason: Value, format: Value) -> Result<Value, String> {
    let format = match format {
        Value::String(format) => format,
        _ => {
            return Ok(if js_truthy(&reason) {
                reason
            } else {
                value(OPENAI_FINISH::STOP)
            });
        }
    };
    let result = match format.as_str() {
        "claude" => match reason.as_str() {
            Some(CLAUDE_STOP::END_TURN | CLAUDE_STOP::STOP_SEQUENCE) => value(OPENAI_FINISH::STOP),
            Some(CLAUDE_STOP::MAX_TOKENS) => value(OPENAI_FINISH::LENGTH),
            Some(CLAUDE_STOP::TOOL_USE) => value(OPENAI_FINISH::TOOL_CALLS),
            Some(CLAUDE_STOP::REFUSAL) => value(OPENAI_FINISH::CONTENT_FILTER),
            _ => value(OPENAI_FINISH::STOP),
        },
        "commandcode" => match reason.as_str() {
            Some("stop") => value(OPENAI_FINISH::STOP),
            Some("length") => value(OPENAI_FINISH::LENGTH),
            Some("tool-calls" | "tool_use") => value(OPENAI_FINISH::TOOL_CALLS),
            Some("content-filter") => value(OPENAI_FINISH::CONTENT_FILTER),
            Some("error") => value(OPENAI_FINISH::STOP),
            _ => {
                if js_truthy(&reason) {
                    reason
                } else {
                    value(OPENAI_FINISH::STOP)
                }
            }
        },
        "gemini" => match js_to_string(&reason).to_uppercase().as_str() {
            GEMINI_FINISH::STOP => value(OPENAI_FINISH::STOP),
            GEMINI_FINISH::MAX_TOKENS => value(OPENAI_FINISH::LENGTH),
            GEMINI_FINISH::SAFETY
            | GEMINI_FINISH::RECITATION
            | GEMINI_FINISH::BLOCKLIST
            | GEMINI_FINISH::PROHIBITED_CONTENT => value(OPENAI_FINISH::CONTENT_FILTER),
            _ => value(OPENAI_FINISH::STOP),
        },
        "kiro" | "ollama" => match reason.as_str() {
            Some("tool_calls" | "tool_use") => value(OPENAI_FINISH::TOOL_CALLS),
            Some("length" | "max_tokens") => value(OPENAI_FINISH::LENGTH),
            _ => value(OPENAI_FINISH::STOP),
        },
        _ => {
            if js_truthy(&reason) {
                reason
            } else {
                value(OPENAI_FINISH::STOP)
            }
        }
    };
    Ok(result)
}

// file.js:55-67
pub fn from_open_ai_finish(reason: Value, format: Value) -> Result<Value, String> {
    if format.as_str() != Some("claude") {
        return Ok(reason);
    }
    Ok(match reason.as_str() {
        Some(OPENAI_FINISH::STOP) => value(CLAUDE_STOP::END_TURN),
        Some(OPENAI_FINISH::LENGTH) => value(CLAUDE_STOP::MAX_TOKENS),
        Some(OPENAI_FINISH::TOOL_CALLS) => value(CLAUDE_STOP::TOOL_USE),
        Some(OPENAI_FINISH::CONTENT_FILTER) => value(CLAUDE_STOP::REFUSAL),
        _ => value(CLAUDE_STOP::END_TURN),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn to_known_and_unknown() {
        assert_eq!(
            to_open_ai_finish(json!("tool_use"), json!("claude")).unwrap(),
            json!("tool_calls")
        );
        assert_eq!(
            to_open_ai_finish(json!("unknown"), json!("claude")).unwrap(),
            json!("stop")
        );
    }

    #[test]
    fn from_known_and_unknown() {
        assert_eq!(
            from_open_ai_finish(json!("length"), json!("claude")).unwrap(),
            json!("max_tokens")
        );
        assert_eq!(
            from_open_ai_finish(json!("unknown"), json!("claude")).unwrap(),
            json!("end_turn")
        );
    }
}
