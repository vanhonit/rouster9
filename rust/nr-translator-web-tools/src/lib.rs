//! JS bindings for `open-sse/translator/webTools.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `getToolNonce`.
#[napi(js_name = "getToolNonce")]
pub fn get_tool_nonce(tools: String) -> napi::Result<String> {
    run(move || {
        let tools = crate::js::from_json(&tools)?;
        let out = port::get_tool_nonce(tools)?;
        crate::js::to_json(&out)
    })
}

/// `getRequestedToolNames`.
#[napi(js_name = "getRequestedToolNames")]
pub fn get_requested_tool_names(tools: String) -> napi::Result<String> {
    run(move || {
        let tools = crate::js::from_json(&tools)?;
        let out = port::get_requested_tool_names(tools)?;
        crate::js::to_json(&out)
    })
}

/// `resolveRequestedToolName`.
#[napi(js_name = "resolveRequestedToolName")]
pub fn resolve_requested_tool_name(
    emitted: String,
    requested_tools: String,
) -> napi::Result<String> {
    run(move || {
        let emitted = crate::js::from_json(&emitted)?;
        let requested_tools = crate::js::from_json(&requested_tools)?;
        let out = port::resolve_requested_tool_name(emitted, requested_tools)?;
        crate::js::to_json(&out)
    })
}

/// `parseLooseJsonObject`.
#[napi(js_name = "parseLooseJsonObject")]
pub fn parse_loose_json_object(raw: String) -> napi::Result<String> {
    run(move || {
        let raw = crate::js::from_json(&raw)?;
        let out = port::parse_loose_json_object(raw)?;
        crate::js::to_json(&out)
    })
}

/// `stripRanges`.
#[napi(js_name = "stripRanges")]
pub fn strip_ranges(text: String, ranges: String) -> napi::Result<String> {
    run(move || {
        let text = crate::js::from_json(&text)?;
        let ranges = crate::js::from_json(&ranges)?;
        let out = port::strip_ranges(text, ranges)?;
        crate::js::to_json(&out)
    })
}

/// `toArgumentsString`.
#[napi(js_name = "toArgumentsString")]
pub fn to_arguments_string(value: String) -> napi::Result<String> {
    run(move || {
        let value = crate::js::from_json(&value)?;
        let out = port::to_arguments_string(value)?;
        crate::js::to_json(&out)
    })
}

/// `serializeToolsToPrompt`.
#[napi(js_name = "serializeToolsToPrompt")]
pub fn serialize_tools_to_prompt(tools: String) -> napi::Result<String> {
    run(move || {
        let tools = crate::js::from_json(&tools)?;
        let out = port::serialize_tools_to_prompt(tools)?;
        crate::js::to_json(&out)
    })
}

/// `parseToolCallsFromText`.
#[napi(js_name = "parseToolCallsFromText")]
pub fn parse_tool_calls_from_text(
    text: String,
    id_seed: Option<String>,
    requested_tools: String,
) -> napi::Result<String> {
    run(move || {
        let text = crate::js::from_json(&text)?;
        let requested_tools = crate::js::from_json(&requested_tools)?;
        let out = port::parse_tool_calls_from_text(text, id_seed, requested_tools)?;
        crate::js::to_json(&out)
    })
}

/// `prepareToolMessages`.
#[napi(js_name = "prepareToolMessages")]
pub fn prepare_tool_messages(body_obj: String, messages: String) -> napi::Result<String> {
    run(move || {
        let body_obj = crate::js::from_json(&body_obj)?;
        let messages = crate::js::from_json(&messages)?;
        let out = port::prepare_tool_messages(body_obj, messages)?;
        crate::js::to_json(&out)
    })
}

