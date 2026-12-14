//! JS bindings for `open-sse/services/accountFallback.js`: generated from the signatures in `port.rs` by rust-anything.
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

/// `getQuotaCooldown`.
#[napi(js_name = "getQuotaCooldown")]
pub fn get_quota_cooldown(backoff_level: String) -> napi::Result<String> {
    run(move || {
        let backoff_level = crate::js::from_json(&backoff_level)?;
        let out = port::get_quota_cooldown(backoff_level)?;
        crate::js::to_json(&out)
    })
}

/// `checkFallbackError`.
#[napi(js_name = "checkFallbackError")]
pub fn check_fallback_error(
    status: String,
    error_text: String,
    backoff_level: String,
    provider: String,
) -> napi::Result<String> {
    run(move || {
        let status = crate::js::from_json(&status)?;
        let error_text = crate::js::from_json(&error_text)?;
        let backoff_level = crate::js::from_json(&backoff_level)?;
        let provider = crate::js::from_json(&provider)?;
        let out = port::check_fallback_error(status, error_text, backoff_level, provider)?;
        crate::js::to_json(&out)
    })
}

/// `isAccountUnavailable`.
#[napi(js_name = "isAccountUnavailable")]
pub fn is_account_unavailable(unavailable_until: String) -> napi::Result<String> {
    run(move || {
        let unavailable_until = crate::js::from_json(&unavailable_until)?;
        let out = port::is_account_unavailable(unavailable_until)?;
        crate::js::to_json(&out)
    })
}

/// `getUnavailableUntil`.
#[napi(js_name = "getUnavailableUntil")]
pub fn get_unavailable_until(cooldown_ms: String) -> napi::Result<String> {
    run(move || {
        let cooldown_ms = crate::js::from_json(&cooldown_ms)?;
        let out = port::get_unavailable_until(cooldown_ms)?;
        crate::js::to_json(&out)
    })
}

/// `getEarliestRateLimitedUntil`.
#[napi(js_name = "getEarliestRateLimitedUntil")]
pub fn get_earliest_rate_limited_until(accounts: String) -> napi::Result<String> {
    run(move || {
        let accounts = crate::js::from_json(&accounts)?;
        let out = port::get_earliest_rate_limited_until(accounts)?;
        crate::js::to_json(&out)
    })
}

/// `formatRetryAfter`.
#[napi(js_name = "formatRetryAfter")]
pub fn format_retry_after(rate_limited_until: String) -> napi::Result<String> {
    run(move || {
        let rate_limited_until = crate::js::from_json(&rate_limited_until)?;
        let out = port::format_retry_after(rate_limited_until)?;
        crate::js::to_json(&out)
    })
}

/// `getModelLockKey`.
#[napi(js_name = "getModelLockKey")]
pub fn get_model_lock_key(model: String) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let out = port::get_model_lock_key(model)?;
        crate::js::to_json(&out)
    })
}

/// `isModelLockActive`.
#[napi(js_name = "isModelLockActive")]
pub fn is_model_lock_active(connection: String, model: String) -> napi::Result<String> {
    run(move || {
        let connection = crate::js::from_json(&connection)?;
        let model = crate::js::from_json(&model)?;
        let out = port::is_model_lock_active(connection, model)?;
        crate::js::to_json(&out)
    })
}

/// `getEarliestModelLockUntil`.
#[napi(js_name = "getEarliestModelLockUntil")]
pub fn get_earliest_model_lock_until(connection: String) -> napi::Result<String> {
    run(move || {
        let connection = crate::js::from_json(&connection)?;
        let out = port::get_earliest_model_lock_until(connection)?;
        crate::js::to_json(&out)
    })
}

/// `buildModelLockUpdate`.
#[napi(js_name = "buildModelLockUpdate")]
pub fn build_model_lock_update(model: String, cooldown_ms: String) -> napi::Result<String> {
    run(move || {
        let model = crate::js::from_json(&model)?;
        let cooldown_ms = crate::js::from_json(&cooldown_ms)?;
        let out = port::build_model_lock_update(model, cooldown_ms)?;
        crate::js::to_json(&out)
    })
}

/// `buildClearModelLocksUpdate`.
#[napi(js_name = "buildClearModelLocksUpdate")]
pub fn build_clear_model_locks_update(connection: String) -> napi::Result<String> {
    run(move || {
        let connection = crate::js::from_json(&connection)?;
        let out = port::build_clear_model_locks_update(connection)?;
        crate::js::to_json(&out)
    })
}

