//! JS bindings for `open-sse/translator/concerns/toolCall.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `fallbackToolCallId`.
#[napi(js_name = "fallbackToolCallId")]
pub fn fallback_tool_call_id(index: String) -> napi::Result<String> {
    run(move || {
        let index = crate::js::from_json(&index)?;
        let out = port::fallback_tool_call_id(index)?;
        crate::js::to_json(&out)
    })
}

/// `generateToolCallId`.
#[napi(js_name = "generateToolCallId")]
pub fn generate_tool_call_id(
    msg_index: Option<f64>,
    tc_index: Option<f64>,
    tool_name: Option<String>,
) -> napi::Result<String> {
    run(move || {
        let out = port::generate_tool_call_id(msg_index, tc_index, tool_name)?;
        crate::js::to_json(&out)
    })
}

/// `ensureToolCallIds`.
#[napi(js_name = "ensureToolCallIds")]
pub fn ensure_tool_call_ids(body: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::ensure_tool_call_ids(&mut body) {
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

/// `getToolCallIds`.
#[napi(js_name = "getToolCallIds")]
pub fn get_tool_call_ids(msg: String) -> napi::Result<String> {
    run(move || {
        let msg = crate::js::from_json(&msg)?;
        let out = port::get_tool_call_ids(msg)?;
        crate::js::to_json(&out)
    })
}

/// `hasToolResults`.
#[napi(js_name = "hasToolResults")]
pub fn has_tool_results(msg: String, tool_call_ids: String) -> napi::Result<String> {
    run(move || {
        let msg = crate::js::from_json(&msg)?;
        let tool_call_ids = crate::js::from_json(&tool_call_ids)?;
        let out = port::has_tool_results(msg, tool_call_ids)?;
        crate::js::to_json(&out)
    })
}

/// `fixMissingToolResponses`.
#[napi(js_name = "fixMissingToolResponses")]
pub fn fix_missing_tool_responses(body: String) -> napi::Result<String> {
    run(move || {
        let mut body = crate::js::from_json(&body)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::fix_missing_tool_responses(&mut body) {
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

/// `defaultClaudeToolType`.
#[napi(js_name = "defaultClaudeToolType")]
pub fn default_claude_tool_type(tools: String) -> napi::Result<String> {
    run(move || {
        let tools = crate::js::from_json(&tools)?;
        let out = port::default_claude_tool_type(tools)?;
        crate::js::to_json(&out)
    })
}

/// `shouldDefaultClaudeToolType`.
#[napi(js_name = "shouldDefaultClaudeToolType")]
pub fn should_default_claude_tool_type(
    provider: String,
    final_format: String,
    tools: String,
    providers: String,
) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let final_format = crate::js::from_json(&final_format)?;
        let tools = crate::js::from_json(&tools)?;
        let providers = crate::js::from_json(&providers)?;
        let out = port::should_default_claude_tool_type(provider, final_format, tools, providers)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_concerns_tool_call")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_concerns_tool_call")]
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

static S_FALLBACK_TOOL_CALL_ID_0: wire::Schema = wire::Schema::Dyn;
static S_FALLBACK_TOOL_CALL_ID_OUT: wire::Schema = wire::Schema::Dyn;

/// `fallbackToolCallId` over the binary wire.
#[napi(js_name = "fallbackToolCallIdWire")]
pub fn fallback_tool_call_id_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let index: serde_json::Value = wire::read_value(r, &S_FALLBACK_TOOL_CALL_ID_0)?;
        let out = &port::fallback_tool_call_id(index)?;
        wire::write_value(w, out, &S_FALLBACK_TOOL_CALL_ID_OUT)?;
        Ok(())
    })
}

static S_GENERATE_TOOL_CALL_ID_OUT: wire::Schema = wire::Schema::Dyn;

/// `generateToolCallId` over the binary wire.
#[napi(js_name = "generateToolCallIdWire")]
pub fn generate_tool_call_id_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let msg_index: Option<f64> = r.opt_js(|r| r.f64())?;
        let tc_index: Option<f64> = r.opt_js(|r| r.f64())?;
        let tool_name: Option<String> = r.opt_js(|r| r.string16())?;
        let out = &port::generate_tool_call_id(msg_index, tc_index, tool_name)?;
        wire::write_value(w, out, &S_GENERATE_TOOL_CALL_ID_OUT)?;
        Ok(())
    })
}

static S_GET_TOOL_CALL_IDS_0: wire::Schema = wire::Schema::Dyn;
static S_GET_TOOL_CALL_IDS_OUT: wire::Schema = wire::Schema::Dyn;

/// `getToolCallIds` over the binary wire.
#[napi(js_name = "getToolCallIdsWire")]
pub fn get_tool_call_ids_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let msg: serde_json::Value = wire::read_value(r, &S_GET_TOOL_CALL_IDS_0)?;
        let out = &port::get_tool_call_ids(msg)?;
        wire::write_value(w, out, &S_GET_TOOL_CALL_IDS_OUT)?;
        Ok(())
    })
}

static S_HAS_TOOL_RESULTS_0: wire::Schema = wire::Schema::Dyn;
static S_HAS_TOOL_RESULTS_1: wire::Schema = wire::Schema::Dyn;
static S_HAS_TOOL_RESULTS_OUT: wire::Schema = wire::Schema::Dyn;

/// `hasToolResults` over the binary wire.
#[napi(js_name = "hasToolResultsWire")]
pub fn has_tool_results_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let msg: serde_json::Value = wire::read_value(r, &S_HAS_TOOL_RESULTS_0)?;
        let tool_call_ids: serde_json::Value = wire::read_value(r, &S_HAS_TOOL_RESULTS_1)?;
        let out = &port::has_tool_results(msg, tool_call_ids)?;
        wire::write_value(w, out, &S_HAS_TOOL_RESULTS_OUT)?;
        Ok(())
    })
}

static S_DEFAULT_CLAUDE_TOOL_TYPE_0: wire::Schema = wire::Schema::Dyn;
static S_DEFAULT_CLAUDE_TOOL_TYPE_OUT: wire::Schema = wire::Schema::Dyn;

/// `defaultClaudeToolType` over the binary wire.
#[napi(js_name = "defaultClaudeToolTypeWire")]
pub fn default_claude_tool_type_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let tools: serde_json::Value = wire::read_value(r, &S_DEFAULT_CLAUDE_TOOL_TYPE_0)?;
        let out = &port::default_claude_tool_type(tools)?;
        wire::write_value(w, out, &S_DEFAULT_CLAUDE_TOOL_TYPE_OUT)?;
        Ok(())
    })
}

static S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_0: wire::Schema = wire::Schema::Dyn;
static S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_1: wire::Schema = wire::Schema::Dyn;
static S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_2: wire::Schema = wire::Schema::Dyn;
static S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_3: wire::Schema = wire::Schema::Dyn;
static S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_OUT: wire::Schema = wire::Schema::Dyn;

/// `shouldDefaultClaudeToolType` over the binary wire.
#[napi(js_name = "shouldDefaultClaudeToolTypeWire")]
pub fn should_default_claude_tool_type_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value =
            wire::read_value(r, &S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_0)?;
        let final_format: serde_json::Value =
            wire::read_value(r, &S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_1)?;
        let tools: serde_json::Value = wire::read_value(r, &S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_2)?;
        let providers: serde_json::Value =
            wire::read_value(r, &S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_3)?;
        let out = &port::should_default_claude_tool_type(provider, final_format, tools, providers)?;
        wire::write_value(w, out, &S_SHOULD_DEFAULT_CLAUDE_TOOL_TYPE_OUT)?;
        Ok(())
    })
}
