//! JS bindings for `open-sse/utils/claudeCloaking.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `xxHash64`.
#[napi(js_name = "xxHash64")]
pub fn xx_hash64(buffer: String, seed: String) -> napi::Result<String> {
    run(move || {
        let buffer = crate::js::from_json(&buffer)?;
        let seed = crate::js::from_json(&seed)?;
        let out = port::xx_hash64(buffer, seed)?;
        if let Some(bigint) = out.get("$bigint").and_then(Value::as_str) {
            return Ok(format!(r#"{{"$bigint":"{bigint}"}}"#));
        }
        crate::js::to_json(&out)
    })
}

/// `findBillingText`.
#[napi(js_name = "findBillingText")]
pub fn find_billing_text(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::find_billing_text(body)?;
        crate::js::to_json(&out)
    })
}

/// `extractFirstUserMessageText`.
#[napi(js_name = "extractFirstUserMessageText")]
pub fn extract_first_user_message_text(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::extract_first_user_message_text(body)?;
        crate::js::to_json(&out)
    })
}

/// `computeBuildHash`.
#[napi(js_name = "computeBuildHash")]
pub fn compute_build_hash(message_text: String, version: String) -> napi::Result<String> {
    run(move || {
        let message_text = crate::js::from_json(&message_text)?;
        let version = crate::js::from_json(&version)?;
        let out = port::compute_build_hash(message_text, version)?;
        crate::js::to_json(&out)
    })
}

/// `computeCch`.
#[napi(js_name = "computeCch")]
pub fn compute_cch(body_string: String) -> napi::Result<String> {
    run(move || {
        let body_string = crate::js::from_json(&body_string)?;
        let out = port::compute_cch(body_string)?;
        crate::js::to_json(&out)
    })
}

/// `isOfficialAnthropicBase`.
#[napi(js_name = "isOfficialAnthropicBase")]
pub fn is_official_anthropic_base(base_url: String) -> napi::Result<String> {
    run(move || {
        let base_url = crate::js::from_json(&base_url)?;
        let out = port::is_official_anthropic_base(base_url)?;
        crate::js::to_json(&out)
    })
}

/// `extractClaudeSessionIdFromUserId`.
#[napi(js_name = "extractClaudeSessionIdFromUserId")]
pub fn extract_claude_session_id_from_user_id(user_id: String) -> napi::Result<String> {
    run(move || {
        let user_id = crate::js::from_json(&user_id)?;
        let out = port::extract_claude_session_id_from_user_id(user_id)?;
        crate::js::to_json(&out)
    })
}

/// `detectClaudeCodeRequest`.
#[napi(js_name = "detectClaudeCodeRequest")]
pub fn detect_claude_code_request(headers: String, body: String) -> napi::Result<String> {
    run(move || {
        let headers = crate::js::from_json(&headers)?;
        let body = crate::js::from_json(&body)?;
        let out = port::detect_claude_code_request(headers, body)?;
        crate::js::to_json(&out)
    })
}

/// `applyClaudeFingerprintHeaders`.
#[napi(js_name = "applyClaudeFingerprintHeaders")]
pub fn apply_claude_fingerprint_headers(
    headers: String,
    credentials: String,
    body: String,
) -> napi::Result<String> {
    run(move || {
        let mut headers = crate::js::from_json(&headers)?;
        let credentials = crate::js::from_json(&credentials)?;
        let body = crate::js::from_json(&body)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::apply_claude_fingerprint_headers(&mut headers, credentials, body) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "0".to_string(),
            serde_json::to_value(&headers).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `sanitizeClaudeRequestParams`.
#[napi(js_name = "sanitizeClaudeRequestParams")]
pub fn sanitize_claude_request_params(body: String, provider: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let provider = crate::js::from_json(&provider)?;
        let out = port::sanitize_claude_request_params(body, provider)?;
        crate::js::to_json(&out)
    })
}

/// `isUnifiedRateLimitRejection`.
#[napi(js_name = "isUnifiedRateLimitRejection")]
pub fn is_unified_rate_limit_rejection(headers: String) -> napi::Result<String> {
    run(move || {
        let headers = crate::js::from_json(&headers)?;
        let out = port::is_unified_rate_limit_rejection(headers)?;
        crate::js::to_json(&out)
    })
}

/// `parseClaudeResetMs`.
#[napi(js_name = "parseClaudeResetMs")]
pub fn parse_claude_reset_ms(headers: String) -> napi::Result<String> {
    run(move || {
        let headers = crate::js::from_json(&headers)?;
        let out = port::parse_claude_reset_ms(headers)?;
        crate::js::to_json(&out)
    })
}

/// `finalizeClaudeRequest`.
#[napi(js_name = "finalizeClaudeRequest")]
pub fn finalize_claude_request(
    body: String,
    provider: String,
    config_format: String,
    credentials: String,
) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let provider = crate::js::from_json(&provider)?;
        let config_format = crate::js::from_json(&config_format)?;
        let credentials = crate::js::from_json(&credentials)?;
        let out = port::finalize_claude_request(body, provider, config_format, credentials)?;
        crate::js::to_json(&out)
    })
}

