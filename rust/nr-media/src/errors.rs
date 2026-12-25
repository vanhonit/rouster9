//! The Rust port of `open-sse/utils/error.js` — the pieces the media handlers share:
//! `buildErrorBody`, `errorResponse`, `createErrorResult`, `parseUpstreamError` (the call
//! without an executor) and `formatProviderError` with the cause text.

use serde_json::{Map, Value, json};

use nr_jsw::{parse, props, stringify, to_string, truthy, undefined};

use crate::net::{FetchError, Reply};
use crate::outcome::{MediaResponse, Outcome, Payload};

/// `ERROR_TYPES` of `open-sse/config/errorConfig.js`, plus its `statusCode >= 500` fallback.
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

/// `DEFAULT_ERROR_MESSAGES` of `open-sse/config/errorConfig.js`.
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

/// The response header pair every media answer carries, lowercase and sorted as
/// `response.headers.entries()` lists them.
pub fn client_headers() -> Vec<(String, String)> {
    vec![
        ("access-control-allow-origin".to_owned(), "*".to_owned()),
        ("content-type".to_owned(), "application/json".to_owned()),
    ]
}

/// Port of `buildErrorBody`: the OpenAI-compatible error envelope.
pub fn build_error_body(status_code: u16, message: &str) -> Value {
    let status = f64::from(status_code);
    let (kind, code) = error_info(status);
    let final_message = if !message.is_empty() {
        message.to_owned()
    } else {
        default_message(status)
            .unwrap_or("An error occurred")
            .to_owned()
    };
    json!({ "error": { "message": final_message, "type": kind, "code": code } })
}

/// Port of `errorResponse`: the error envelope as a response with the CORS pair.
pub fn error_response(status_code: u16, message: &str) -> MediaResponse {
    MediaResponse {
        status: status_code,
        headers: client_headers(),
        body: Payload::Bytes(stringify(&build_error_body(status_code, message)).into_bytes()),
    }
}

/// Port of `createErrorResult`: the `{ success: false, status, error, response }` the
/// account loop reads.
pub fn create_error_result(status_code: u16, message: &str) -> Outcome {
    Outcome::Failed {
        status: status_code,
        error: message.to_owned(),
        resets_at_ms: None,
        response: error_response(status_code, message),
    }
}

/// The fields of the JS `Error` that `formatProviderError` reads.
pub struct JsError {
    /// `error.message`.
    pub message: Value,
    /// `error.code`.
    pub code: Value,
    /// `error.cause?.code`.
    pub cause_code: Value,
    /// `error.cause?.message`.
    pub cause_message: Value,
}

impl JsError {
    /// `new Error(message)` — no code, no cause.
    pub fn with_message(message: String) -> Self {
        Self {
            message: json!(message),
            code: undefined(),
            cause_code: undefined(),
            cause_message: undefined(),
        }
    }

    /// The `Error` a failed `fetch` rejects with (`FetchError` on this side), its `cause`
    /// carrying the low-level code and message when there are any.
    pub fn from_fetch(error: &FetchError) -> Self {
        let mut cause = Map::new();
        if let Some(code) = &error.cause_code {
            cause.insert("code".to_owned(), json!(code));
        }
        if let Some(message) = &error.cause_message {
            cause.insert("message".to_owned(), json!(message));
        }
        let cause = Value::Object(cause);
        Self {
            message: json!(error.message),
            code: undefined(),
            cause_code: props::opt(&cause, "code"),
            cause_message: props::opt(&cause, "message"),
        }
    }
}

/// Port of `formatProviderError`: `[code]: message` with the low-level cause appended;
/// `provider` and `model` are unused, as in the source.
pub fn format_provider_error(error: &JsError, status_code: &Value) -> String {
    let status = if truthy(status_code) {
        to_string(status_code)
    } else if truthy(&error.code) {
        to_string(&error.code)
    } else {
        "FETCH_FAILED".to_owned()
    };
    let message = if truthy(&error.message) {
        to_string(&error.message)
    } else {
        "Unknown error".to_owned()
    };
    let cause = if truthy(&error.cause_code) || truthy(&error.cause_message) {
        let mut parts = Vec::new();
        if truthy(&error.cause_code) {
            parts.push(to_string(&error.cause_code));
        }
        if truthy(&error.cause_message) {
            parts.push(to_string(&error.cause_message));
        }
        format!(" (cause: {})", parts.join(": "))
    } else {
        String::new()
    };
    format!("[{status}]: {message}{cause}")
}