/// `filterAvailableAccounts`.
#[napi(js_name = "filterAvailableAccounts")]
pub fn filter_available_accounts(accounts: String, exclude_id: String) -> napi::Result<String> {
    run(move || {
        let accounts = crate::js::from_json(&accounts)?;
        let exclude_id = crate::js::from_json(&exclude_id)?;
        let out = port::filter_available_accounts(accounts, exclude_id)?;
        crate::js::to_json(&out)
    })
}

/// `resetAccountState`.
#[napi(js_name = "resetAccountState")]
pub fn reset_account_state(account: String) -> napi::Result<String> {
    run(move || {
        let account = crate::js::from_json(&account)?;
        let out = port::reset_account_state(account)?;
        crate::js::to_json(&out)
    })
}

/// `applyErrorState`.
#[napi(js_name = "applyErrorState")]
pub fn apply_error_state(
    account: String,
    status: String,
    error_text: String,
) -> napi::Result<String> {
    run(move || {
        let account = crate::js::from_json(&account)?;
        let status = crate::js::from_json(&status)?;
        let error_text = crate::js::from_json(&error_text)?;
        let out = port::apply_error_state(account, status, error_text)?;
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

static S_GET_QUOTA_COOLDOWN_0: wire::Schema = wire::Schema::Dyn;
static S_GET_QUOTA_COOLDOWN_OUT: wire::Schema = wire::Schema::Num;

/// `getQuotaCooldown` over the binary wire.
#[napi(js_name = "getQuotaCooldownWire")]
pub fn get_quota_cooldown_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let backoff_level: serde_json::Value = wire::read_value(r, &S_GET_QUOTA_COOLDOWN_0)?;
        let out = &port::get_quota_cooldown(backoff_level)?;
        wire::write_value(w, out, &S_GET_QUOTA_COOLDOWN_OUT)?;
        Ok(())
    })
}

static S_CHECK_FALLBACK_ERROR_0: wire::Schema = wire::Schema::Dyn;
static S_CHECK_FALLBACK_ERROR_1: wire::Schema = wire::Schema::Dyn;
static S_CHECK_FALLBACK_ERROR_2: wire::Schema = wire::Schema::Dyn;
static S_CHECK_FALLBACK_ERROR_3: wire::Schema = wire::Schema::Dyn;
static S_CHECK_FALLBACK_ERROR_OUT: wire::Schema = wire::Schema::Obj(&[
    ("shouldFallback", wire::Schema::Bool),
    ("cooldownMs", wire::Schema::Num),
    ("newBackoffLevel", wire::Schema::OptJs(&wire::Schema::Num)),
    ("requestScoped", wire::Schema::OptJs(&wire::Schema::Bool)),
]);

/// `checkFallbackError` over the binary wire.
#[napi(js_name = "checkFallbackErrorWire")]
pub fn check_fallback_error_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let status: serde_json::Value = wire::read_value(r, &S_CHECK_FALLBACK_ERROR_0)?;
        let error_text: serde_json::Value = wire::read_value(r, &S_CHECK_FALLBACK_ERROR_1)?;
        let backoff_level: serde_json::Value = wire::read_value(r, &S_CHECK_FALLBACK_ERROR_2)?;
        let provider: serde_json::Value = wire::read_value(r, &S_CHECK_FALLBACK_ERROR_3)?;
        let out = &port::check_fallback_error(status, error_text, backoff_level, provider)?;
        wire::write_value(w, out, &S_CHECK_FALLBACK_ERROR_OUT)?;
        Ok(())
    })
}

static S_IS_ACCOUNT_UNAVAILABLE_0: wire::Schema = wire::Schema::Dyn;
static S_IS_ACCOUNT_UNAVAILABLE_OUT: wire::Schema = wire::Schema::Dyn;

/// `isAccountUnavailable` over the binary wire.
#[napi(js_name = "isAccountUnavailableWire")]
pub fn is_account_unavailable_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let unavailable_until: serde_json::Value =
            wire::read_value(r, &S_IS_ACCOUNT_UNAVAILABLE_0)?;
        let out = &port::is_account_unavailable(unavailable_until)?;
        wire::write_value(w, out, &S_IS_ACCOUNT_UNAVAILABLE_OUT)?;
        Ok(())
    })
}

static S_GET_UNAVAILABLE_UNTIL_0: wire::Schema = wire::Schema::Dyn;
static S_GET_UNAVAILABLE_UNTIL_OUT: wire::Schema = wire::Schema::Dyn;

