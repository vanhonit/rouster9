//! Rust port of `open-sse/rtk/pxpipe.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

fn skipped(reason: &str) -> Value {
    json!({"body": null, "summary": {"applied": false, "reason": reason}})
}

// file.js:32-98
pub async fn compress_with_pxpipe(body: Value, options: Value) -> Result<Value, String> {
    let _ = body;
    if options.is_null() {
        return Err("TypeError: Cannot destructure property 'enabled' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    let enabled = options
        .as_object()
        .and_then(|object| object.get("enabled"))
        .is_some_and(nr_jsw::truthy);
    if !enabled {
        return Ok(skipped("disabled"));
    }
    Ok(skipped("not_installed"))
}

// file.js:100-104
pub fn format_pxpipe_log(summary: Value) -> Result<Value, String> {
    let Value::Object(object) = summary else {
        return Ok(Value::Null);
    };
    if !object.get("applied").is_some_and(nr_jsw::truthy) {
        return Ok(Value::Null);
    }
    let chars = object
        .get("imagedChars")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let count = object
        .get("imageCount")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let before = object
        .get("tokensBeforeEst")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let after = object
        .get("tokensAfterEst")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let saved = object
        .get("savedPct")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let duration = object
        .get("durationMs")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    Ok(Value::String(format!(
        "imaged {chars}ch → {count} image(s) | est {before}→{after} tokens (-{saved}%) | {duration}ms"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_is_fail_open() {
        assert_eq!(
            futures::executor::block_on(compress_with_pxpipe(json!({}), json!({}))),
            Ok(skipped("disabled"))
        );
    }

    #[test]
    fn null_options_throws() {
        assert!(futures::executor::block_on(compress_with_pxpipe(json!({}), Value::Null)).is_err());
    }

    #[test]
    fn formats_applied_summary() {
        assert_eq!(
            format_pxpipe_log(
                json!({"applied":true,"imagedChars":1,"imageCount":2,"tokensBeforeEst":3,"tokensAfterEst":1,"savedPct":66.7,"durationMs":4})
            ),
            Ok(json!(
                "imaged 1ch → 2 image(s) | est 3→1 tokens (-66.7%) | 4ms"
            ))
        );
    }
}
