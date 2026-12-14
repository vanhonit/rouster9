//! JS bindings for `open-sse/services/capacityAdapter.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `getCapacityAdapterConfig`.
#[napi(js_name = "getCapacityAdapterConfig")]
pub fn get_capacity_adapter_config(cap: String, settings: String) -> napi::Result<String> {
    run(move || {
        let cap = crate::js::from_json(&cap)?;
        let settings = crate::js::from_json(&settings)?;
        let out = port::get_capacity_adapter_config(cap, settings)?;
        crate::js::to_json(&out)
    })
}

/// `getCapacityAdapterModels`.
#[napi(js_name = "getCapacityAdapterModels")]
pub fn get_capacity_adapter_models(settings: String) -> napi::Result<String> {
    run(move || {
        let settings = crate::js::from_json(&settings)?;
        let out = port::get_capacity_adapter_models(settings)?;
        crate::js::to_json(&out)
    })
}

/// `getCapacityAdapterStrategy`.
#[napi(js_name = "getCapacityAdapterStrategy")]
pub fn get_capacity_adapter_strategy(cap: String, settings: String) -> napi::Result<String> {
    run(move || {
        let cap = crate::js::from_json(&cap)?;
        let settings = crate::js::from_json(&settings)?;
        let out = port::get_capacity_adapter_strategy(cap, settings)?;
        crate::js::to_json(&out)
    })
}

/// `getActiveAdapterStrategy`.
#[napi(js_name = "getActiveAdapterStrategy")]
pub fn get_active_adapter_strategy(
    required_capabilities: String,
    settings: String,
) -> napi::Result<String> {
    run(move || {
        let required_capabilities = crate::js::from_json(&required_capabilities)?;
        let settings = crate::js::from_json(&settings)?;
        let out = port::get_active_adapter_strategy(required_capabilities, settings)?;
        crate::js::to_json(&out)
    })
}

/// `augmentModelsWithCapacityAdapter`.
#[napi(js_name = "augmentModelsWithCapacityAdapter")]
pub fn augment_models_with_capacity_adapter(
    models: String,
    required_capabilities: String,
    settings: String,
) -> napi::Result<String> {
    run(move || {
        let models = crate::js::from_json(&models)?;
        let required_capabilities = crate::js::from_json(&required_capabilities)?;
        let settings = crate::js::from_json(&settings)?;
        let out =
            port::augment_models_with_capacity_adapter(models, required_capabilities, settings)?;
        crate::js::to_json(&out)
    })
}

/// `stripHistoryForContext`.
#[napi(js_name = "stripHistoryForContext")]
pub fn strip_history_for_context(body: String, context_window: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let context_window = crate::js::from_json(&context_window)?;
        let out = port::strip_history_for_context(body, context_window)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_services_capacity_adapter")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_services_capacity_adapter")]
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

static S_GET_CAPACITY_ADAPTER_CONFIG_0: wire::Schema = wire::Schema::Dyn;
static S_GET_CAPACITY_ADAPTER_CONFIG_1: wire::Schema = wire::Schema::Dyn;
static S_GET_CAPACITY_ADAPTER_CONFIG_OUT: wire::Schema = wire::Schema::Dyn;

/// `getCapacityAdapterConfig` over the binary wire.
#[napi(js_name = "getCapacityAdapterConfigWire")]
pub fn get_capacity_adapter_config_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let cap: serde_json::Value = wire::read_value(r, &S_GET_CAPACITY_ADAPTER_CONFIG_0)?;
        let settings: serde_json::Value = wire::read_value(r, &S_GET_CAPACITY_ADAPTER_CONFIG_1)?;
        let out = &port::get_capacity_adapter_config(cap, settings)?;
        wire::write_value(w, out, &S_GET_CAPACITY_ADAPTER_CONFIG_OUT)?;
        Ok(())
    })
}

static S_GET_CAPACITY_ADAPTER_MODELS_0: wire::Schema = wire::Schema::Dyn;
static S_GET_CAPACITY_ADAPTER_MODELS_OUT: wire::Schema = wire::Schema::Dyn;