/// `applyClaudeRequestHeaders`.
#[napi(js_name = "applyClaudeRequestHeaders")]
pub fn apply_claude_request_headers(
    headers: String,
    provider: String,
    model: String,
    body: String,
    credentials: String,
) -> napi::Result<String> {
    run(move || {
        let mut headers = crate::js::from_json(&headers)?;
        let provider = crate::js::from_json(&provider)?;
        let model = crate::js::from_json(&model)?;
        let body = crate::js::from_json(&body)?;
        let credentials = crate::js::from_json(&credentials)?;
        let (ret, error): (serde_json::Value, Option<String>) =
            match port::apply_claude_request_headers(
                &mut headers,
                provider,
                model,
                body,
                credentials,
            ) {
                Ok(out) => (serde_json::to_value(&out).map_err(|e| e.to_string())?, None),
                Err(e) => (crate::js::undefined(), Some(e)),
            };
        let mut after = serde_json::Map::new();
        after.insert(
            "0".to_string(),
            serde_json::to_value(&headers).map_err(|e| e.to_string())?,
        );
        crate::js::to_json(
            &serde_json::json!({ "ret": ret, "after": after, "error": error, "stdout": String::new() }),
        )
    })
}

/// `selectClaudeBeta`.
#[napi(js_name = "selectClaudeBeta")]
pub fn select_claude_beta(model: String, body: String, options: String) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let body = crate::js::from_json(&body)?;
        let options = crate::js::from_json(&options)?;
        let out = port::select_claude_beta(model, body, options)?;
        crate::js::to_json(&out)
    })
}

/// `needsClaudeIdentity`.
#[napi(js_name = "needsClaudeIdentity")]
pub fn needs_claude_identity(
    provider: String,
    config_format: String,
    credentials: String,
) -> napi::Result<String> {
    run(move || {
        let provider = crate::js::from_json(&provider)?;
        let config_format = crate::js::from_json(&config_format)?;
        let credentials = crate::js::from_json(&credentials)?;
        let out = port::needs_claude_identity(provider, config_format, credentials)?;
        crate::js::to_json(&out)
    })
}

/// `classifyClaudeError`.
#[napi(js_name = "classifyClaudeError")]
pub fn classify_claude_error(
    status: String,
    error_text_value: String,
    headers: String,
) -> napi::Result<String> {
    run(move || {
        let status = crate::js::from_json(&status)?;
        let error_text_value = crate::js::from_json(&error_text_value)?;
        let headers = crate::js::from_json(&headers)?;
        let out = port::classify_claude_error(status, error_text_value, headers)?;
        crate::js::to_json(&out)
    })
}

/// `ensureBillingHeader`.
#[napi(js_name = "ensureBillingHeader")]
pub fn ensure_billing_header(body: String, options: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let options = crate::js::from_json(&options)?;
        let out = port::ensure_billing_header(body, options)?;
        crate::js::to_json(&out)
    })
}

/// `stripBillingHeader`.
#[napi(js_name = "stripBillingHeader")]
pub fn strip_billing_header(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::strip_billing_header(body)?;
        crate::js::to_json(&out)
    })
}

/// `signClaudeBody`.
#[napi(js_name = "signClaudeBody")]
pub fn sign_claude_body(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::sign_claude_body(body)?;
        crate::js::to_json(&out)
    })
}