/// `getUnavailableUntil` over the binary wire.
#[napi(js_name = "getUnavailableUntilWire")]
pub fn get_unavailable_until_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let cooldown_ms: serde_json::Value = wire::read_value(r, &S_GET_UNAVAILABLE_UNTIL_0)?;
        let out = &port::get_unavailable_until(cooldown_ms)?;
        wire::write_value(w, out, &S_GET_UNAVAILABLE_UNTIL_OUT)?;
        Ok(())
    })
}

static S_GET_EARLIEST_RATE_LIMITED_UNTIL_0: wire::Schema = wire::Schema::Dyn;
static S_GET_EARLIEST_RATE_LIMITED_UNTIL_OUT: wire::Schema =
    wire::Schema::OptJs(&wire::Schema::Str16);

/// `getEarliestRateLimitedUntil` over the binary wire.
#[napi(js_name = "getEarliestRateLimitedUntilWire")]
pub fn get_earliest_rate_limited_until_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let accounts: serde_json::Value =
            wire::read_value(r, &S_GET_EARLIEST_RATE_LIMITED_UNTIL_0)?;
        let out = &port::get_earliest_rate_limited_until(accounts)?;
        wire::write_value(w, out, &S_GET_EARLIEST_RATE_LIMITED_UNTIL_OUT)?;
        Ok(())
    })
}

static S_FORMAT_RETRY_AFTER_0: wire::Schema = wire::Schema::Dyn;
static S_FORMAT_RETRY_AFTER_OUT: wire::Schema = wire::Schema::Str16;

/// `formatRetryAfter` over the binary wire.
#[napi(js_name = "formatRetryAfterWire")]
pub fn format_retry_after_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let rate_limited_until: serde_json::Value = wire::read_value(r, &S_FORMAT_RETRY_AFTER_0)?;
        let out = &port::format_retry_after(rate_limited_until)?;
        wire::write_value(w, out, &S_FORMAT_RETRY_AFTER_OUT)?;
        Ok(())
    })
}

static S_GET_MODEL_LOCK_KEY_0: wire::Schema = wire::Schema::Dyn;
static S_GET_MODEL_LOCK_KEY_OUT: wire::Schema = wire::Schema::Dyn;

/// `getModelLockKey` over the binary wire.
#[napi(js_name = "getModelLockKeyWire")]
pub fn get_model_lock_key_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model: serde_json::Value = wire::read_value(r, &S_GET_MODEL_LOCK_KEY_0)?;
        let out = &port::get_model_lock_key(model)?;
        wire::write_value(w, out, &S_GET_MODEL_LOCK_KEY_OUT)?;
        Ok(())
    })
}

static S_IS_MODEL_LOCK_ACTIVE_0: wire::Schema = wire::Schema::Dyn;
static S_IS_MODEL_LOCK_ACTIVE_1: wire::Schema = wire::Schema::Dyn;
static S_IS_MODEL_LOCK_ACTIVE_OUT: wire::Schema = wire::Schema::Dyn;

/// `isModelLockActive` over the binary wire.
#[napi(js_name = "isModelLockActiveWire")]
pub fn is_model_lock_active_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let connection: serde_json::Value = wire::read_value(r, &S_IS_MODEL_LOCK_ACTIVE_0)?;
        let model: serde_json::Value = wire::read_value(r, &S_IS_MODEL_LOCK_ACTIVE_1)?;
        let out = &port::is_model_lock_active(connection, model)?;
        wire::write_value(w, out, &S_IS_MODEL_LOCK_ACTIVE_OUT)?;
        Ok(())
    })
}

static S_GET_EARLIEST_MODEL_LOCK_UNTIL_0: wire::Schema = wire::Schema::Dyn;
static S_GET_EARLIEST_MODEL_LOCK_UNTIL_OUT: wire::Schema = wire::Schema::Dyn;

/// `getEarliestModelLockUntil` over the binary wire.
#[napi(js_name = "getEarliestModelLockUntilWire")]
pub fn get_earliest_model_lock_until_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let connection: serde_json::Value =
            wire::read_value(r, &S_GET_EARLIEST_MODEL_LOCK_UNTIL_0)?;
        let out = &port::get_earliest_model_lock_until(connection)?;
        wire::write_value(w, out, &S_GET_EARLIEST_MODEL_LOCK_UNTIL_OUT)?;
        Ok(())
    })
}

