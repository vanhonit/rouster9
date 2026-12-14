//! JS bindings for `open-sse/services/antigravity429Guard.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `getAntigravity429RequestBudget`.
#[napi(js_name = "getAntigravity429RequestBudget")]
pub fn get_antigravity429_request_budget(_body: String) -> napi::Result<String> {
    run(move || {
        let _body = crate::js::from_json(&_body)?;
        let out = port::get_antigravity429_request_budget(_body)?;
        crate::js::to_json(&out)
    })
}

/// `fingerprintAntigravityRequest`.
#[napi(js_name = "fingerprintAntigravityRequest")]
pub fn fingerprint_antigravity_request(
    account_id: String,
    envelope: String,
) -> napi::Result<String> {
    run(move || {
        let account_id = crate::js::from_json(&account_id)?;
        let envelope = crate::js::from_json(&envelope)?;
        let out = port::fingerprint_antigravity_request(account_id, envelope)?;
        crate::js::to_json(&out)
    })
}

/// `rememberAntigravity429Refusal`.
#[napi(js_name = "rememberAntigravity429Refusal")]
pub fn remember_antigravity429_refusal(
    key: String,
    upstream_hint_ms: String,
    now: String,
) -> napi::Result<String> {
    run(move || {
        let key = crate::js::from_json(&key)?;
        let upstream_hint_ms = crate::js::from_json(&upstream_hint_ms)?;
        let now = crate::js::from_json(&now)?;
        let out = port::remember_antigravity429_refusal(key, upstream_hint_ms, now)?;
        crate::js::to_json(&out)
    })
}

/// `getActiveAntigravityRefusal`.
#[napi(js_name = "getActiveAntigravityRefusal")]
pub fn get_active_antigravity_refusal(key: String, now: String) -> napi::Result<String> {
    run(move || {
        let key = crate::js::from_json(&key)?;
        let now = crate::js::from_json(&now)?;
        let out = port::get_active_antigravity_refusal(key, now)?;
        crate::js::to_json(&out)
    })
}

/// `buildAntigravityRefusalReplayResponse`.
#[napi(js_name = "buildAntigravityRefusalReplayResponse")]
pub fn build_antigravity_refusal_replay_response(refusal: String) -> napi::Result<String> {
    run(move || {
        let refusal = crate::js::from_json(&refusal)?;
        let out = port::build_antigravity_refusal_replay_response(refusal)?;
        crate::js::to_json(&out)
    })
}

/// `isAntigravityRefusalReplay`.
#[napi(js_name = "isAntigravityRefusalReplay")]
pub fn is_antigravity_refusal_replay(
    status: String,
    error_message: String,
) -> napi::Result<String> {
    run(move || {
        let status = crate::js::from_json(&status)?;
        let error_message = crate::js::from_json(&error_message)?;
        let out = port::is_antigravity_refusal_replay(status, error_message)?;
        crate::js::to_json(&out)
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
#[napi(js_name = "rustAnythingWireInit")]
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
#[napi(js_name = "rustAnythingWireFlush")]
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

static S_GET_ANTIGRAVITY429_REQUEST_BUDGET_0: wire::Schema = wire::Schema::Dyn;
static S_GET_ANTIGRAVITY429_REQUEST_BUDGET_OUT: wire::Schema = wire::Schema::Dyn;

/// `getAntigravity429RequestBudget` over the binary wire.
#[napi(js_name = "getAntigravity429RequestBudgetWire")]
pub fn get_antigravity429_request_budget_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let _body: serde_json::Value = wire::read_value(r, &S_GET_ANTIGRAVITY429_REQUEST_BUDGET_0)?;
        let out = &port::get_antigravity429_request_budget(_body)?;
        wire::write_value(w, out, &S_GET_ANTIGRAVITY429_REQUEST_BUDGET_OUT)?;
        Ok(())
    })
}

static S_FINGERPRINT_ANTIGRAVITY_REQUEST_0: wire::Schema = wire::Schema::Dyn;
static S_FINGERPRINT_ANTIGRAVITY_REQUEST_1: wire::Schema = wire::Schema::Dyn;
static S_FINGERPRINT_ANTIGRAVITY_REQUEST_OUT: wire::Schema = wire::Schema::Dyn;

/// `fingerprintAntigravityRequest` over the binary wire.
#[napi(js_name = "fingerprintAntigravityRequestWire")]
pub fn fingerprint_antigravity_request_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let account_id: serde_json::Value =
            wire::read_value(r, &S_FINGERPRINT_ANTIGRAVITY_REQUEST_0)?;
        let envelope: serde_json::Value =
            wire::read_value(r, &S_FINGERPRINT_ANTIGRAVITY_REQUEST_1)?;
        let out = &port::fingerprint_antigravity_request(account_id, envelope)?;
        wire::write_value(w, out, &S_FINGERPRINT_ANTIGRAVITY_REQUEST_OUT)?;
        Ok(())
    })
}