/// `getCapacityAdapterModels` over the binary wire.
#[napi(js_name = "getCapacityAdapterModelsWire")]
pub fn get_capacity_adapter_models_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let settings: serde_json::Value = wire::read_value(r, &S_GET_CAPACITY_ADAPTER_MODELS_0)?;
        let out = &port::get_capacity_adapter_models(settings)?;
        wire::write_value(w, out, &S_GET_CAPACITY_ADAPTER_MODELS_OUT)?;
        Ok(())
    })
}

static S_GET_CAPACITY_ADAPTER_STRATEGY_0: wire::Schema = wire::Schema::Dyn;
static S_GET_CAPACITY_ADAPTER_STRATEGY_1: wire::Schema = wire::Schema::Dyn;
static S_GET_CAPACITY_ADAPTER_STRATEGY_OUT: wire::Schema = wire::Schema::Dyn;

/// `getCapacityAdapterStrategy` over the binary wire.
#[napi(js_name = "getCapacityAdapterStrategyWire")]
pub fn get_capacity_adapter_strategy_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let cap: serde_json::Value = wire::read_value(r, &S_GET_CAPACITY_ADAPTER_STRATEGY_0)?;
        let settings: serde_json::Value = wire::read_value(r, &S_GET_CAPACITY_ADAPTER_STRATEGY_1)?;
        let out = &port::get_capacity_adapter_strategy(cap, settings)?;
        wire::write_value(w, out, &S_GET_CAPACITY_ADAPTER_STRATEGY_OUT)?;
        Ok(())
    })
}

static S_GET_ACTIVE_ADAPTER_STRATEGY_0: wire::Schema = wire::Schema::Dyn;
static S_GET_ACTIVE_ADAPTER_STRATEGY_1: wire::Schema = wire::Schema::Dyn;
static S_GET_ACTIVE_ADAPTER_STRATEGY_OUT: wire::Schema = wire::Schema::Dyn;

/// `getActiveAdapterStrategy` over the binary wire.
#[napi(js_name = "getActiveAdapterStrategyWire")]
pub fn get_active_adapter_strategy_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let required_capabilities: serde_json::Value =
            wire::read_value(r, &S_GET_ACTIVE_ADAPTER_STRATEGY_0)?;
        let settings: serde_json::Value = wire::read_value(r, &S_GET_ACTIVE_ADAPTER_STRATEGY_1)?;
        let out = &port::get_active_adapter_strategy(required_capabilities, settings)?;
        wire::write_value(w, out, &S_GET_ACTIVE_ADAPTER_STRATEGY_OUT)?;
        Ok(())
    })
}

static S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_0: wire::Schema = wire::Schema::Dyn;
static S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_1: wire::Schema = wire::Schema::Dyn;
static S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_2: wire::Schema = wire::Schema::Dyn;
static S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_OUT: wire::Schema = wire::Schema::Dyn;

/// `augmentModelsWithCapacityAdapter` over the binary wire.
#[napi(js_name = "augmentModelsWithCapacityAdapterWire")]
pub fn augment_models_with_capacity_adapter_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let models: serde_json::Value =
            wire::read_value(r, &S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_0)?;
        let required_capabilities: serde_json::Value =
            wire::read_value(r, &S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_1)?;
        let settings: serde_json::Value =
            wire::read_value(r, &S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_2)?;
        let out =
            &port::augment_models_with_capacity_adapter(models, required_capabilities, settings)?;
        wire::write_value(w, out, &S_AUGMENT_MODELS_WITH_CAPACITY_ADAPTER_OUT)?;
        Ok(())
    })
}

static S_STRIP_HISTORY_FOR_CONTEXT_0: wire::Schema = wire::Schema::Dyn;
static S_STRIP_HISTORY_FOR_CONTEXT_1: wire::Schema = wire::Schema::Dyn;
static S_STRIP_HISTORY_FOR_CONTEXT_OUT: wire::Schema = wire::Schema::Dyn;

/// `stripHistoryForContext` over the binary wire.
#[napi(js_name = "stripHistoryForContextWire")]
pub fn strip_history_for_context_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_STRIP_HISTORY_FOR_CONTEXT_0)?;
        let context_window: serde_json::Value =
            wire::read_value(r, &S_STRIP_HISTORY_FOR_CONTEXT_1)?;
        let out = &port::strip_history_for_context(body, context_window)?;
        wire::write_value(w, out, &S_STRIP_HISTORY_FOR_CONTEXT_OUT)?;
        Ok(())
    })
}
