//! JS bindings for `open-sse/translator/request/openai-to-claude.js`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use napi_derive::napi;

pub mod js;
pub mod port;
pub mod utf16;

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[allow(dead_code)]
fn run<T>(f: impl FnOnce() -> Result<T, String>) -> napi::Result<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result.map_err(napi::Error::from_reason),
        Err(payload) => Err(napi::Error::from_reason(format!(
            "Rust panic: {}",
            panic_message(&*payload)
        ))),
    }
}

/// `openaiToClaudeRequest`.
#[napi(js_name = "openaiToClaudeRequest")]
pub fn openai_to_claude_request(
    model: String,
    body: String,
    stream: String,
) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let mut body = crate::js::from_json(&body)?;
        let stream = crate::js::from_json(&stream)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::openai_to_claude_request(model, &mut body, stream) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "1".to_string(),
            serde_json::to_value(&body).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `openaiToClaudeRequestForAntigravity`.
#[napi(js_name = "openaiToClaudeRequestForAntigravity")]
pub fn openai_to_claude_request_for_antigravity(
    model: String,
    body: String,
    stream: String,
) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let mut body = crate::js::from_json(&body)?;
        let stream = crate::js::from_json(&stream)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::openai_to_claude_request_for_antigravity(model, &mut body, stream) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "1".to_string(),
            serde_json::to_value(&body).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}
