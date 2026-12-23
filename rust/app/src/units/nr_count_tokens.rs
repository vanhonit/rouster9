//! `/v1/messages/count_tokens` (src/app/api/v1/messages/count_tokens/route.js): the original's
//! estimate, characters divided by four. Standalone only: in hybrid mode Node keeps answering it.
//! Proof: rust/testkit/manage-diff.mjs.
use axum::body::to_bytes;
use axum::extract::{Request, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use crate::original::{self, Original};
use crate::standalone::{chat_local, remote_refusal};

const MAX_BODY: usize = 64 * 1024 * 1024;
const CORS: [(&str, &str); 3] = [
    ("access-control-allow-origin", "*"),
    ("access-control-allow-methods", "POST, OPTIONS"),
    ("access-control-allow-headers", "*"),
];

/// `string.length`: UTF-16 units.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `countValueChars`
fn value_chars(value: &Value) -> usize {
    match value {
        Value::Null => 0,
        Value::String(text) => length(text),
        Value::Array(items) => items.iter().map(value_chars).sum(),
        Value::Object(map) => map.iter().map(|(k, v)| length(k) + value_chars(v)).sum(),
        Value::Bool(_) | Value::Number(_) => length(&nr_jsw::js_to_string(value)),
    }
}

/// `countContentBlockChars`
fn block_chars(block: &Value) -> usize {
    match block["type"].as_str() {
        Some("text") => value_chars(&block["text"]),
        Some("tool_use") => value_chars(&block["name"]) + value_chars(&block["input"]),
        Some("tool_result") => value_chars(&block["content"]),
        Some("thinking") => value_chars(&block["thinking"]),
        _ => value_chars(block),
    }
}

/// `estimateAnthropicInputTokens`
fn estimate(body: &Value) -> usize {
    let messages = body["messages"].as_array().into_iter().flatten();
    let messages = messages.map(|message| match &message["content"] {
        Value::Array(blocks) => blocks.iter().map(block_chars).sum(),
        content => value_chars(content),
    });
    let total = value_chars(&body["system"]) + value_chars(&body["tools"]);
    (total + messages.sum::<usize>()).div_ceil(4)
}

pub async fn handle(req: Request) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    if let Some(original) = original.filter(|original| !original.is_standalone()) {
        return original::proxy(State(original), req).await;
    }
    if !chat_local(&req) {
        return remote_refusal();
    }
    if req.method() == Method::OPTIONS {
        return CORS.into_response();
    }
    let Ok(bytes) = to_bytes(req.into_body(), MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let (status, body) = match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Null) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Ok(body) => (StatusCode::OK, json!({"input_tokens": estimate(&body)})),
        Err(_) => (
            StatusCode::BAD_REQUEST,
            json!({"error": "Invalid JSON body"}),
        ),
    };
    let kind = [("content-type", "application/json")];
    (status, CORS, kind, body.to_string()).into_response()
}