/// Port of `parseUpstreamError` without the executor branch: the upstream body read as
/// text, its JSON error chain flattened, `{ statusCode, message }`.
pub async fn parse_upstream_error(reply: &mut Reply) -> (u16, String) {
    let body_text = reply.text().await.unwrap_or_default();
    let message = match flatten_error_chain(&body_text) {
        Value::String(text) => text,
        // A value that is not a string goes through JSON.stringify.
        other => stringify(&other),
    };
    let status = f64::from(reply.status);
    let final_message = if !message.is_empty() {
        message
    } else {
        match default_message(status) {
            Some(text) => text.to_owned(),
            None => format!("Upstream error: {}", reply.status),
        }
    };
    (reply.status, final_message)
}

/// `json.error?.message || json.message || json.error || bodyText` — each falsy value
/// falls to the next; a read on a null parse result throws back to `bodyText`.
fn flatten_error_chain(body_text: &str) -> Value {
    let Some(json) = parse(body_text) else {
        return Value::String(body_text.to_owned());
    };
    let error = match props::get(&json, "error") {
        Ok(error) => error,
        Err(_) => return Value::String(body_text.to_owned()),
    };
    let error_message = props::opt(&error, "message");
    let top_message = props::opt(&json, "message");
    if truthy(&error_message) {
        return error_message;
    }
    if truthy(&top_message) {
        return top_message;
    }
    if truthy(&error) {
        return error;
    }
    Value::String(body_text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply_with(status: u16, body: &str) -> Reply {
        Reply {
            status,
            headers: Vec::new(),
            body: Box::pin(futures_util::stream::iter(vec![Ok(body
                .as_bytes()
                .to_vec())])),
        }
    }

    #[tokio::test]
    async fn a_json_error_object_without_a_message_is_stringified() {
        let mut reply = reply_with(400, r#"{"error":{"code":7}}"#);
        let (status, message) = parse_upstream_error(&mut reply).await;
        assert_eq!(status, 400);
        assert_eq!(message, r#"{"code":7}"#);
    }

    #[tokio::test]
    async fn a_text_body_is_passed_through_and_an_empty_one_takes_the_default() {
        let mut reply = reply_with(404, "not here");
        assert_eq!(
            parse_upstream_error(&mut reply).await,
            (404, "not here".to_owned())
        );
        let mut reply = reply_with(502, "");
        assert_eq!(
            parse_upstream_error(&mut reply).await,
            (502, "Bad gateway - upstream provider error".to_owned())
        );
        let mut reply = reply_with(418, "");
        assert_eq!(
            parse_upstream_error(&mut reply).await,
            (418, "Upstream error: 418".to_owned())
        );
    }

    #[tokio::test]
    async fn a_null_json_body_falls_back_to_the_text() {
        let mut reply = reply_with(400, "null");
        assert_eq!(
            parse_upstream_error(&mut reply).await,
            (400, "null".to_owned())
        );
    }

    #[tokio::test]
    async fn an_unreadable_body_counts_as_empty() {
        let mut reply = Reply {
            status: 500,
            headers: Vec::new(),
            body: Box::pin(futures_util::stream::iter(vec![Err(FetchError {
                name: "Error".to_owned(),
                message: "terminated".to_owned(),
                ..FetchError::default()
            })])),
        };
        let (status, message) = parse_upstream_error(&mut reply).await;
        assert_eq!(status, 500);
        assert_eq!(message, "Internal server error");
    }

    #[test]
    fn build_error_body_maps_known_and_unknown_statuses() {
        assert_eq!(
            build_error_body(401, "x")["error"]["code"],
            "invalid_api_key"
        );
        assert_eq!(
            build_error_body(422, "x")["error"]["type"],
            "invalid_request_error"
        );
        assert_eq!(build_error_body(422, "x")["error"]["code"], "");
        assert_eq!(
            build_error_body(501, "")["error"]["message"],
            "An error occurred"
        );
        assert_eq!(build_error_body(400, "")["error"]["message"], "Bad request");
    }

    #[test]
    fn format_provider_error_carries_the_cause_and_the_code() {
        let error = JsError::from_fetch(&FetchError {
            name: "TypeError".to_owned(),
            message: "fetch failed".to_owned(),
            cause_code: Some("ECONNRESET".to_owned()),
            cause_message: Some("reset".to_owned()),
        });
        assert_eq!(
            format_provider_error(&error, &json!(502)),
            "[502]: fetch failed (cause: ECONNRESET: reset)"
        );
        let error = JsError::with_message("bad key".to_owned());
        assert_eq!(format_provider_error(&error, &json!(401)), "[401]: bad key");
        let error = JsError::with_message(String::new());
        assert_eq!(
            format_provider_error(&error, &json!(401)),
            "[401]: Unknown error"
        );
    }
}
