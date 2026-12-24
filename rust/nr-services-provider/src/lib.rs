//! JS bindings for `open-sse/services/provider.js`: generated from the signatures in `port.rs` by rust-anything.
//! Regenerate with `rust-anything refresh` after changing them.

use napi_derive::napi;

pub mod js;
pub mod port;
pub mod wire;

#[allow(unused_imports)]
use serde_json::Value;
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

/// `resolveOpenAICompatibleApiType`.
#[napi(js_name = "resolveOpenAICompatibleApiType")]
pub fn resolve_open_ai_compatible_api_type(
    provider: String,
    credentials: String,
) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let credentials = crate::js::from_json(&credentials)?;
        let out = port::resolve_open_ai_compatible_api_type(provider, credentials)?;
        crate::js::to_json(&out)
    })
}

/// `detectFormat`.
#[napi(js_name = "detectFormat")]
pub fn detect_format(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::detect_format(body)?;
        crate::js::to_json(&out)
    })
}

/// `getTargetFormat`.
#[napi(js_name = "getTargetFormat")]
pub fn get_target_format(provider: String, credentials: String) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let credentials = crate::js::from_json(&credentials)?;
        let out = port::get_target_format(provider, credentials)?;
        crate::js::to_json(&out)
    })
}

/// `resolveTransport`.
#[napi(js_name = "resolveTransport")]
pub fn resolve_transport(provider: String, source_format: String) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let source_format = crate::js::from_json(&source_format)?;
        let out = port::resolve_transport(provider, source_format)?;
        crate::js::to_json(&out)
    })
}

/// `isLastMessageFromUser`.
#[napi(js_name = "isLastMessageFromUser")]
pub fn is_last_message_from_user(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::is_last_message_from_user(body)?;
        crate::js::to_json(&out)
    })
}

/// `hasThinkingConfig`.
#[napi(js_name = "hasThinkingConfig")]
pub fn has_thinking_config(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::has_thinking_config(body)?;
        crate::js::to_json(&out)
    })
}

/// `normalizeThinkingConfig`.
#[napi(js_name = "normalizeThinkingConfig")]
pub fn normalize_thinking_config(body: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::normalize_thinking_config(&mut body) {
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

// ---- the binary wire ------------------------------------------------------------------------

type WireBuffers = (
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint8Array,
    napi::bindgen_prelude::Uint32Array,
);

thread_local! {
    static WIRE: std::cell::RefCell<Option<WireBuffers>> = const { std::cell::RefCell::new(None) };
    static PENDING: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    static SCRATCH: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Registers the argument, result and argument-length buffers `index.cjs` uses.
#[napi(js_name = "rustAnythingWireInit_nr_services_provider")]
pub fn rust_anything_wire_init(
    input: napi::bindgen_prelude::Uint8Array,
    output: napi::bindgen_prelude::Uint8Array,
    mut len: napi::bindgen_prelude::Uint32Array,
) {
    WIRE.with(|w| {
        let mut w = w.borrow_mut();
        if let Some((_, _, old)) = w.as_mut() {
            // SAFETY: the call is synchronous; JS does not touch `wLen` until it returns.
            let old = unsafe { old.as_mut() };
            if let Some(owner) = old.get_mut(1) {
                *owner = 0;
            }
        }
        // SAFETY: the call is synchronous; JS does not touch `wLen` until it returns.
        if let Some(owner) = unsafe { len.as_mut() }.get_mut(1) {
            *owner = 1;
        }
        *w = Some((input, output, len));
    });
}

/// Copies a result that did not fit into the (now larger) result buffer.
#[napi(js_name = "rustAnythingWireFlush_nr_services_provider")]
pub fn rust_anything_wire_flush() -> f64 {
    let bytes = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
    WIRE.with(|w| {
        let mut w = w.borrow_mut();
        let Some((_, output, _)) = w.as_mut() else {
            return -1.0;
        };
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = bytes.len().min(out.len());
        out[..n].copy_from_slice(&bytes[..n]);
        n as f64
    })
}

/// Reads the argument bytes (`wLen[0]` of them), runs `f`, and writes its result; a negative
/// return is the size of a result that did not fit, kept for `rustAnythingWireFlush`.
fn wire_io(
    f: impl FnOnce(&mut wire::Reader, &mut wire::Writer) -> Result<(), String>,
) -> napi::Result<f64> {
    WIRE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some((input, output, len)) = guard.as_mut() else {
            return Err(napi::Error::from_reason(
                "rust-anything: the wire buffers are not registered",
            ));
        };
        let len = (len.first().copied().unwrap_or(0) as usize).min(input.len());
        let mut w = wire::Writer(SCRATCH.with(|s| std::mem::take(&mut *s.borrow_mut())));
        w.0.clear();
        let result = run(|| f(&mut wire::Reader::new(&input[..len]), &mut w));
        let keep = |w: wire::Writer| SCRATCH.with(|s| *s.borrow_mut() = w.0);
        match result {
            // A result of another shape than the TS type: JS runs the call through JSON.
            Err(e) if e.reason.starts_with(wire::MISMATCH) => {
                keep(w);
                return Ok(f64::NAN);
            }
            Err(e) => {
                keep(w);
                let mut m = wire::Writer::default();
                m.string16(&e.reason);
                // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
                let out = unsafe { output.as_mut() };
                if m.0.len() > out.len() {
                    return Err(e);
                }
                out[..m.0.len()].copy_from_slice(&m.0);
                return Ok(f64::INFINITY);
            }
            Ok(()) => {}
        }
        // SAFETY: the call is synchronous; JS does not touch `output` until it returns.
        let out = unsafe { output.as_mut() };
        let n = w.0.len();
        if n > out.len() {
            PENDING.with(|p| *p.borrow_mut() = w.0);
            return Ok(-(n as f64));
        }
        out[..n].copy_from_slice(&w.0);
        keep(w);
        Ok(n as f64)
    })
}

static S_RESOLVE_OPEN_AI_COMPATIBLE_API_TYPE_0: wire::Schema = wire::Schema::Dyn;
static S_RESOLVE_OPEN_AI_COMPATIBLE_API_TYPE_1: wire::Schema = wire::Schema::Dyn;
static S_RESOLVE_OPEN_AI_COMPATIBLE_API_TYPE_OUT: wire::Schema = wire::Schema::Dyn;

/// `resolveOpenAICompatibleApiType` over the binary wire.
#[napi(js_name = "resolveOpenAICompatibleApiTypeWire")]
pub fn resolve_open_ai_compatible_api_type_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value =
            wire::read_value(r, &S_RESOLVE_OPEN_AI_COMPATIBLE_API_TYPE_0)?;
        let credentials: serde_json::Value =
            wire::read_value(r, &S_RESOLVE_OPEN_AI_COMPATIBLE_API_TYPE_1)?;
        let out = &port::resolve_open_ai_compatible_api_type(provider, credentials)?;
        wire::write_value(w, out, &S_RESOLVE_OPEN_AI_COMPATIBLE_API_TYPE_OUT)?;
        Ok(())
    })
}