/// `ensureClaudeAccountIdentity`.
#[napi(js_name = "ensureClaudeAccountIdentity")]
pub async fn ensure_claude_account_identity(
    credentials: String,
    _proxy_options: String,
    _log: String,
) -> napi::Result<String> {
    run_async(async move {
        let credentials = crate::js::from_json(&credentials)?;
        let _proxy_options = crate::js::from_json(&_proxy_options)?;
        let _log = crate::js::from_json(&_log)?;
        let out = port::ensure_claude_account_identity(credentials, _proxy_options, _log).await?;
        crate::js::to_json(&out)
    })
    .await
}

/// `cloakClaudeTools`.
#[napi(js_name = "cloakClaudeTools")]
pub fn cloak_claude_tools(body: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let out = port::cloak_claude_tools(body)?;
        crate::js::to_json(&out)
    })
}

/// `decloakToolNames`.
#[napi(js_name = "decloakToolNames")]
pub fn decloak_tool_names(body: String, tool_name_map: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let tool_name_map = crate::js::from_json(&tool_name_map)?;
        let out = port::decloak_tool_names(body, tool_name_map)?;
        crate::js::to_json(&out)
    })
}

/// `decloakStreamChunk`.
#[napi(js_name = "decloakStreamChunk")]
pub fn decloak_stream_chunk(chunk: String, tool_name_map: String) -> napi::Result<String> {
    run(move || {
        let chunk = crate::js::from_json(&chunk)?;
        let tool_name_map = crate::js::from_json(&tool_name_map)?;
        let out = port::decloak_stream_chunk(chunk, tool_name_map)?;
        crate::js::to_json(&out)
    })
}

/// `applyCloaking`.
#[napi(js_name = "applyCloaking")]
pub fn apply_cloaking(body: String, api_key: String, session_id: String) -> napi::Result<String> {
    run(move || {
        let body = crate::js::from_json(&body)?;
        let api_key = crate::js::from_json(&api_key)?;
        let session_id = crate::js::from_json(&session_id)?;
        let out = port::apply_cloaking(body, api_key, session_id)?;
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
#[napi(js_name = "rustAnythingWireInit_nr_utils_claude_cloaking")]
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
#[napi(js_name = "rustAnythingWireFlush_nr_utils_claude_cloaking")]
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

static S_XX_HASH64_0: wire::Schema = wire::Schema::Dyn;
static S_XX_HASH64_1: wire::Schema = wire::Schema::Dyn;
static S_XX_HASH64_OUT: wire::Schema = wire::Schema::Dyn;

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

/// `xxHash64` over the binary wire.
#[napi(js_name = "xxHash64Wire")]
pub fn xx_hash64_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let buffer: serde_json::Value = wire::read_value(r, &S_XX_HASH64_0)?;
        let seed: serde_json::Value = wire::read_value(r, &S_XX_HASH64_1)?;
        let out = &port::xx_hash64(buffer, seed)?;
        // A BigInt has no tag on the dynamic wire (it would cross as a marker-shaped object and
        // the bridge would escape it under `$object`): hand the call to the JSON path, which
        // revives the `$bigint` marker into a real BigInt.
        if out.get("$bigint").is_some() {
            return Err(format!(
                "{}a BigInt, which the dynamic wire does not carry",
                wire::MISMATCH
            ));
        }
        wire::write_value(w, out, &S_XX_HASH64_OUT)?;
        Ok(())
    })
}

static S_FIND_BILLING_TEXT_0: wire::Schema = wire::Schema::Dyn;
static S_FIND_BILLING_TEXT_OUT: wire::Schema = wire::Schema::Dyn;

/// `findBillingText` over the binary wire.
#[napi(js_name = "findBillingTextWire")]
pub fn find_billing_text_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_FIND_BILLING_TEXT_0)?;
        let out = &port::find_billing_text(body)?;
        wire::write_value(w, out, &S_FIND_BILLING_TEXT_OUT)?;
        Ok(())
    })
}

static S_EXTRACT_FIRST_USER_MESSAGE_TEXT_0: wire::Schema = wire::Schema::Dyn;
static S_EXTRACT_FIRST_USER_MESSAGE_TEXT_OUT: wire::Schema = wire::Schema::Dyn;

/// `extractFirstUserMessageText` over the binary wire.
#[napi(js_name = "extractFirstUserMessageTextWire")]
pub fn extract_first_user_message_text_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_EXTRACT_FIRST_USER_MESSAGE_TEXT_0)?;
        let out = &port::extract_first_user_message_text(body)?;
        wire::write_value(w, out, &S_EXTRACT_FIRST_USER_MESSAGE_TEXT_OUT)?;
        Ok(())
    })
}