/// `buildToolAwareResult`.
#[napi(js_name = "buildToolAwareResult")]
pub fn build_tool_aware_result(
    raw_content: String,
    requested_tools: String,
    id_seed: Option<String>,
) -> napi::Result<String> {
    run(move || {
        let raw_content = crate::js::from_json(&raw_content)?;
        let requested_tools = crate::js::from_json(&requested_tools)?;
        let out = port::build_tool_aware_result(raw_content, requested_tools, id_seed)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_translator_web_tools")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_translator_web_tools")]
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

static S_GET_TOOL_NONCE_0: wire::Schema = wire::Schema::Dyn;
static S_GET_TOOL_NONCE_OUT: wire::Schema = wire::Schema::Dyn;

/// `getToolNonce` over the binary wire.
#[napi(js_name = "getToolNonceWire")]
pub fn get_tool_nonce_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let tools: serde_json::Value = wire::read_value(r, &S_GET_TOOL_NONCE_0)?;
        let out = &port::get_tool_nonce(tools)?;
        wire::write_value(w, out, &S_GET_TOOL_NONCE_OUT)?;
        Ok(())
    })
}

static S_GET_REQUESTED_TOOL_NAMES_0: wire::Schema = wire::Schema::Dyn;
static S_GET_REQUESTED_TOOL_NAMES_OUT: wire::Schema = wire::Schema::Dyn;

/// `getRequestedToolNames` over the binary wire.
#[napi(js_name = "getRequestedToolNamesWire")]
pub fn get_requested_tool_names_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let tools: serde_json::Value = wire::read_value(r, &S_GET_REQUESTED_TOOL_NAMES_0)?;
        let out = &port::get_requested_tool_names(tools)?;
        wire::write_value(w, out, &S_GET_REQUESTED_TOOL_NAMES_OUT)?;
        Ok(())
    })
}

static S_RESOLVE_REQUESTED_TOOL_NAME_0: wire::Schema = wire::Schema::Dyn;
static S_RESOLVE_REQUESTED_TOOL_NAME_1: wire::Schema = wire::Schema::Dyn;
static S_RESOLVE_REQUESTED_TOOL_NAME_OUT: wire::Schema = wire::Schema::Dyn;

/// `resolveRequestedToolName` over the binary wire.
#[napi(js_name = "resolveRequestedToolNameWire")]
pub fn resolve_requested_tool_name_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let emitted: serde_json::Value = wire::read_value(r, &S_RESOLVE_REQUESTED_TOOL_NAME_0)?;
        let requested_tools: serde_json::Value =
            wire::read_value(r, &S_RESOLVE_REQUESTED_TOOL_NAME_1)?;
        let out = &port::resolve_requested_tool_name(emitted, requested_tools)?;
        wire::write_value(w, out, &S_RESOLVE_REQUESTED_TOOL_NAME_OUT)?;
        Ok(())
    })
}

static S_PARSE_LOOSE_JSON_OBJECT_0: wire::Schema = wire::Schema::Dyn;
static S_PARSE_LOOSE_JSON_OBJECT_OUT: wire::Schema = wire::Schema::Dyn;

/// `parseLooseJsonObject` over the binary wire.
#[napi(js_name = "parseLooseJsonObjectWire")]
pub fn parse_loose_json_object_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let raw: serde_json::Value = wire::read_value(r, &S_PARSE_LOOSE_JSON_OBJECT_0)?;
        let out = &port::parse_loose_json_object(raw)?;
        wire::write_value(w, out, &S_PARSE_LOOSE_JSON_OBJECT_OUT)?;
        Ok(())
    })
}

static S_STRIP_RANGES_0: wire::Schema = wire::Schema::Dyn;
static S_STRIP_RANGES_1: wire::Schema = wire::Schema::Dyn;
static S_STRIP_RANGES_OUT: wire::Schema = wire::Schema::Dyn;

/// `stripRanges` over the binary wire.
#[napi(js_name = "stripRangesWire")]
pub fn strip_ranges_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let text: serde_json::Value = wire::read_value(r, &S_STRIP_RANGES_0)?;
        let ranges: serde_json::Value = wire::read_value(r, &S_STRIP_RANGES_1)?;
        let out = &port::strip_ranges(text, ranges)?;
        wire::write_value(w, out, &S_STRIP_RANGES_OUT)?;
        Ok(())
    })
}

static S_TO_ARGUMENTS_STRING_0: wire::Schema = wire::Schema::Dyn;
static S_TO_ARGUMENTS_STRING_OUT: wire::Schema = wire::Schema::Dyn;