static S_DETECT_FORMAT_0: wire::Schema = wire::Schema::Dyn;
static S_DETECT_FORMAT_OUT: wire::Schema = wire::Schema::Dyn;

/// `detectFormat` over the binary wire.
#[napi(js_name = "detectFormatWire")]
pub fn detect_format_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_DETECT_FORMAT_0)?;
        let out = &port::detect_format(body)?;
        wire::write_value(w, out, &S_DETECT_FORMAT_OUT)?;
        Ok(())
    })
}

static S_GET_TARGET_FORMAT_0: wire::Schema = wire::Schema::Dyn;
static S_GET_TARGET_FORMAT_1: wire::Schema = wire::Schema::Dyn;
static S_GET_TARGET_FORMAT_OUT: wire::Schema = wire::Schema::Dyn;

/// `getTargetFormat` over the binary wire.
#[napi(js_name = "getTargetFormatWire")]
pub fn get_target_format_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value = wire::read_value(r, &S_GET_TARGET_FORMAT_0)?;
        let credentials: serde_json::Value = wire::read_value(r, &S_GET_TARGET_FORMAT_1)?;
        let out = &port::get_target_format(provider, credentials)?;
        wire::write_value(w, out, &S_GET_TARGET_FORMAT_OUT)?;
        Ok(())
    })
}

static S_RESOLVE_TRANSPORT_0: wire::Schema = wire::Schema::Dyn;
static S_RESOLVE_TRANSPORT_1: wire::Schema = wire::Schema::Dyn;
static S_RESOLVE_TRANSPORT_OUT: wire::Schema = wire::Schema::Dyn;

/// `resolveTransport` over the binary wire.
#[napi(js_name = "resolveTransportWire")]
pub fn resolve_transport_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value = wire::read_value(r, &S_RESOLVE_TRANSPORT_0)?;
        let source_format: serde_json::Value = wire::read_value(r, &S_RESOLVE_TRANSPORT_1)?;
        let out = &port::resolve_transport(provider, source_format)?;
        wire::write_value(w, out, &S_RESOLVE_TRANSPORT_OUT)?;
        Ok(())
    })
}

static S_IS_LAST_MESSAGE_FROM_USER_0: wire::Schema = wire::Schema::Dyn;
static S_IS_LAST_MESSAGE_FROM_USER_OUT: wire::Schema = wire::Schema::Dyn;

/// `isLastMessageFromUser` over the binary wire.
#[napi(js_name = "isLastMessageFromUserWire")]
pub fn is_last_message_from_user_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_IS_LAST_MESSAGE_FROM_USER_0)?;
        let out = &port::is_last_message_from_user(body)?;
        wire::write_value(w, out, &S_IS_LAST_MESSAGE_FROM_USER_OUT)?;
        Ok(())
    })
}

static S_HAS_THINKING_CONFIG_0: wire::Schema = wire::Schema::Dyn;
static S_HAS_THINKING_CONFIG_OUT: wire::Schema = wire::Schema::Dyn;

/// `hasThinkingConfig` over the binary wire.
#[napi(js_name = "hasThinkingConfigWire")]
pub fn has_thinking_config_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_HAS_THINKING_CONFIG_0)?;
        let out = &port::has_thinking_config(body)?;
        wire::write_value(w, out, &S_HAS_THINKING_CONFIG_OUT)?;
        Ok(())
    })
}
