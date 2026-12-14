//! The Rust port of `open-sse/utils/error.js`.
#![forbid(unsafe_code)]

use nr_jsw::{is_undefined, to_string, truthy};
use serde_json::{Value, json};

fn error_info(status: f64) -> (&'static str, &'static str) {
    match status {
        400.0 => ("invalid_request_error", "bad_request"),
        401.0 => ("authentication_error", "invalid_api_key"),
        402.0 => ("billing_error", "payment_required"),
        403.0 => ("permission_error", "insufficient_quota"),
        404.0 => ("invalid_request_error", "model_not_found"),
        406.0 => ("invalid_request_error", "model_not_supported"),
        429.0 => ("rate_limit_error", "rate_limit_exceeded"),
        500.0 => ("server_error", "internal_server_error"),
        502.0 => ("server_error", "bad_gateway"),
        503.0 => ("server_error", "service_unavailable"),
        504.0 => ("server_error", "gateway_timeout"),
        _ if status >= 500.0 => ("server_error", "internal_server_error"),
        _ => ("invalid_request_error", ""),
    }
}

fn default_message(status: f64) -> Option<&'static str> {
    match status {
        400.0 => Some("Bad request"),
        401.0 => Some("Invalid API key provided"),
        402.0 => Some("Payment required"),
        403.0 => Some("You exceeded your current quota"),
        404.0 => Some("Model not found"),
        406.0 => Some("Model not supported"),
        429.0 => Some("Rate limit exceeded"),
        500.0 => Some("Internal server error"),
        502.0 => Some("Bad gateway - upstream provider error"),
        503.0 => Some("Service temporarily unavailable"),
        504.0 => Some("Gateway timeout"),
        _ => None,
    }
}

/// Port of `buildErrorBody` (`open-sse/utils/error.js:9`).
pub fn build_error_body(status_code: f64, message: String) -> Result<Value, String> {
    let (kind, code) = error_info(status_code);
    let final_message = if !message.is_empty() {
        message
    } else {
        default_message(status_code)
            .unwrap_or("An error occurred")
            .to_string()
    };
    Ok(json!({
        "error": { "message": final_message, "type": kind, "code": code }
    }))
}

fn property(value: &Value, key: &str) -> Result<Value, String> {
    if value.is_null() {
        return Err(format!(
            "TypeError: Cannot read properties of null (reading '{key}')"
        ));
    }
    if is_undefined(value) {
        return Err(format!(
            "TypeError: Cannot read properties of undefined (reading '{key}')"
        ));
    }
    Ok(match value {
        Value::Object(map) => map.get(key).cloned().unwrap_or_else(nr_jsw::undefined),
        _ => nr_jsw::undefined(),
    })
}

fn object_value(value: &Value, key: &str) -> Result<Value, String> {
    let v = property(value, key)?;
    Ok(v)
}

fn status_truthy(value: &Value) -> bool {
    match value
        .as_object()
        .and_then(|o| o.get("$num"))
        .and_then(Value::as_str)
    {
        Some("NaN") | Some("-0") => false,
        _ => truthy(value),
    }
}

fn js_status_string(value: &Value) -> String {
    if let Some(name) = value
        .as_object()
        .and_then(|o| o.get("$num"))
        .and_then(Value::as_str)
    {
        return match name {
            "Infinity" => "Infinity".into(),
            "-Infinity" => "-Infinity".into(),
            _ => name.into(),
        };
    }
    to_string(value)
}

/// Port of `formatProviderError` (`open-sse/utils/error.js:142`).
pub fn format_provider_error(
    error: Value,
    _provider: String,
    _model: String,
    status_code: Value,
) -> Result<String, String> {
    let message_value = object_value(&error, "message")?;
    let message = if truthy(&message_value) {
        to_string(&message_value)
    } else {
        "Unknown error".to_string()
    };
    let status = if status_truthy(&status_code) {
        js_status_string(&status_code)
    } else {
        let code = object_value(&error, "code")?;
        if truthy(&code) {
            to_string(&code)
        } else {
            "FETCH_FAILED".to_string()
        }
    };
    let cause = property(&error, "cause")?;
    let cause_str = if truthy(&cause) {
        let cause_code = property(&cause, "code")?;
        let cause_msg = property(&cause, "message")?;
        if truthy(&cause_code) || truthy(&cause_msg) {
            let mut parts = Vec::new();
            if truthy(&cause_code) {
                parts.push(to_string(&cause_code));
            }
            if truthy(&cause_msg) {
                parts.push(to_string(&cause_msg));
            }
            format!(" (cause: {})", parts.join(": "))
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    Ok(format!("[{status}]: {message}{cause_str}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_known_error() {
        let value = build_error_body(401.0, String::new()).expect("build succeeds");
        assert_eq!(value["error"]["code"], "invalid_api_key");
    }

    #[test]
    fn formats_fallback() {
        let value =
            format_provider_error(json!({}), "provider".into(), "model".into(), Value::Null)
                .expect("format succeeds");
        assert_eq!(value, "[FETCH_FAILED]: Unknown error");
    }

    #[test]
    fn formats_cause() {
        let value = format_provider_error(
            json!({"message":"failed","cause":{"code":"ECONNRESET","message":"reset"}}),
            "provider".into(),
            "model".into(),
            Value::Null,
        )
        .expect("format succeeds");
        assert_eq!(value, "[FETCH_FAILED]: failed (cause: ECONNRESET: reset)");
    }
}
