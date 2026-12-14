//! JS bindings for `open-sse/translator/response/openai-responses.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `openaiToOpenAIResponsesResponse`.
#[napi(js_name = "openaiToOpenAIResponsesResponse")]
pub fn openai_to_open_ai_responses_response(chunk: String, state: String) -> napi::Result<String> {
    run(move || {
        let chunk = crate::js::from_json(&chunk)?;
        let mut state = crate::js::from_json(&state)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::openai_to_open_ai_responses_response(chunk, &mut state) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "1".to_string(),
            serde_json::to_value(&state).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `openaiResponsesToOpenAIResponse`.
#[napi(js_name = "openaiResponsesToOpenAIResponse")]
pub fn openai_responses_to_open_ai_response(chunk: String, state: String) -> napi::Result<String> {
    run(move || {
        let chunk = crate::js::from_json(&chunk)?;
        let mut state = crate::js::from_json(&state)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::openai_responses_to_open_ai_response(chunk, &mut state) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "1".to_string(),
            serde_json::to_value(&state).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}
