//! Port of `open-sse/utils/error.js:9-21,30-39,59-105,142-150`.
use serde_json::{Value, json};

fn default_message(status: i64) -> &'static str {
    // `open-sse/config/errorConfig.js`: DEFAULT_ERROR_MESSAGES.
    match status {
        400 => "Bad request",
        401 => "Invalid API key provided",
        402 => "Payment required",
        403 => "You exceeded your current quota",
        404 => "Model not found",
        406 => "Model not supported",
        429 => "Rate limit exceeded",
        500 => "Internal server error",
        502 => "Bad gateway - upstream provider error",
        503 => "Service temporarily unavailable",
        504 => "Gateway timeout",
        _ => "An error occurred",
    }
}

fn error_info(status: i64) -> (&'static str, &'static str) {
    // `open-sse/config/errorConfig.js`: ERROR_TYPES.
    match status {
        400 => ("invalid_request_error", "bad_request"),
        401 => ("authentication_error", "invalid_api_key"),
        402 => ("billing_error", "payment_required"),
        403 => ("permission_error", "insufficient_quota"),
        404 => ("invalid_request_error", "model_not_found"),
        406 => ("invalid_request_error", "model_not_supported"),
        429 => ("rate_limit_error", "rate_limit_exceeded"),
        500 => ("server_error", "internal_server_error"),
        502 => ("server_error", "bad_gateway"),
        503 => ("server_error", "service_unavailable"),
        504 => ("server_error", "gateway_timeout"),
        _ if status >= 500 => ("server_error", "internal_server_error"),
        _ => ("invalid_request_error", ""),
    }
}

pub fn format_provider_error(message: &str, status: i64) -> String {
    // `open-sse/utils/error.js:142-149`: formatProviderError.
    format!("[{status}]: {message}")
}

type ErrorParser<'a> = &'a mut dyn FnMut(&Value) -> Option<Value>;

pub fn parse_upstream_error(
    response: &Value,
    executor: Option<ErrorParser<'_>>,
) -> (i64, String, Option<Value>) {
    // `open-sse/utils/error.js:59-89`: response.text(), executor.parseError(), generic JSON parsing.
    let status = response.get("status").and_then(Value::as_i64).unwrap_or(0);
    let body = response.get("body").and_then(Value::as_str).unwrap_or("");
    if let Some(parse) = executor {
        let parsed = parse(response);
        if let Some(parsed) = parsed.filter(Value::is_object) {
            let message = parsed
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| default_message(status).to_owned());
            return (
                parsed
                    .get("status")
                    .and_then(Value::as_i64)
                    .unwrap_or(status),
                message,
                parsed.get("resetsAtMs").cloned(),
            );
        }
    }
    let message = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|e| e.get("message"))
                .cloned()
                .or_else(|| value.get("message").cloned())
                .or_else(|| value.get("error").cloned())
        })
        .and_then(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .or_else(|| Some(nr_jsw::stringify(&value)))
        })
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            if body.is_empty() {
                default_message(status).to_owned()
            } else {
                body.to_owned()
            }
        });
    (status, message, None)
}

/// Local port of `upstreamResponseHeaders` because the shared port currently returns `{}`
/// for objects instead of forwarding the JS allowlist (`open-sse/utils/upstreamHeaders.js:1-10`).
pub fn upstream_response_headers(headers: &Value) -> Value {
    let mut filtered = serde_json::Map::new();
    if let Some(object) = headers.as_object() {
        for (name, value) in object {
            let key = name.to_ascii_lowercase();
            if key == "retry-after"
                || key == "x-should-retry"
                || key.starts_with("anthropic-ratelimit-")
            {
                filtered.insert(key, value.clone());
            }
        }
    }
    Value::Object(filtered)
}

pub fn create_error_result(
    status: i64,
    message: &str,
    resets_at_ms: Option<Value>,
    extra_headers: Option<&Value>,
) -> Value {
    // `open-sse/utils/error.js:99-106`: createErrorResult.
    let (kind, code) = error_info(status);
    let body = json!({"error":{"message":message,"type":kind,"code":code}});
    let mut headers = vec![
        ("access-control-allow-origin".to_owned(), "*".to_owned()),
        ("content-type".to_owned(), "application/json".to_owned()),
    ];
    let filtered_extra = extra_headers
        .map(upstream_response_headers)
        .unwrap_or_else(|| json!({}));
    if let Some(extra) = filtered_extra.as_object() {
        for (name, value) in extra {
            if let Some(value) = value.as_str() {
                headers.retain(|(key, _)| key != name);
                headers.push((name.clone(), value.to_owned()));
            }
        }
    }
    serde_json::json!({"success":false,"status":status,"error":message,"resetsAtMs":resets_at_ms.unwrap_or(Value::Null),"response":{"status":status,"headers":headers.iter().map(|(k,v)| json!([k,v])).collect::<Vec<_>>(),"body":nr_jsw::stringify(&body)}})
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scripted_429() {
        let (s, m, _) = parse_upstream_error(
            &json!({"status":429,"body":"{\"error\":{\"message\":\"rate limited\"}}"}),
            None,
        );
        assert_eq!((s, m), (429, "rate limited".to_owned()));
    }
    #[test]
    fn provider_parser() {
        let mut p = |_r: &Value| Some(json!({"status":429,"message":"custom","resetsAtMs":7}));
        assert_eq!(
            parse_upstream_error(&json!({"status":500,"body":""}), Some(&mut p)).1,
            "custom"
        );
    }
    #[test]
    fn upstream_headers_forward_only_source_allowlist() {
        assert_eq!(
            upstream_response_headers(&json!({
                "Retry-After": "2",
                "X-Should-Retry": "true",
                "Anthropic-RateLimit-Requests-Limit": "10",
                "content-type": "application/json",
            })),
            json!({
                "retry-after": "2",
                "x-should-retry": "true",
                "anthropic-ratelimit-requests-limit": "10",
            })
        );
    }

    #[test]
    fn response_mapping() {
        assert_eq!(
            create_error_result(429, "x", None, None)["response"]["status"],
            429
        );
        assert!(
            create_error_result(401, "x", None, None)["response"]["body"]
                .as_str()
                .is_some()
        );
    }
}
