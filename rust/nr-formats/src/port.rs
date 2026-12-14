//! The Rust port of `open-sse/translator/formats.js`.
//!
//! Replace each `unimplemented!` with the port of the source function. Return `Err` where
//! the source throws or raises: the caller gets an error there too. After changing a
//! signature, run `rust-anything refresh` to regenerate the bindings. `rust-anything diff` checks
//! behavior against what the source recorded.

#![forbid(unsafe_code)]

/// Port of `detectFormatByEndpoint` (`open-sse/translator/formats.js:22`).
pub fn detect_format_by_endpoint(
    pathname: serde_json::Value,
    body: serde_json::Value,
) -> Result<serde_json::Value, String> {
    // file.js:22-35
    let path = match pathname {
        serde_json::Value::String(value) => Some(value),
        serde_json::Value::Array(_) => None,
        serde_json::Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'includes')".into());
        }
        _ => return Err("TypeError: pathname.includes is not a function".into()),
    };

    let Some(path) = path else {
        return Ok(serde_json::Value::Null);
    };
    if path.contains("/v1/responses") {
        return Ok(serde_json::Value::String(
            nr_xlate_consts::formats::OPENAI_RESPONSES.into(),
        ));
    }
    if path.contains("/v1/messages") {
        return Ok(serde_json::Value::String(
            nr_xlate_consts::formats::CLAUDE.into(),
        ));
    }
    if path.contains("/v1/chat/completions") {
        let input = if nr_jsw::is_undefined(&body) {
            None
        } else {
            match body {
                serde_json::Value::Object(ref object) => object.get("input"),
                serde_json::Value::Null => None,
                _ => None,
            }
        };
        if input.is_some_and(serde_json::Value::is_array) {
            return Ok(serde_json::Value::String(
                nr_xlate_consts::formats::OPENAI.into(),
            ));
        }
    }
    Ok(serde_json::Value::Null)
}

#[cfg(test)]
mod tests {
    use super::detect_format_by_endpoint;
    use serde_json::json;

    #[test]
    fn detects_responses_endpoint() {
        assert_eq!(
            detect_format_by_endpoint(json!("/v1/responses"), json!(null)),
            Ok(json!("openai-responses"))
        );
    }

    #[test]
    fn detects_messages_endpoint() {
        assert_eq!(
            detect_format_by_endpoint(json!("/v1/messages"), json!(null)),
            Ok(json!("claude"))
        );
    }

    #[test]
    fn detects_chat_input_array() {
        assert_eq!(
            detect_format_by_endpoint(json!("/v1/chat/completions"), json!({"input": []})),
            Ok(json!("openai"))
        );
    }

    #[test]
    fn non_string_path_throws() {
        assert!(
            detect_format_by_endpoint(json!(null), json!(null))
                .unwrap_err()
                .starts_with("TypeError:")
        );
    }
}
