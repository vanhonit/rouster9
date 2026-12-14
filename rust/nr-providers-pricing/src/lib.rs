//! JS bindings for `open-sse/providers/pricing.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `isFreeModel`.
#[napi(js_name = "isFreeModel")]
pub fn is_free_model(model: String) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let out = port::is_free_model(model)?;
        crate::js::to_json(&out)
    })
}

/// `matchPattern`.
#[napi(js_name = "matchPattern")]
pub fn match_pattern(pattern: String, model: String) -> napi::Result<String> {
    run(move || {
        let pattern = crate::js::from_json(&pattern)?;
        let model = crate::js::from_json(&model)?;
        let out = port::match_pattern(pattern, model)?;
        crate::js::to_json(&out)
    })
}

/// `getPricingForModel`.
#[napi(js_name = "getPricingForModel")]
pub fn get_pricing_for_model(provider: String, model: String) -> napi::Result<String> {
    run(move || {
        let out = port::get_pricing_for_model(provider, model)?;
        crate::js::to_json(&out)
    })
}

/// `getDefaultPricing`.
#[napi(js_name = "getDefaultPricing")]
pub fn get_default_pricing() -> napi::Result<String> {
    run(move || {
        let out = port::get_default_pricing()?;
        crate::js::to_json(&out)
    })
}

/// `formatCost`.
#[napi(js_name = "formatCost")]
pub fn format_cost(cost: f64) -> napi::Result<String> {
    run(move || {
        let out = port::format_cost(cost)?;
        Ok(out)
    })
}

/// `calculateCostFromTokens`.
#[napi(js_name = "calculateCostFromTokens")]
pub fn calculate_cost_from_tokens(tokens: String, pricing: String) -> napi::Result<f64> {
    run(move || {
        let tokens = crate::js::from_json(&tokens)?;
        let pricing = crate::js::from_json(&pricing)?;
        let out = port::calculate_cost_from_tokens(tokens, pricing)?;
        Ok(out)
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
#[napi(js_name = "rustAnythingWireInit_nr_providers_pricing")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_providers_pricing")]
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

static S_IS_FREE_MODEL_0: wire::Schema = wire::Schema::Dyn;
static S_IS_FREE_MODEL_OUT: wire::Schema = wire::Schema::Dyn;

/// `isFreeModel` over the binary wire.
#[napi(js_name = "isFreeModelWire")]
pub fn is_free_model_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model: serde_json::Value = wire::read_value(r, &S_IS_FREE_MODEL_0)?;
        let out = &port::is_free_model(model)?;
        wire::write_value(w, out, &S_IS_FREE_MODEL_OUT)?;
        Ok(())
    })
}

static S_MATCH_PATTERN_0: wire::Schema = wire::Schema::Dyn;
static S_MATCH_PATTERN_1: wire::Schema = wire::Schema::Dyn;
static S_MATCH_PATTERN_OUT: wire::Schema = wire::Schema::Dyn;

/// `matchPattern` over the binary wire.
#[napi(js_name = "matchPatternWire")]
pub fn match_pattern_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let pattern: serde_json::Value = wire::read_value(r, &S_MATCH_PATTERN_0)?;
        let model: serde_json::Value = wire::read_value(r, &S_MATCH_PATTERN_1)?;
        let out = &port::match_pattern(pattern, model)?;
        wire::write_value(w, out, &S_MATCH_PATTERN_OUT)?;
        Ok(())
    })
}

/// `getPricingForModel` over the binary wire.
#[napi(js_name = "getPricingForModelWire")]
pub fn get_pricing_for_model_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: String = r.string16()?;
        let model: String = r.string16()?;
        let out = &port::get_pricing_for_model(provider, model)?;
        wire::write_dyn(w, &serde_json::to_value(out).map_err(|e| e.to_string())?);
        Ok(())
    })
}

static S_GET_DEFAULT_PRICING_OUT: wire::Schema = wire::Schema::Dyn;

/// `getDefaultPricing` over the binary wire.
#[napi(js_name = "getDefaultPricingWire")]
pub fn get_default_pricing_wire() -> napi::Result<f64> {
    wire_io(|_r, w| {
        let out = &port::get_default_pricing()?;
        wire::write_value(w, out, &S_GET_DEFAULT_PRICING_OUT)?;
        Ok(())
    })
}

/// `formatCost` over the binary wire.
#[napi(js_name = "formatCostWire")]
pub fn format_cost_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let cost: f64 = r.f64()?;
        let out = &port::format_cost(cost)?;
        w.string16(out);
        Ok(())
    })
}

static S_CALCULATE_COST_FROM_TOKENS_0: wire::Schema = wire::Schema::Dyn;
static S_CALCULATE_COST_FROM_TOKENS_1: wire::Schema = wire::Schema::Dyn;

/// `calculateCostFromTokens` over the binary wire.
#[napi(js_name = "calculateCostFromTokensWire")]
pub fn calculate_cost_from_tokens_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let tokens: serde_json::Value = wire::read_value(r, &S_CALCULATE_COST_FROM_TOKENS_0)?;
        let pricing: serde_json::Value = wire::read_value(r, &S_CALCULATE_COST_FROM_TOKENS_1)?;
        let out = &port::calculate_cost_from_tokens(tokens, pricing)?;
        w.f64(*out);
        Ok(())
    })
}
