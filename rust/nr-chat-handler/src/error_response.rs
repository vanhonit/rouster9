use serde_json::{Value, json};

/// `open-sse/config/errorConfig.js:2-14` (ERROR_TYPES) and `:17-29` (DEFAULT_ERROR_MESSAGES).
fn error_info(status: i64) -> Option<(&'static str, &'static str, &'static str)> {
    let info = match status {
        400 => ("invalid_request_error", "bad_request", "Bad request"),
        401 => (
            "authentication_error",
            "invalid_api_key",
            "Invalid API key provided",
        ),
        402 => ("billing_error", "payment_required", "Payment required"),
        403 => (
            "permission_error",
            "insufficient_quota",
            "You exceeded your current quota",
        ),
        404 => (
            "invalid_request_error",
            "model_not_found",
            "Model not found",
        ),
        406 => (
            "invalid_request_error",
            "model_not_supported",
            "Model not supported",
        ),
        429 => (
            "rate_limit_error",
            "rate_limit_exceeded",
            "Rate limit exceeded",
        ),
        500 => (
            "server_error",
            "internal_server_error",
            "Internal server error",
        ),
        502 => (
            "server_error",
            "bad_gateway",
            "Bad gateway - upstream provider error",
        ),
        503 => (
            "server_error",
            "service_unavailable",
            "Service temporarily unavailable",
        ),
        504 => ("server_error", "gateway_timeout", "Gateway timeout"),
        _ => return None,
    };
    Some(info)
}

/// Port of `open-sse/utils/error.js:9-39` (`buildErrorBody` inside `errorResponse`).
pub fn error_response(status: i64, message: &str) -> Value {
    error_response_with_headers(status, message, None)
}

pub fn error_response_with_headers(
    status: i64,
    message: &str,
    extra_headers: Option<&Value>,
) -> Value {
    let fallback = if status >= 500 {
        ("server_error", "internal_server_error", "")
    } else {
        ("invalid_request_error", "", "")
    };
    let (kind, code, default_message) = error_info(status).unwrap_or(fallback);
    let mut headers = vec![
        ["access-control-allow-origin".to_owned(), "*".to_owned()],
        ["content-type".to_owned(), "application/json".to_owned()],
    ];
    if let Some(extra) = extra_headers.and_then(Value::as_object) {
        for (name, value) in extra {
            if let Some(value) = value.as_str() {
                headers.retain(|row| row[0] != *name);
                headers.push([name.clone(), value.to_owned()]);
            }
        }
    }
    let message = if !message.is_empty() {
        message
    } else if !default_message.is_empty() {
        default_message
    } else {
        "An error occurred"
    };
    json!({"status": status, "headers": headers, "body": {"error": {"message": message, "type": kind, "code": code}}})
}

/// Port of `open-sse/utils/error.js:117-131`.
pub fn unavailable_response(
    status: i64,
    message: &str,
    retry_after: &str,
    retry_human: &str,
    extra_headers: Option<&Value>,
) -> Value {
    let mut headers = vec![
        ["content-type".to_owned(), "application/json".to_owned()],
        ["retry-after".to_owned(), retry_after.to_owned()],
    ];
    if let Some(extra) = extra_headers.and_then(Value::as_object) {
        for (name, value) in extra {
            if let Some(value) = value.as_str() {
                headers.retain(|row| row[0] != *name);
                headers.push([name.clone(), value.to_owned()]);
            }
        }
    }
    json!({"status": status, "headers": headers, "body": {"error": {"message": format!("{message} ({retry_human})")}}})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn error_shapes() {
        assert_eq!(error_response(400, "x")["status"], 400);
        assert_eq!(
            error_response(401, "x")["body"]["error"]["type"],
            "authentication_error"
        );
        let denied = error_response(403, "m");
        assert_eq!(denied["body"]["error"]["type"], "permission_error");
        assert_eq!(denied["body"]["error"]["code"], "insufficient_quota");
        assert_eq!(
            error_response(418, "")["body"]["error"]["message"],
            "An error occurred"
        );
        assert_eq!(
            error_response(599, "x")["body"]["error"]["code"],
            "internal_server_error"
        );
    }
}