static S_COMPUTE_BUILD_HASH_0: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BUILD_HASH_1: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_BUILD_HASH_OUT: wire::Schema = wire::Schema::Dyn;

/// `computeBuildHash` over the binary wire.
#[napi(js_name = "computeBuildHashWire")]
pub fn compute_build_hash_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let message_text: serde_json::Value = wire::read_value(r, &S_COMPUTE_BUILD_HASH_0)?;
        let version: serde_json::Value = wire::read_value(r, &S_COMPUTE_BUILD_HASH_1)?;
        let out = &port::compute_build_hash(message_text, version)?;
        wire::write_value(w, out, &S_COMPUTE_BUILD_HASH_OUT)?;
        Ok(())
    })
}

static S_COMPUTE_CCH_0: wire::Schema = wire::Schema::Dyn;
static S_COMPUTE_CCH_OUT: wire::Schema = wire::Schema::Dyn;

/// `computeCch` over the binary wire.
#[napi(js_name = "computeCchWire")]
pub fn compute_cch_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body_string: serde_json::Value = wire::read_value(r, &S_COMPUTE_CCH_0)?;
        let out = &port::compute_cch(body_string)?;
        wire::write_value(w, out, &S_COMPUTE_CCH_OUT)?;
        Ok(())
    })
}

static S_IS_OFFICIAL_ANTHROPIC_BASE_0: wire::Schema = wire::Schema::Dyn;
static S_IS_OFFICIAL_ANTHROPIC_BASE_OUT: wire::Schema = wire::Schema::Dyn;

/// `isOfficialAnthropicBase` over the binary wire.
#[napi(js_name = "isOfficialAnthropicBaseWire")]
pub fn is_official_anthropic_base_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let base_url: serde_json::Value = wire::read_value(r, &S_IS_OFFICIAL_ANTHROPIC_BASE_0)?;
        let out = &port::is_official_anthropic_base(base_url)?;
        wire::write_value(w, out, &S_IS_OFFICIAL_ANTHROPIC_BASE_OUT)?;
        Ok(())
    })
}

static S_EXTRACT_CLAUDE_SESSION_ID_FROM_USER_ID_0: wire::Schema = wire::Schema::Dyn;
static S_EXTRACT_CLAUDE_SESSION_ID_FROM_USER_ID_OUT: wire::Schema = wire::Schema::Dyn;

/// `extractClaudeSessionIdFromUserId` over the binary wire.
#[napi(js_name = "extractClaudeSessionIdFromUserIdWire")]
pub fn extract_claude_session_id_from_user_id_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let user_id: serde_json::Value =
            wire::read_value(r, &S_EXTRACT_CLAUDE_SESSION_ID_FROM_USER_ID_0)?;
        let out = &port::extract_claude_session_id_from_user_id(user_id)?;
        wire::write_value(w, out, &S_EXTRACT_CLAUDE_SESSION_ID_FROM_USER_ID_OUT)?;
        Ok(())
    })
}

static S_DETECT_CLAUDE_CODE_REQUEST_0: wire::Schema = wire::Schema::Dyn;
static S_DETECT_CLAUDE_CODE_REQUEST_1: wire::Schema = wire::Schema::Dyn;
static S_DETECT_CLAUDE_CODE_REQUEST_OUT: wire::Schema = wire::Schema::Dyn;

/// `detectClaudeCodeRequest` over the binary wire.
#[napi(js_name = "detectClaudeCodeRequestWire")]
pub fn detect_claude_code_request_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let headers: serde_json::Value = wire::read_value(r, &S_DETECT_CLAUDE_CODE_REQUEST_0)?;
        let body: serde_json::Value = wire::read_value(r, &S_DETECT_CLAUDE_CODE_REQUEST_1)?;
        let out = &port::detect_claude_code_request(headers, body)?;
        wire::write_value(w, out, &S_DETECT_CLAUDE_CODE_REQUEST_OUT)?;
        Ok(())
    })
}