/// `toArgumentsString` over the binary wire.
#[napi(js_name = "toArgumentsStringWire")]
pub fn to_arguments_string_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let value: serde_json::Value = wire::read_value(r, &S_TO_ARGUMENTS_STRING_0)?;
        let out = &port::to_arguments_string(value)?;
        wire::write_value(w, out, &S_TO_ARGUMENTS_STRING_OUT)?;
        Ok(())
    })
}

static S_SERIALIZE_TOOLS_TO_PROMPT_0: wire::Schema = wire::Schema::Dyn;
static S_SERIALIZE_TOOLS_TO_PROMPT_OUT: wire::Schema = wire::Schema::Dyn;

/// `serializeToolsToPrompt` over the binary wire.
#[napi(js_name = "serializeToolsToPromptWire")]
pub fn serialize_tools_to_prompt_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let tools: serde_json::Value = wire::read_value(r, &S_SERIALIZE_TOOLS_TO_PROMPT_0)?;
        let out = &port::serialize_tools_to_prompt(tools)?;
        wire::write_value(w, out, &S_SERIALIZE_TOOLS_TO_PROMPT_OUT)?;
        Ok(())
    })
}

static S_PARSE_TOOL_CALLS_FROM_TEXT_0: wire::Schema = wire::Schema::Dyn;
static S_PARSE_TOOL_CALLS_FROM_TEXT_2: wire::Schema = wire::Schema::Dyn;
static S_PARSE_TOOL_CALLS_FROM_TEXT_OUT: wire::Schema = wire::Schema::Dyn;

/// `parseToolCallsFromText` over the binary wire.
#[napi(js_name = "parseToolCallsFromTextWire")]
pub fn parse_tool_calls_from_text_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let text: serde_json::Value = wire::read_value(r, &S_PARSE_TOOL_CALLS_FROM_TEXT_0)?;
        let id_seed: Option<String> = r.opt_js(|r| r.string16())?;
        let requested_tools: serde_json::Value =
            wire::read_value(r, &S_PARSE_TOOL_CALLS_FROM_TEXT_2)?;
        let out = &port::parse_tool_calls_from_text(text, id_seed, requested_tools)?;
        wire::write_value(w, out, &S_PARSE_TOOL_CALLS_FROM_TEXT_OUT)?;
        Ok(())
    })
}

static S_PREPARE_TOOL_MESSAGES_0: wire::Schema = wire::Schema::Dyn;
static S_PREPARE_TOOL_MESSAGES_1: wire::Schema = wire::Schema::Dyn;
static S_PREPARE_TOOL_MESSAGES_OUT: wire::Schema = wire::Schema::Dyn;

/// `prepareToolMessages` over the binary wire.
#[napi(js_name = "prepareToolMessagesWire")]
pub fn prepare_tool_messages_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body_obj: serde_json::Value = wire::read_value(r, &S_PREPARE_TOOL_MESSAGES_0)?;
        let messages: serde_json::Value = wire::read_value(r, &S_PREPARE_TOOL_MESSAGES_1)?;
        let out = &port::prepare_tool_messages(body_obj, messages)?;
        wire::write_value(w, out, &S_PREPARE_TOOL_MESSAGES_OUT)?;
        Ok(())
    })
}

static S_BUILD_TOOL_AWARE_RESULT_0: wire::Schema = wire::Schema::Dyn;
static S_BUILD_TOOL_AWARE_RESULT_1: wire::Schema = wire::Schema::Dyn;
static S_BUILD_TOOL_AWARE_RESULT_OUT: wire::Schema = wire::Schema::Dyn;

/// `buildToolAwareResult` over the binary wire.
#[napi(js_name = "buildToolAwareResultWire")]
pub fn build_tool_aware_result_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let raw_content: serde_json::Value = wire::read_value(r, &S_BUILD_TOOL_AWARE_RESULT_0)?;
        let requested_tools: serde_json::Value = wire::read_value(r, &S_BUILD_TOOL_AWARE_RESULT_1)?;
        let id_seed: Option<String> = r.opt_js(|r| r.string16())?;
        let out = &port::build_tool_aware_result(raw_content, requested_tools, id_seed)?;
        wire::write_value(w, out, &S_BUILD_TOOL_AWARE_RESULT_OUT)?;
        Ok(())
    })
}
