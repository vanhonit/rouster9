//! JS bindings for `open-sse/services/combo.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `reorderByCapabilities`.
#[napi(js_name = "reorderByCapabilities")]
pub fn reorder_by_capabilities(models: String, required: String) -> napi::Result<String> {
    run(move || {
        let models = crate::js::from_json(&models)?;
        let required = crate::js::from_json(&required)?;
        let out = port::reorder_by_capabilities(models, required)?;
        crate::js::to_json(&out)
    })
}

/// `detectRequiredCapabilities`.
#[napi(js_name = "detectRequiredCapabilities")]
pub fn detect_required_capabilities(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::detect_required_capabilities(body)?;
        crate::js::to_json(&out)
    })
}

/// `getRotatedModels`.
#[napi(js_name = "getRotatedModels")]
pub fn get_rotated_models(
    models: String,
    combo_name: String,
    strategy: String,
    sticky: String,
) -> napi::Result<String> {
    run(move || {
        let models = crate::js::from_json(&models)?;
        let combo_name = crate::js::from_json(&combo_name)?;
        let strategy = crate::js::from_json(&strategy)?;
        let sticky = crate::js::from_json(&sticky)?;
        let out = port::get_rotated_models(models, combo_name, strategy, sticky)?;
        crate::js::to_json(&out)
    })
}

/// `getComboModelsFromData`.
#[napi(js_name = "getComboModelsFromData")]
pub fn get_combo_models_from_data(model_str: String, combos_data: String) -> napi::Result<String> {
    run(move || {
        let model_str = crate::js::from_json(&model_str)?;
        let combos_data = crate::js::from_json(&combos_data)?;
        let out = port::get_combo_models_from_data(model_str, combos_data)?;
        crate::js::to_json(&out)
    })
}

/// `isZeroContentResponse`.
#[napi(js_name = "isZeroContentResponse")]
pub fn is_zero_content_response(data: String) -> napi::Result<String> {
    run(move || {
        let data = crate::js::from_json(&data)?;
        let out = port::is_zero_content_response(data)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_services_combo")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_services_combo")]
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

/// True when `v` holds a marker the dynamic wire cannot carry (`$map`, `$set`, `$date`,
/// `$buffer`, `$bytes`, `$bigint`, or an `$object` escape): the JSON path revives or escapes
/// those correctly, so such a call is handed to it (see `RA-PATCHED.md`, Limits).
fn carries_wire_marker(v: &serde_json::Value) -> bool {
    match v {
        serde_json::Value::Array(items) => items.iter().any(carries_wire_marker),
        serde_json::Value::Object(o) => {
            o.keys().any(|k| {
                matches!(
                    k.as_str(),
                    "$map" | "$set" | "$date" | "$buffer" | "$bytes" | "$bigint" | "$object"
                )
            }) || o.values().any(carries_wire_marker)
        }
        _ => false,
    }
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

static S_REORDER_BY_CAPABILITIES_0: wire::Schema = wire::Schema::Dyn;
static S_REORDER_BY_CAPABILITIES_1: wire::Schema = wire::Schema::Dyn;
static S_REORDER_BY_CAPABILITIES_OUT: wire::Schema = wire::Schema::Dyn;

/// `reorderByCapabilities` over the binary wire.
#[napi(js_name = "reorderByCapabilitiesWire")]
pub fn reorder_by_capabilities_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let models: serde_json::Value = wire::read_value(r, &S_REORDER_BY_CAPABILITIES_0)?;
        let required: serde_json::Value = wire::read_value(r, &S_REORDER_BY_CAPABILITIES_1)?;
        let out = &port::reorder_by_capabilities(models, required)?;
        wire::write_value(w, out, &S_REORDER_BY_CAPABILITIES_OUT)?;
        Ok(())
    })
}

static S_DETECT_REQUIRED_CAPABILITIES_0: wire::Schema = wire::Schema::Dyn;
static S_DETECT_REQUIRED_CAPABILITIES_OUT: wire::Schema = wire::Schema::Dyn;

/// `detectRequiredCapabilities` over the binary wire.
#[napi(js_name = "detectRequiredCapabilitiesWire")]
pub fn detect_required_capabilities_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_DETECT_REQUIRED_CAPABILITIES_0)?;
        let out = &port::detect_required_capabilities(body)?;
        if carries_wire_marker(out) {
            return Err(format!(
                "{}a Set marker, which the dynamic wire does not carry",
                wire::MISMATCH
            ));
        }
        wire::write_value(w, out, &S_DETECT_REQUIRED_CAPABILITIES_OUT)?;
        Ok(())
    })
}

static S_GET_ROTATED_MODELS_0: wire::Schema = wire::Schema::Dyn;
static S_GET_ROTATED_MODELS_1: wire::Schema = wire::Schema::Dyn;
static S_GET_ROTATED_MODELS_2: wire::Schema = wire::Schema::Dyn;
static S_GET_ROTATED_MODELS_3: wire::Schema = wire::Schema::Dyn;
static S_GET_ROTATED_MODELS_OUT: wire::Schema = wire::Schema::List(&wire::Schema::Str16);

/// `getRotatedModels` over the binary wire.
#[napi(js_name = "getRotatedModelsWire")]
pub fn get_rotated_models_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let models: serde_json::Value = wire::read_value(r, &S_GET_ROTATED_MODELS_0)?;
        let combo_name: serde_json::Value = wire::read_value(r, &S_GET_ROTATED_MODELS_1)?;
        let strategy: serde_json::Value = wire::read_value(r, &S_GET_ROTATED_MODELS_2)?;
        let sticky: serde_json::Value = wire::read_value(r, &S_GET_ROTATED_MODELS_3)?;
        let out = &port::get_rotated_models(models, combo_name, strategy, sticky)?;
        wire::write_value(w, out, &S_GET_ROTATED_MODELS_OUT)?;
        Ok(())
    })
}

static S_GET_COMBO_MODELS_FROM_DATA_0: wire::Schema = wire::Schema::Dyn;
static S_GET_COMBO_MODELS_FROM_DATA_1: wire::Schema = wire::Schema::Dyn;
static S_GET_COMBO_MODELS_FROM_DATA_OUT: wire::Schema =
    wire::Schema::OptJs(&wire::Schema::List(&wire::Schema::Str16));

/// `getComboModelsFromData` over the binary wire.
#[napi(js_name = "getComboModelsFromDataWire")]
pub fn get_combo_models_from_data_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model_str: serde_json::Value = wire::read_value(r, &S_GET_COMBO_MODELS_FROM_DATA_0)?;
        let combos_data: serde_json::Value = wire::read_value(r, &S_GET_COMBO_MODELS_FROM_DATA_1)?;
        let out = &port::get_combo_models_from_data(model_str, combos_data)?;
        wire::write_value(w, out, &S_GET_COMBO_MODELS_FROM_DATA_OUT)?;
        Ok(())
    })
}

static S_IS_ZERO_CONTENT_RESPONSE_0: wire::Schema = wire::Schema::Dyn;
static S_IS_ZERO_CONTENT_RESPONSE_OUT: wire::Schema = wire::Schema::Dyn;

/// `isZeroContentResponse` over the binary wire.
#[napi(js_name = "isZeroContentResponseWire")]
pub fn is_zero_content_response_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let data: serde_json::Value = wire::read_value(r, &S_IS_ZERO_CONTENT_RESPONSE_0)?;
        let out = &port::is_zero_content_response(data)?;
        wire::write_value(w, out, &S_IS_ZERO_CONTENT_RESPONSE_OUT)?;
        Ok(())
    })
}