static S_SANITIZE_CLAUDE_REQUEST_PARAMS_0: wire::Schema = wire::Schema::Dyn;
static S_SANITIZE_CLAUDE_REQUEST_PARAMS_1: wire::Schema = wire::Schema::Dyn;
static S_SANITIZE_CLAUDE_REQUEST_PARAMS_OUT: wire::Schema = wire::Schema::Dyn;

/// `sanitizeClaudeRequestParams` over the binary wire.
#[napi(js_name = "sanitizeClaudeRequestParamsWire")]
pub fn sanitize_claude_request_params_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_SANITIZE_CLAUDE_REQUEST_PARAMS_0)?;
        let provider: serde_json::Value = wire::read_value(r, &S_SANITIZE_CLAUDE_REQUEST_PARAMS_1)?;
        let out = &port::sanitize_claude_request_params(body, provider)?;
        wire::write_value(w, out, &S_SANITIZE_CLAUDE_REQUEST_PARAMS_OUT)?;
        Ok(())
    })
}

static S_IS_UNIFIED_RATE_LIMIT_REJECTION_0: wire::Schema = wire::Schema::Dyn;
static S_IS_UNIFIED_RATE_LIMIT_REJECTION_OUT: wire::Schema = wire::Schema::Dyn;

/// `isUnifiedRateLimitRejection` over the binary wire.
#[napi(js_name = "isUnifiedRateLimitRejectionWire")]
pub fn is_unified_rate_limit_rejection_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let headers: serde_json::Value = wire::read_value(r, &S_IS_UNIFIED_RATE_LIMIT_REJECTION_0)?;
        let out = &port::is_unified_rate_limit_rejection(headers)?;
        wire::write_value(w, out, &S_IS_UNIFIED_RATE_LIMIT_REJECTION_OUT)?;
        Ok(())
    })
}

static S_PARSE_CLAUDE_RESET_MS_0: wire::Schema = wire::Schema::Dyn;
static S_PARSE_CLAUDE_RESET_MS_OUT: wire::Schema = wire::Schema::Dyn;

/// `parseClaudeResetMs` over the binary wire.
#[napi(js_name = "parseClaudeResetMsWire")]
pub fn parse_claude_reset_ms_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let headers: serde_json::Value = wire::read_value(r, &S_PARSE_CLAUDE_RESET_MS_0)?;
        let out = &port::parse_claude_reset_ms(headers)?;
        wire::write_value(w, out, &S_PARSE_CLAUDE_RESET_MS_OUT)?;
        Ok(())
    })
}

static S_FINALIZE_CLAUDE_REQUEST_0: wire::Schema = wire::Schema::Dyn;
static S_FINALIZE_CLAUDE_REQUEST_1: wire::Schema = wire::Schema::Dyn;
static S_FINALIZE_CLAUDE_REQUEST_2: wire::Schema = wire::Schema::Dyn;
static S_FINALIZE_CLAUDE_REQUEST_3: wire::Schema = wire::Schema::Dyn;
static S_FINALIZE_CLAUDE_REQUEST_OUT: wire::Schema = wire::Schema::Dyn;

/// `finalizeClaudeRequest` over the binary wire.
#[napi(js_name = "finalizeClaudeRequestWire")]
pub fn finalize_claude_request_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_FINALIZE_CLAUDE_REQUEST_0)?;
        let provider: serde_json::Value = wire::read_value(r, &S_FINALIZE_CLAUDE_REQUEST_1)?;
        let config_format: serde_json::Value = wire::read_value(r, &S_FINALIZE_CLAUDE_REQUEST_2)?;
        let credentials: serde_json::Value = wire::read_value(r, &S_FINALIZE_CLAUDE_REQUEST_3)?;
        let out = &port::finalize_claude_request(body, provider, config_format, credentials)?;
        wire::write_value(w, out, &S_FINALIZE_CLAUDE_REQUEST_OUT)?;
        Ok(())
    })
}

static S_SELECT_CLAUDE_BETA_0: wire::Schema = wire::Schema::Dyn;
static S_SELECT_CLAUDE_BETA_1: wire::Schema = wire::Schema::Dyn;
static S_SELECT_CLAUDE_BETA_2: wire::Schema = wire::Schema::Dyn;
static S_SELECT_CLAUDE_BETA_OUT: wire::Schema = wire::Schema::Dyn;

