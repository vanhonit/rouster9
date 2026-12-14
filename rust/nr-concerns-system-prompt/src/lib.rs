//! JS bindings for `open-sse/translator/concerns/systemPrompt.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `applyReaAllow`.
#[napi(js_name = "applyReaAllow")]
pub fn apply_rea_allow(body: String, format: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let format = crate::js::from_json(&format)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::apply_rea_allow(&mut body, format) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "0".to_string(),
            serde_json::to_value(&body).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `stripSystemPromptSegments`.
#[napi(js_name = "stripSystemPromptSegments")]
pub fn strip_system_prompt_segments(
    body: String,
    format: String,
    options: String,
) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let format = crate::js::from_json(&format)?;
        let options = crate::js::from_json(&options)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::strip_system_prompt_segments(&mut body, format, options) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "0".to_string(),
            serde_json::to_value(&body).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}