static S_BUILD_MODEL_LOCK_UPDATE_0: wire::Schema = wire::Schema::Dyn;
static S_BUILD_MODEL_LOCK_UPDATE_1: wire::Schema = wire::Schema::Dyn;
static S_BUILD_MODEL_LOCK_UPDATE_OUT: wire::Schema = wire::Schema::Dyn;

/// `buildModelLockUpdate` over the binary wire.
#[napi(js_name = "buildModelLockUpdateWire")]
pub fn build_model_lock_update_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let model: serde_json::Value = wire::read_value(r, &S_BUILD_MODEL_LOCK_UPDATE_0)?;
        let cooldown_ms: serde_json::Value = wire::read_value(r, &S_BUILD_MODEL_LOCK_UPDATE_1)?;
        let out = &port::build_model_lock_update(model, cooldown_ms)?;
        wire::write_value(w, out, &S_BUILD_MODEL_LOCK_UPDATE_OUT)?;
        Ok(())
    })
}

static S_BUILD_CLEAR_MODEL_LOCKS_UPDATE_0: wire::Schema = wire::Schema::Dyn;
static S_BUILD_CLEAR_MODEL_LOCKS_UPDATE_OUT: wire::Schema = wire::Schema::Dyn;

/// `buildClearModelLocksUpdate` over the binary wire.
#[napi(js_name = "buildClearModelLocksUpdateWire")]
pub fn build_clear_model_locks_update_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let connection: serde_json::Value =
            wire::read_value(r, &S_BUILD_CLEAR_MODEL_LOCKS_UPDATE_0)?;
        let out = &port::build_clear_model_locks_update(connection)?;
        wire::write_value(w, out, &S_BUILD_CLEAR_MODEL_LOCKS_UPDATE_OUT)?;
        Ok(())
    })
}

static S_FILTER_AVAILABLE_ACCOUNTS_0: wire::Schema = wire::Schema::Dyn;
static S_FILTER_AVAILABLE_ACCOUNTS_1: wire::Schema = wire::Schema::Dyn;
static S_FILTER_AVAILABLE_ACCOUNTS_OUT: wire::Schema = wire::Schema::Dyn;

/// `filterAvailableAccounts` over the binary wire.
#[napi(js_name = "filterAvailableAccountsWire")]
pub fn filter_available_accounts_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let accounts: serde_json::Value = wire::read_value(r, &S_FILTER_AVAILABLE_ACCOUNTS_0)?;
        let exclude_id: serde_json::Value = wire::read_value(r, &S_FILTER_AVAILABLE_ACCOUNTS_1)?;
        let out = &port::filter_available_accounts(accounts, exclude_id)?;
        wire::write_value(w, out, &S_FILTER_AVAILABLE_ACCOUNTS_OUT)?;
        Ok(())
    })
}

static S_RESET_ACCOUNT_STATE_0: wire::Schema = wire::Schema::Dyn;
static S_RESET_ACCOUNT_STATE_OUT: wire::Schema = wire::Schema::Dyn;

/// `resetAccountState` over the binary wire.
#[napi(js_name = "resetAccountStateWire")]
pub fn reset_account_state_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let account: serde_json::Value = wire::read_value(r, &S_RESET_ACCOUNT_STATE_0)?;
        let out = &port::reset_account_state(account)?;
        wire::write_value(w, out, &S_RESET_ACCOUNT_STATE_OUT)?;
        Ok(())
    })
}

static S_APPLY_ERROR_STATE_0: wire::Schema = wire::Schema::Dyn;
static S_APPLY_ERROR_STATE_1: wire::Schema = wire::Schema::Dyn;
static S_APPLY_ERROR_STATE_2: wire::Schema = wire::Schema::Dyn;
static S_APPLY_ERROR_STATE_OUT: wire::Schema = wire::Schema::Dyn;

/// `applyErrorState` over the binary wire.
#[napi(js_name = "applyErrorStateWire")]
pub fn apply_error_state_wire() -> napi::Result<f64> {
    wire_io(|r, w| {
        let account: serde_json::Value = wire::read_value(r, &S_APPLY_ERROR_STATE_0)?;
        let status: serde_json::Value = wire::read_value(r, &S_APPLY_ERROR_STATE_1)?;
        let error_text: serde_json::Value = wire::read_value(r, &S_APPLY_ERROR_STATE_2)?;
        let out = &port::apply_error_state(account, status, error_text)?;
        wire::write_value(w, out, &S_APPLY_ERROR_STATE_OUT)?;
        Ok(())
    })
}
