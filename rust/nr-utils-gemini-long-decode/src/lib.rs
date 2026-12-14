//! JS bindings for `open-sse/utils/geminiLongDecode.js`: generated from the signatures in `port.rs` by rust-anything.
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

#[allow(dead_code)]
async fn run_async<T>(f: impl std::future::Future<Output = Result<T, String>>) -> napi::Result<T> {
    use futures::FutureExt as _;
    match std::panic::AssertUnwindSafe(f).catch_unwind().await {
        Ok(result) => result.map_err(napi::Error::from_reason),
        Err(payload) => Err(napi::Error::from_reason(format!(
            "Rust panic: {}",
            panic_message(&*payload)
        ))),
    }
}

/// `supportsGeminiLongDecode`.
#[napi(js_name = "supportsGeminiLongDecode")]
pub fn supports_gemini_long_decode(provider: String, model: String) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let model = crate::js::from_json(&model)?;
        let out = port::supports_gemini_long_decode(provider, model)?;
        crate::js::to_json(&out)
    })
}

/// `wantsGeminiLongDecode`.
#[napi(js_name = "wantsGeminiLongDecode")]
pub fn wants_gemini_long_decode(
    provider: String,
    model: String,
    generation_config: String,
) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let model = crate::js::from_json(&model)?;
        let generation_config = crate::js::from_json(&generation_config)?;
        let out = port::wants_gemini_long_decode(provider, model, generation_config)?;
        crate::js::to_json(&out)
    })
}

/// `addGeminiUsage`.
#[napi(js_name = "addGeminiUsage")]
pub fn add_gemini_usage(total: String, usage: String) -> napi::Result<String> {
    run(move || {
        let total = crate::js::from_json(&total)?;
        let usage = crate::js::from_json(&usage)?;
        let out = port::add_gemini_usage(total, usage)?;
        crate::js::to_json(&out)
    })
}

/// `continueGeminiJson`.
#[napi(js_name = "continueGeminiJson")]
pub async fn continue_gemini_json(
    first_response: String,
    next_hop: String,
    arg2: String,
) -> napi::Result<String> {
    run_async(async move {
        let first_response = crate::js::from_json(&first_response)?;
        let next_hop = crate::js::from_json(&next_hop)?;
        let arg2 = crate::js::from_json(&arg2)?;
        let out = port::continue_gemini_json(first_response, next_hop, arg2).await?;
        crate::js::to_json(&out)
    })
    .await
}

/// `continueGeminiStream`.
#[napi(js_name = "continueGeminiStream")]
pub fn continue_gemini_stream(
    first_response: String,
    next_hop: String,
    arg2: String,
) -> napi::Result<String> {
    run(move || {
        let first_response = crate::js::from_json(&first_response)?;
        let next_hop = crate::js::from_json(&next_hop)?;
        let arg2 = crate::js::from_json(&arg2)?;
        let out = port::continue_gemini_stream(first_response, next_hop, arg2)?;
        crate::js::to_json(&out)
    })
}

/// `withGeminiLongDecode`.
#[napi(js_name = "withGeminiLongDecode")]
pub async fn with_gemini_long_decode(result: String, arg1: String) -> napi::Result<String> {
    run_async(async move {
        let result = crate::js::from_json(&result)?;
        let arg1 = crate::js::from_json(&arg1)?;
        let out = port::with_gemini_long_decode(result, arg1).await?;
        crate::js::to_json(&out)
    })
    .await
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
#[napi(js_name = "rustAnythingWireInit_nr_utils_gemini_long_decode")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_utils_gemini_long_decode")]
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

static S_SUPPORTS_GEMINI_LONG_DECODE_0: wire::Schema = wire::Schema::Dyn;
static S_SUPPORTS_GEMINI_LONG_DECODE_1: wire::Schema = wire::Schema::Dyn;
static S_SUPPORTS_GEMINI_LONG_DECODE_OUT: wire::Schema = wire::Schema::Dyn;

/// `supportsGeminiLongDecode` over the binary wire.
#[napi(js_name = "supportsGeminiLongDecodeWire")]
pub fn supports_gemini_long_decode_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value = wire::read_value(r, &S_SUPPORTS_GEMINI_LONG_DECODE_0)?;
        let model: serde_json::Value = wire::read_value(r, &S_SUPPORTS_GEMINI_LONG_DECODE_1)?;
        let out = &port::supports_gemini_long_decode(provider, model)?;
        wire::write_value(w, out, &S_SUPPORTS_GEMINI_LONG_DECODE_OUT)?;
        Ok(())
    })
}

static S_WANTS_GEMINI_LONG_DECODE_0: wire::Schema = wire::Schema::Dyn;
static S_WANTS_GEMINI_LONG_DECODE_1: wire::Schema = wire::Schema::Dyn;
static S_WANTS_GEMINI_LONG_DECODE_2: wire::Schema = wire::Schema::Dyn;
static S_WANTS_GEMINI_LONG_DECODE_OUT: wire::Schema = wire::Schema::Dyn;

/// `wantsGeminiLongDecode` over the binary wire.
#[napi(js_name = "wantsGeminiLongDecodeWire")]
pub fn wants_gemini_long_decode_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value = wire::read_value(r, &S_WANTS_GEMINI_LONG_DECODE_0)?;
        let model: serde_json::Value = wire::read_value(r, &S_WANTS_GEMINI_LONG_DECODE_1)?;
        let generation_config: serde_json::Value =
            wire::read_value(r, &S_WANTS_GEMINI_LONG_DECODE_2)?;
        let out = &port::wants_gemini_long_decode(provider, model, generation_config)?;
        wire::write_value(w, out, &S_WANTS_GEMINI_LONG_DECODE_OUT)?;
        Ok(())
    })
}

static S_ADD_GEMINI_USAGE_0: wire::Schema = wire::Schema::Dyn;
static S_ADD_GEMINI_USAGE_1: wire::Schema = wire::Schema::Dyn;
static S_ADD_GEMINI_USAGE_OUT: wire::Schema = wire::Schema::Dyn;

/// `addGeminiUsage` over the binary wire.
#[napi(js_name = "addGeminiUsageWire")]
pub fn add_gemini_usage_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let total: serde_json::Value = wire::read_value(r, &S_ADD_GEMINI_USAGE_0)?;
        let usage: serde_json::Value = wire::read_value(r, &S_ADD_GEMINI_USAGE_1)?;
        let out = &port::add_gemini_usage(total, usage)?;
        wire::write_value(w, out, &S_ADD_GEMINI_USAGE_OUT)?;
        Ok(())
    })
}

static S_CONTINUE_GEMINI_STREAM_0: wire::Schema = wire::Schema::Dyn;
static S_CONTINUE_GEMINI_STREAM_1: wire::Schema = wire::Schema::Dyn;
static S_CONTINUE_GEMINI_STREAM_OUT: wire::Schema = wire::Schema::Dyn;

/// `continueGeminiStream` over the binary wire.
#[napi(js_name = "continueGeminiStreamWire")]
pub fn continue_gemini_stream_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let first_response: serde_json::Value = wire::read_value(r, &S_CONTINUE_GEMINI_STREAM_0)?;
        let next_hop: serde_json::Value = wire::read_value(r, &S_CONTINUE_GEMINI_STREAM_1)?;
        let arg2: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let out = &port::continue_gemini_stream(first_response, next_hop, arg2)?;
        wire::write_value(w, out, &S_CONTINUE_GEMINI_STREAM_OUT)?;
        Ok(())
    })
}