/// `selectClaudeBeta` over the binary wire.
#[napi(js_name = "selectClaudeBetaWire")]
pub fn select_claude_beta_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model: serde_json::Value = wire::read_value(r, &S_SELECT_CLAUDE_BETA_0)?;
        let body: serde_json::Value = wire::read_value(r, &S_SELECT_CLAUDE_BETA_1)?;
        let options: serde_json::Value = wire::read_value(r, &S_SELECT_CLAUDE_BETA_2)?;
        let out = &port::select_claude_beta(model, body, options)?;
        wire::write_value(w, out, &S_SELECT_CLAUDE_BETA_OUT)?;
        Ok(())
    })
}

static S_NEEDS_CLAUDE_IDENTITY_0: wire::Schema = wire::Schema::Dyn;
static S_NEEDS_CLAUDE_IDENTITY_1: wire::Schema = wire::Schema::Dyn;
static S_NEEDS_CLAUDE_IDENTITY_2: wire::Schema = wire::Schema::Dyn;
static S_NEEDS_CLAUDE_IDENTITY_OUT: wire::Schema = wire::Schema::Dyn;

/// `needsClaudeIdentity` over the binary wire.
#[napi(js_name = "needsClaudeIdentityWire")]
pub fn needs_claude_identity_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let provider: serde_json::Value = wire::read_value(r, &S_NEEDS_CLAUDE_IDENTITY_0)?;
        let config_format: serde_json::Value = wire::read_value(r, &S_NEEDS_CLAUDE_IDENTITY_1)?;
        let credentials: serde_json::Value = wire::read_value(r, &S_NEEDS_CLAUDE_IDENTITY_2)?;
        let out = &port::needs_claude_identity(provider, config_format, credentials)?;
        wire::write_value(w, out, &S_NEEDS_CLAUDE_IDENTITY_OUT)?;
        Ok(())
    })
}

static S_CLASSIFY_CLAUDE_ERROR_0: wire::Schema = wire::Schema::Dyn;
static S_CLASSIFY_CLAUDE_ERROR_1: wire::Schema = wire::Schema::Dyn;
static S_CLASSIFY_CLAUDE_ERROR_2: wire::Schema = wire::Schema::Dyn;
static S_CLASSIFY_CLAUDE_ERROR_OUT: wire::Schema = wire::Schema::Dyn;

/// `classifyClaudeError` over the binary wire.
#[napi(js_name = "classifyClaudeErrorWire")]
pub fn classify_claude_error_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let status: serde_json::Value = wire::read_value(r, &S_CLASSIFY_CLAUDE_ERROR_0)?;
        let error_text_value: serde_json::Value = wire::read_value(r, &S_CLASSIFY_CLAUDE_ERROR_1)?;
        let headers: serde_json::Value = wire::read_value(r, &S_CLASSIFY_CLAUDE_ERROR_2)?;
        let out = &port::classify_claude_error(status, error_text_value, headers)?;
        wire::write_value(w, out, &S_CLASSIFY_CLAUDE_ERROR_OUT)?;
        Ok(())
    })
}

static S_ENSURE_BILLING_HEADER_0: wire::Schema = wire::Schema::Dyn;
static S_ENSURE_BILLING_HEADER_1: wire::Schema = wire::Schema::Dyn;
static S_ENSURE_BILLING_HEADER_OUT: wire::Schema = wire::Schema::Dyn;

/// `ensureBillingHeader` over the binary wire.
#[napi(js_name = "ensureBillingHeaderWire")]
pub fn ensure_billing_header_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_ENSURE_BILLING_HEADER_0)?;
        let options: serde_json::Value = wire::read_value(r, &S_ENSURE_BILLING_HEADER_1)?;
        let out = &port::ensure_billing_header(body, options)?;
        wire::write_value(w, out, &S_ENSURE_BILLING_HEADER_OUT)?;
        Ok(())
    })
}

static S_STRIP_BILLING_HEADER_0: wire::Schema = wire::Schema::Dyn;
static S_STRIP_BILLING_HEADER_OUT: wire::Schema = wire::Schema::Dyn;

/// `stripBillingHeader` over the binary wire.
#[napi(js_name = "stripBillingHeaderWire")]
pub fn strip_billing_header_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_STRIP_BILLING_HEADER_0)?;
        let out = &port::strip_billing_header(body)?;
        wire::write_value(w, out, &S_STRIP_BILLING_HEADER_OUT)?;
        Ok(())
    })
}

