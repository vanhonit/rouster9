//! JS bindings for `open-sse/utils/opencodeFingerprint.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `fingerprintToolKey`.
#[napi(js_name = "fingerprintToolKey")]
pub fn fingerprint_tool_key(name: String) -> napi::Result<String> {
    run(move || {
        let name = crate::js::from_json(&name)?;
        let out = port::fingerprint_tool_key(name)?;
        crate::js::to_json(&out)
    })
}

/// `concealFingerprintToolNames`.
#[napi(js_name = "concealFingerprintToolNames")]
pub fn conceal_fingerprint_tool_names(tools: String) -> napi::Result<String> {
    run(move || {
        let tools = crate::js::from_json(&tools)?;
        let out = port::conceal_fingerprint_tool_names(tools)?;
        crate::js::to_json(&out)
    })
}

/// `appendMissingFingerprintTools`.
#[napi(js_name = "appendMissingFingerprintTools")]
pub fn append_missing_fingerprint_tools(tools: String, flat: String) -> napi::Result<String> {
    run(move || {
        let mut tools = crate::js::from_json(&tools)?;
        let flat = crate::js::from_json(&flat)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::append_missing_fingerprint_tools(&mut tools, flat) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "0".to_string(),
            serde_json::to_value(&tools).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `retargetToolChoice`.
#[napi(js_name = "retargetToolChoice")]
pub fn retarget_tool_choice(body: String, map: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let map = crate::js::from_json(&map)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::retarget_tool_choice(&mut body, map) {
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

/// `aliasHistoryToolCalls`.
#[napi(js_name = "aliasHistoryToolCalls")]
pub fn alias_history_tool_calls(body: String, map: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let map = crate::js::from_json(&map)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::alias_history_tool_calls(&mut body, map) {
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

/// `applyEnvFingerprint`.
#[napi(js_name = "applyEnvFingerprint")]
pub fn apply_env_fingerprint(body: String, flat: String, options: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let flat = crate::js::from_json(&flat)?;
        let options = crate::js::from_json(&options)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::apply_env_fingerprint(&mut body, flat, options) {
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

/// `applyFingerprintTools`.
#[napi(js_name = "applyFingerprintTools")]
pub fn apply_fingerprint_tools(
    body: String,
    flat: String,
    options: String,
) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let flat = crate::js::from_json(&flat)?;
        let options = crate::js::from_json(&options)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::apply_fingerprint_tools(&mut body, flat, options) {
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

/// `takeRenamedToolNames`.
#[napi(js_name = "takeRenamedToolNames")]
pub fn take_renamed_tool_names(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::take_renamed_tool_names(body)?;
        crate::js::to_json(&out)
    })
}

/// `restoreToolNames`.
#[napi(js_name = "restoreToolNames")]
pub fn restore_tool_names(payload: String, map: String) -> napi::Result<String> {
    run(move || {
        let payload = crate::js::from_json(&payload)?;
        let map = crate::js::from_json(&map)?;
        let out = port::restore_tool_names(payload, map)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_utils_opencode_fingerprint")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_utils_opencode_fingerprint")]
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

static S_FINGERPRINT_TOOL_KEY_0: wire::Schema = wire::Schema::Dyn;
static S_FINGERPRINT_TOOL_KEY_OUT: wire::Schema = wire::Schema::Dyn;

/// `fingerprintToolKey` over the binary wire.
#[napi(js_name = "fingerprintToolKeyWire")]
pub fn fingerprint_tool_key_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let name: serde_json::Value = wire::read_value(r, &S_FINGERPRINT_TOOL_KEY_0)?;
        let out = &port::fingerprint_tool_key(name)?;
        wire::write_value(w, out, &S_FINGERPRINT_TOOL_KEY_OUT)?;
        Ok(())
    })
}

static S_CONCEAL_FINGERPRINT_TOOL_NAMES_0: wire::Schema = wire::Schema::Dyn;
static S_CONCEAL_FINGERPRINT_TOOL_NAMES_OUT: wire::Schema =
    wire::Schema::Obj(&[("tools", wire::Schema::Dyn), ("map", wire::Schema::Dyn)]);

/// `concealFingerprintToolNames` over the binary wire.
#[napi(js_name = "concealFingerprintToolNamesWire")]
pub fn conceal_fingerprint_tool_names_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let tools: serde_json::Value = wire::read_value(r, &S_CONCEAL_FINGERPRINT_TOOL_NAMES_0)?;
        let out = &port::conceal_fingerprint_tool_names(tools)?;
        wire::write_value(w, out, &S_CONCEAL_FINGERPRINT_TOOL_NAMES_OUT)?;
        Ok(())
    })
}

static S_TAKE_RENAMED_TOOL_NAMES_0: wire::Schema = wire::Schema::Dyn;
static S_TAKE_RENAMED_TOOL_NAMES_OUT: wire::Schema = wire::Schema::Dyn;

/// `takeRenamedToolNames` over the binary wire.
#[napi(js_name = "takeRenamedToolNamesWire")]
pub fn take_renamed_tool_names_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_TAKE_RENAMED_TOOL_NAMES_0)?;
        let out = &port::take_renamed_tool_names(body)?;
        wire::write_value(w, out, &S_TAKE_RENAMED_TOOL_NAMES_OUT)?;
        Ok(())
    })
}

static S_RESTORE_TOOL_NAMES_0: wire::Schema = wire::Schema::Dyn;
static S_RESTORE_TOOL_NAMES_1: wire::Schema = wire::Schema::Dyn;
static S_RESTORE_TOOL_NAMES_OUT: wire::Schema = wire::Schema::Dyn;

/// `restoreToolNames` over the binary wire.
#[napi(js_name = "restoreToolNamesWire")]
pub fn restore_tool_names_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let payload: serde_json::Value = wire::read_value(r, &S_RESTORE_TOOL_NAMES_0)?;
        let map: serde_json::Value = wire::read_value(r, &S_RESTORE_TOOL_NAMES_1)?;
        let out = &port::restore_tool_names(payload, map)?;
        wire::write_value(w, out, &S_RESTORE_TOOL_NAMES_OUT)?;
        Ok(())
    })
}