static S_REMEMBER_ANTIGRAVITY429_REFUSAL_0: wire::Schema = wire::Schema::Dyn;
static S_REMEMBER_ANTIGRAVITY429_REFUSAL_1: wire::Schema = wire::Schema::Dyn;
static S_REMEMBER_ANTIGRAVITY429_REFUSAL_2: wire::Schema = wire::Schema::Dyn;
static S_REMEMBER_ANTIGRAVITY429_REFUSAL_OUT: wire::Schema = wire::Schema::Dyn;

/// `rememberAntigravity429Refusal` over the binary wire.
#[napi(js_name = "rememberAntigravity429RefusalWire")]
pub fn remember_antigravity429_refusal_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let key: serde_json::Value = wire::read_value(r, &S_REMEMBER_ANTIGRAVITY429_REFUSAL_0)?;
        let upstream_hint_ms: serde_json::Value =
            wire::read_value(r, &S_REMEMBER_ANTIGRAVITY429_REFUSAL_1)?;
        let now: serde_json::Value = wire::read_value(r, &S_REMEMBER_ANTIGRAVITY429_REFUSAL_2)?;
        let out = &port::remember_antigravity429_refusal(key, upstream_hint_ms, now)?;
        wire::write_value(w, out, &S_REMEMBER_ANTIGRAVITY429_REFUSAL_OUT)?;
        Ok(())
    })
}

static S_GET_ACTIVE_ANTIGRAVITY_REFUSAL_0: wire::Schema = wire::Schema::Dyn;
static S_GET_ACTIVE_ANTIGRAVITY_REFUSAL_1: wire::Schema = wire::Schema::Dyn;
static S_GET_ACTIVE_ANTIGRAVITY_REFUSAL_OUT: wire::Schema = wire::Schema::Dyn;

/// `getActiveAntigravityRefusal` over the binary wire.
#[napi(js_name = "getActiveAntigravityRefusalWire")]
pub fn get_active_antigravity_refusal_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let key: serde_json::Value = wire::read_value(r, &S_GET_ACTIVE_ANTIGRAVITY_REFUSAL_0)?;
        let now: serde_json::Value = wire::read_value(r, &S_GET_ACTIVE_ANTIGRAVITY_REFUSAL_1)?;
        let out = &port::get_active_antigravity_refusal(key, now)?;
        wire::write_value(w, out, &S_GET_ACTIVE_ANTIGRAVITY_REFUSAL_OUT)?;
        Ok(())
    })
}

static S_BUILD_ANTIGRAVITY_REFUSAL_REPLAY_RESPONSE_0: wire::Schema = wire::Schema::Dyn;
static S_BUILD_ANTIGRAVITY_REFUSAL_REPLAY_RESPONSE_OUT: wire::Schema = wire::Schema::Dyn;

/// `buildAntigravityRefusalReplayResponse` over the binary wire.
#[napi(js_name = "buildAntigravityRefusalReplayResponseWire")]
pub fn build_antigravity_refusal_replay_response_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let refusal: serde_json::Value =
            wire::read_value(r, &S_BUILD_ANTIGRAVITY_REFUSAL_REPLAY_RESPONSE_0)?;
        let out = &port::build_antigravity_refusal_replay_response(refusal)?;
        wire::write_value(w, out, &S_BUILD_ANTIGRAVITY_REFUSAL_REPLAY_RESPONSE_OUT)?;
        Ok(())
    })
}

static S_IS_ANTIGRAVITY_REFUSAL_REPLAY_0: wire::Schema = wire::Schema::Dyn;
static S_IS_ANTIGRAVITY_REFUSAL_REPLAY_1: wire::Schema = wire::Schema::Dyn;
static S_IS_ANTIGRAVITY_REFUSAL_REPLAY_OUT: wire::Schema = wire::Schema::Dyn;

/// `isAntigravityRefusalReplay` over the binary wire.
#[napi(js_name = "isAntigravityRefusalReplayWire")]
pub fn is_antigravity_refusal_replay_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let status: serde_json::Value = wire::read_value(r, &S_IS_ANTIGRAVITY_REFUSAL_REPLAY_0)?;
        let error_message: serde_json::Value =
            wire::read_value(r, &S_IS_ANTIGRAVITY_REFUSAL_REPLAY_1)?;
        let out = &port::is_antigravity_refusal_replay(status, error_message)?;
        wire::write_value(w, out, &S_IS_ANTIGRAVITY_REFUSAL_REPLAY_OUT)?;
        Ok(())
    })
}