static S_SIGN_CLAUDE_BODY_0: wire::Schema = wire::Schema::Dyn;
static S_SIGN_CLAUDE_BODY_OUT: wire::Schema = wire::Schema::Dyn;

/// `signClaudeBody` over the binary wire.
#[napi(js_name = "signClaudeBodyWire")]
pub fn sign_claude_body_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_SIGN_CLAUDE_BODY_0)?;
        let out = &port::sign_claude_body(body)?;
        wire::write_value(w, out, &S_SIGN_CLAUDE_BODY_OUT)?;
        Ok(())
    })
}

static S_CLOAK_CLAUDE_TOOLS_0: wire::Schema = wire::Schema::Dyn;
static S_CLOAK_CLAUDE_TOOLS_OUT: wire::Schema = wire::Schema::Obj(&[
    ("body", wire::Schema::Dyn),
    ("toolNameMap", wire::Schema::Dyn),
]);

/// `cloakClaudeTools` over the binary wire.
#[napi(js_name = "cloakClaudeToolsWire")]
pub fn cloak_claude_tools_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_CLOAK_CLAUDE_TOOLS_0)?;
        let out = &port::cloak_claude_tools(body)?;
        if carries_wire_marker(out) {
            return Err(format!(
                "{}a Map marker, which the dynamic wire does not carry",
                wire::MISMATCH
            ));
        }
        wire::write_value(w, out, &S_CLOAK_CLAUDE_TOOLS_OUT)?;
        Ok(())
    })
}

static S_DECLOAK_TOOL_NAMES_0: wire::Schema = wire::Schema::Dyn;
static S_DECLOAK_TOOL_NAMES_1: wire::Schema = wire::Schema::Dyn;
static S_DECLOAK_TOOL_NAMES_OUT: wire::Schema = wire::Schema::Dyn;

/// `decloakToolNames` over the binary wire.
#[napi(js_name = "decloakToolNamesWire")]
pub fn decloak_tool_names_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_DECLOAK_TOOL_NAMES_0)?;
        let tool_name_map: serde_json::Value = wire::read_value(r, &S_DECLOAK_TOOL_NAMES_1)?;
        let out = &port::decloak_tool_names(body, tool_name_map)?;
        wire::write_value(w, out, &S_DECLOAK_TOOL_NAMES_OUT)?;
        Ok(())
    })
}

static S_DECLOAK_STREAM_CHUNK_0: wire::Schema = wire::Schema::Dyn;
static S_DECLOAK_STREAM_CHUNK_1: wire::Schema = wire::Schema::Dyn;
static S_DECLOAK_STREAM_CHUNK_OUT: wire::Schema = wire::Schema::Dyn;

/// `decloakStreamChunk` over the binary wire.
#[napi(js_name = "decloakStreamChunkWire")]
pub fn decloak_stream_chunk_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let chunk: serde_json::Value = wire::read_value(r, &S_DECLOAK_STREAM_CHUNK_0)?;
        let tool_name_map: serde_json::Value = wire::read_value(r, &S_DECLOAK_STREAM_CHUNK_1)?;
        let out = &port::decloak_stream_chunk(chunk, tool_name_map)?;
        wire::write_value(w, out, &S_DECLOAK_STREAM_CHUNK_OUT)?;
        Ok(())
    })
}

static S_APPLY_CLOAKING_0: wire::Schema = wire::Schema::Dyn;
static S_APPLY_CLOAKING_1: wire::Schema = wire::Schema::Dyn;
static S_APPLY_CLOAKING_2: wire::Schema = wire::Schema::Dyn;
static S_APPLY_CLOAKING_OUT: wire::Schema = wire::Schema::Dyn;

/// `applyCloaking` over the binary wire.
#[napi(js_name = "applyCloakingWire")]
pub fn apply_cloaking_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let body: serde_json::Value = wire::read_value(r, &S_APPLY_CLOAKING_0)?;
        let api_key: serde_json::Value = wire::read_value(r, &S_APPLY_CLOAKING_1)?;
        let session_id: serde_json::Value = wire::read_value(r, &S_APPLY_CLOAKING_2)?;
        let out = &port::apply_cloaking(body, api_key, session_id)?;
        wire::write_value(w, out, &S_APPLY_CLOAKING_OUT)?;
        Ok(())
    })
}
