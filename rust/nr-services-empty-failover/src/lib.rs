//! JS bindings for `open-sse/services/emptyFailover.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `deltaHasClientContent`.
#[napi(js_name = "deltaHasClientContent")]
pub fn delta_has_client_content(delta: String) -> napi::Result<String> {
    run(move || {
        let delta = crate::js::from_json(&delta)?;
        let out = port::delta_has_client_content(delta)?;
        crate::js::to_json(&out)
    })
}

/// `inspectSSELine`.
#[napi(js_name = "inspectSSELine")]
pub fn inspect_sse_line(line: String) -> napi::Result<String> {
    run(move || {
        let line = crate::js::from_json(&line)?;
        let out = port::inspect_sse_line(line)?;
        crate::js::to_json(&out)
    })
}

/// `scanSSEBuffer`.
#[napi(js_name = "scanSSEBuffer")]
pub fn scan_sse_buffer(text: String, state: String) -> napi::Result<String> {
    run(move || {
        let text = crate::js::from_json(&text)?;
        let mut state = crate::js::from_json(&state)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::scan_sse_buffer(text, &mut state) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "1".to_string(),
            match &state {
                Some(v) => serde_json::to_value(&(*v)).map_err(|e| e.to_string())?,
                None => crate::js::undefined(),
            },
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `isNoRetryFinish`.
#[napi(js_name = "isNoRetryFinish")]
pub fn is_no_retry_finish(finish_reason: String) -> napi::Result<String> {
    run(move || {
        let finish_reason = crate::js::from_json(&finish_reason)?;
        let out = port::is_no_retry_finish(finish_reason)?;
        crate::js::to_json(&out)
    })
}

/// `peekStreamForContent`.
#[napi(js_name = "peekStreamForContent")]
pub async fn peek_stream_for_content(body: String, arg1: String) -> napi::Result<String> {
    run_async(async move {
        let body = crate::js::from_json(&body)?;
        let arg1 = crate::js::from_json(&arg1)?;
        let out = port::peek_stream_for_content(body, arg1).await?;
        crate::js::to_json(&out)
    })
    .await
}

/// `reconstructStream`.
#[napi(js_name = "reconstructStream")]
pub fn reconstruct_stream(
    head: String,
    reader: String,
    pending_read: String,
) -> napi::Result<String> {
    run(move || {
        let head = crate::js::from_json(&head)?;
        let reader = crate::js::from_json(&reader)?;
        let pending_read = crate::js::from_json(&pending_read)?;
        let out = port::reconstruct_stream(head, reader, pending_read)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_services_empty_failover")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_services_empty_failover")]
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

static S_DELTA_HAS_CLIENT_CONTENT_0: wire::Schema = wire::Schema::Dyn;
static S_DELTA_HAS_CLIENT_CONTENT_OUT: wire::Schema = wire::Schema::Dyn;

/// `deltaHasClientContent` over the binary wire.
#[napi(js_name = "deltaHasClientContentWire")]
pub fn delta_has_client_content_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let delta: serde_json::Value = wire::read_value(r, &S_DELTA_HAS_CLIENT_CONTENT_0)?;
        let out = &port::delta_has_client_content(delta)?;
        wire::write_value(w, out, &S_DELTA_HAS_CLIENT_CONTENT_OUT)?;
        Ok(())
    })
}

static S_INSPECT_SSE_LINE_0: wire::Schema = wire::Schema::Dyn;
static S_INSPECT_SSE_LINE_OUT: wire::Schema = wire::Schema::Dyn;

/// `inspectSSELine` over the binary wire.
#[napi(js_name = "inspectSSELineWire")]
pub fn inspect_sse_line_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let line: serde_json::Value = wire::read_value(r, &S_INSPECT_SSE_LINE_0)?;
        let out = &port::inspect_sse_line(line)?;
        wire::write_value(w, out, &S_INSPECT_SSE_LINE_OUT)?;
        Ok(())
    })
}

static S_IS_NO_RETRY_FINISH_0: wire::Schema = wire::Schema::Dyn;
static S_IS_NO_RETRY_FINISH_OUT: wire::Schema = wire::Schema::Dyn;

/// `isNoRetryFinish` over the binary wire.
#[napi(js_name = "isNoRetryFinishWire")]
pub fn is_no_retry_finish_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let finish_reason: serde_json::Value = wire::read_value(r, &S_IS_NO_RETRY_FINISH_0)?;
        let out = &port::is_no_retry_finish(finish_reason)?;
        wire::write_value(w, out, &S_IS_NO_RETRY_FINISH_OUT)?;
        Ok(())
    })
}

static S_RECONSTRUCT_STREAM_0: wire::Schema = wire::Schema::Dyn;
static S_RECONSTRUCT_STREAM_1: wire::Schema = wire::Schema::Dyn;
static S_RECONSTRUCT_STREAM_OUT: wire::Schema = wire::Schema::Dyn;

/// `reconstructStream` over the binary wire.
#[napi(js_name = "reconstructStreamWire")]
pub fn reconstruct_stream_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let head: serde_json::Value = wire::read_value(r, &S_RECONSTRUCT_STREAM_0)?;
        let reader: serde_json::Value = wire::read_value(r, &S_RECONSTRUCT_STREAM_1)?;
        let pending_read: Option<serde_json::Value> = wire::read_dyn_opt(r)?;
        let out = &port::reconstruct_stream(head, reader, pending_read)?;
        wire::write_value(w, out, &S_RECONSTRUCT_STREAM_OUT)?;
        Ok(())
    })
}
