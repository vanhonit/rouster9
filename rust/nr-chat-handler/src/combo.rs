//! The fallback loop of `handleComboChat` (open-sse/services/combo.js) as a state machine: it
//! decides, the caller sends the requests, reads the streams and waits. The order of a `smart` combo
//! comes from [`crate::smart`]. Proof: rust/testkit/combo-diff.mjs.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use nr_xlate_shared::config_runtime_config::env_ms;
use nr_xlate_shared::services_account_fallback::check_fallback_error;
use nr_xlate_shared::services_combo::{
    detect_required_capabilities, is_zero_content_response, reorder_by_capabilities,
};
use nr_xlate_shared::services_empty_failover::{is_no_retry_finish, scan_sse_buffer};
use nr_xlate_shared::services_model::parse_model;
use nr_xlate_shared::utils_claude_cloaking::classify_claude_error_at;
use serde_json::{Value, json};

use crate::error_response::unavailable_response;
use crate::smart::{self, Held, Ordered};

/// `EMPTY_PEEK_DEADLINE_MS` (runtimeConfig.js:64): how long a stream may show no content.
pub fn peek_deadline() -> std::time::Duration {
    let raw = std::env::var("EMPTY_PEEK_DEADLINE_MS").ok();
    std::time::Duration::from_millis(env_ms(raw.as_deref(), 45_000.0) as u64)
}
/// combo.js:606: a longer cooldown is not waited for.
const MAX_WAIT_MS: f64 = 5000.0;

/// `comboRotationState`: combo name to (index, uses in a row). One table for the process: each
/// request runs on a thread of its own.
static ROTATION: LazyLock<Mutex<HashMap<String, (usize, f64)>>> = LazyLock::new(Mutex::default);

/// combo.js:210-213 `Number.parseInt(stickyLimit, 10)`, or 1: the rule `envMs` uses too.
fn sticky_limit(value: &Value) -> f64 {
    env_ms(Some(&nr_jsw::js_to_string(value)), 1.0)
}

/// `getRotatedModels` (combo.js:234-262).
pub fn rotate(mut models: Vec<String>, name: &str, strategy: &str, sticky: &Value) -> Vec<String> {
    if models.len() <= 1 || strategy != "round-robin" {
        return models;
    }
    let key = if name.is_empty() { "__default__" } else { name };
    let mut table = ROTATION.lock().unwrap_or_else(PoisonError::into_inner);
    let (index, used) = table.get(key).copied().unwrap_or_default();
    let current = index % models.len();
    let next = if used + 1.0 >= sticky_limit(sticky) {
        ((current + 1) % models.len(), 0.0)
    } else {
        (current, used + 1.0)
    };
    table.insert(key.to_owned(), next);
    models.rotate_left(current);
    models
}

/// `resetComboRotation(name)` (combo.js:267-275), after a combo changed.
pub fn reset_rotation(name: &str) {
    let mut table = ROTATION.lock().unwrap_or_else(PoisonError::into_inner);
    table.remove(name);
    smart::forget_combo(name);
}

/// `resetComboRotation()`, after a strategy setting changed.
pub fn reset_rotations() {
    let mut table = ROTATION.lock().unwrap_or_else(PoisonError::into_inner);
    table.clear();
    smart::forget_all();
}

/// What a combo member gave back.
pub enum Observed<'a> {
    /// The call failed without an answer.
    Thrown(&'a str),
    /// An answer that is not an event stream; `headers` is an object with lowercase names.
    Answer {
        status: i64,
        status_text: &'a str,
        headers: &'a Value,
        body: &'a str,
    },
    /// A 2xx event stream, read up to its first content by [`PeekState`].
    Stream {
        has_content: bool,
        finish_reason: &'a Value,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Call(String),
    Wait(u64),
    /// The answer of the n-th called member, untouched.
    Member(usize),
    /// An answer made here: `{status, headers, body}`.
    Answer(Value),
}

pub struct ComboRun {
    models: Vec<String>,
    index: usize,
    wait: Option<u64>,
    done: Option<Step>,
    last_error: Option<String>,
    last_status: Option<i64>,
    retry_after: Value,
    request_scoped: Option<usize>,
    /// The model a smart combo keeps this conversation on.
    held: Option<Held>,
    /// `new Date(value).getTime()`; `None` is an invalid date.
    date_ms: fn(&Value) -> Option<f64>,
}

/// The strategies whose order [`ComboRun::new`] knows by itself.
pub fn supports(strategy: &str) -> bool {
    !["smart", "fusion"].contains(&strategy)
}

impl ComboRun {
    pub fn new(
        body: &Value,
        models: Vec<String>,
        name: &str,
        strategy: &str,
        sticky: &Value,
        date_ms: fn(&Value) -> Option<f64>,
    ) -> Result<Self, String> {
        if !supports(strategy) {
            return Err(format!("combo strategy {strategy} is not ported"));
        }
        let models = rotate(models, name, strategy, sticky);
        Self::in_order(
            body,
            Ordered {
                models,
                held: None,
                why: String::new(),
            },
            date_ms,
        )
    }

    /// The members in the order a strategy gave them; the ones that can serve the request first.
    pub fn in_order(
        body: &Value,
        order: Ordered,
        date_ms: fn(&Value) -> Option<f64>,
    ) -> Result<Self, String> {
        let required = detect_required_capabilities(body.clone())?;
        let ordered = reorder_by_capabilities(json!(order.models), required)?;
        let models = serde_json::from_value(ordered).map_err(|error| error.to_string())?;
        Ok(Self {
            models,
            index: 0,
            wait: None,
            done: None,
            last_error: None,
            last_status: None,
            retry_after: Value::Null,
            request_scoped: None,
            held: order.held,
            date_ms,
        })
    }

    pub fn next_step(&mut self, now_ms: f64) -> Step {
        if let Some(done) = &self.done {
            return done.clone();
        }
        if let Some(ms) = self.wait.take() {
            return Step::Wait(ms);
        }
        match self.models.get(self.index) {
            Some(model) => Step::Call(model.clone()),
            None => self
                .request_scoped
                .map_or_else(|| self.all_failed(now_ms), Step::Member),
        }
    }

    /// The result of the member the last [`Step::Call`] named.
    pub fn observe(&mut self, observed: &Observed<'_>, now_ms: f64) -> Result<(), String> {
        match observed {
            Observed::Thrown(message) => self.advance(message, 500),
            Observed::Stream {
                has_content,
                finish_reason,
            } => {
                let no_retry = is_no_retry_finish((*finish_reason).clone())? == json!(true);
                if *has_content || no_retry || self.is_last() {
                    self.serve();
                } else {
                    let reason = if nr_jsw::truthy(finish_reason) {
                        nr_jsw::js_to_string(finish_reason)
                    } else {
                        "no-content".to_owned()
                    };
                    self.advance(&format!("empty generation ({reason})"), 502);
                }
            }
            Observed::Answer {
                status,
                headers,
                body,
                ..
            } if (200..300).contains(status) => {
                if !self.is_last() && zero_content(headers, body)? {
                    self.advance("Zero usable content", 200);
                    // combo.js:541 sets it, also over an earlier status.
                    self.last_status = Some(200);
                } else {
                    self.serve();
                }
            }
            Observed::Answer {
                status,
                status_text,
                headers,
                body,
            } => self.failed(*status, status_text, headers, body, now_ms)?,
        }
        Ok(())
    }

    /// combo.js:558-620, an answer outside 2xx.
    fn failed(
        &mut self,
        status: i64,
        status_text: &str,
        headers: &Value,
        body: &str,
        now_ms: f64,
    ) -> Result<(), String> {
        let parsed: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let error = &parsed["error"];
        let text = [&error["message"], error, &parsed["message"]]
            .into_iter()
            .find(|value| nr_jsw::truthy(value))
            .map_or_else(|| status_text.to_owned(), text_of);
        let retry = &parsed["retryAfter"];
        if nr_jsw::truthy(retry) && self.is_earlier(retry) {
            self.retry_after = retry.clone();
        }

        let provider = parse_model(json!(self.models[self.index]))?["provider"].clone();
        let claude = if provider == "claude" {
            classify_claude_error_at(json!(status), json!(text), headers.clone(), &mut || now_ms)?
        } else {
            Value::Null
        };
        let is_claude = !claude.is_null();
        let rule = if is_claude {
            claude
        } else {
            check_fallback_error(json!(status), json!(text), json!(0), provider)?
        };
        // A member that rejects the request itself: the next one may serve it, without a wait.
        if rule["requestScoped"] == true {
            self.request_scoped.get_or_insert(self.index);
        } else if !is_claude && rule["shouldFallback"] != true {
            self.release();
            self.serve();
            return Ok(());
        } else if let Some(cooldown) = rule["cooldownMs"].as_f64()
            && cooldown > 0.0
            && cooldown <= MAX_WAIT_MS
            && [502, 503, 504].contains(&status)
        {
            self.wait = Some(cooldown as u64);
        }
        let text = if text.is_empty() {
            status.to_string()
        } else {
            text
        };
        self.advance(&text, status);
        Ok(())
    }

    fn is_last(&self) -> bool {
        self.index + 1 == self.models.len()
    }

    /// The current member's answer is the combo's answer.
    fn serve(&mut self) {
        self.done = Some(Step::Member(self.index));
    }

    /// The current member failed: its conversation is no longer bound to it.
    fn release(&self) {
        if let Some(held) = &self.held {
            held.release_if(&self.models[self.index]);
        }
    }

    fn advance(&mut self, error: &str, status: i64) {
        self.release();
        self.last_error = Some(error.to_owned());
        self.last_status.get_or_insert(status);
        self.index += 1;
    }

    /// `new Date(a) < new Date(b)`: false when one of them is invalid.
    fn is_earlier(&self, retry: &Value) -> bool {
        self.retry_after.is_null()
            || (self.date_ms)(retry)
                .zip((self.date_ms)(&self.retry_after))
                .is_some_and(|(new, old)| new < old)
    }

    /// combo.js:639-662.
    fn all_failed(&self, now_ms: f64) -> Step {
        let error = self.last_error.as_deref().filter(|text| !text.is_empty());
        let no_account = error.is_some_and(|text| text.to_lowercase().contains("no credentials"));
        let status = self.last_status.filter(|_| !no_account).unwrap_or(503);
        let message = error.unwrap_or("All combo models unavailable");
        if self.retry_after.is_null() {
            return Step::Answer(json!({
                "status": status,
                "headers": [["content-type", "application/json"]],
                "body": {"error": {"message": message}},
            }));
        }
        let left = (self.date_ms)(&self.retry_after).map(|at| at - now_ms);
        // `Math.max(NaN, 1)` is NaN.
        let seconds = left.map_or_else(
            || "NaN".to_owned(),
            |ms| ((ms / 1000.0).ceil().max(1.0) as i64).to_string(),
        );
        Step::Answer(unavailable_response(
            status,
            message,
            &seconds,
            &reset_after(left),
            None,
        ))
    }
}

/// `formatRetryAfter` (accountFallback.js:115-127) on the caller's clock.
fn reset_after(left_ms: Option<f64>) -> String {
    let Some(left) = left_ms else {
        return "reset after NaNs".to_owned();
    };
    let total = (left / 1000.0).ceil().max(0.0) as i64;
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    let mut parts = Vec::new();
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    if seconds > 0 || parts.is_empty() {
        parts.push(format!("{seconds}s"));
    }
    format!("reset after {}", parts.join(" "))
}

/// A string as it is, anything else through `JSON.stringify`.
fn text_of(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| nr_jsw::stringify(value), str::to_owned)
}

/// combo.js:529-548: a JSON answer that carries nothing.
fn zero_content(headers: &Value, body: &str) -> Result<bool, String> {
    let json_answer = headers["content-type"]
        .as_str()
        .is_some_and(|kind| kind.contains("application/json"));
    match serde_json::from_str(body) {
        Ok(parsed) if json_answer => Ok(is_zero_content_response(parsed)? == json!(true)),
        _ => Ok(false),
    }
}

/// `peekStreamForContent` (emptyFailover.js:152-200) without the reading: the caller pushes the
/// chunks and keeps them to replay.
pub struct PeekState {
    /// The bytes of a character that is not complete yet.
    bytes: Vec<u8>,
    text: String,
    started: bool,
    state: Option<Value>,
}

impl Default for PeekState {
    fn default() -> Self {
        Self {
            bytes: Vec::new(),
            text: String::new(),
            started: false,
            state: Some(json!({"sawContent": false, "finishReason": null})),
        }
    }
}

impl PeekState {
    /// Takes one chunk; true once the stream has shown content.
    pub fn push(&mut self, chunk: &[u8]) -> Result<bool, String> {
        self.bytes.extend_from_slice(chunk);
        let bytes = std::mem::take(&mut self.bytes);
        let mut rest = bytes.as_slice();
        // `TextDecoder` with `stream: true`: bad bytes become U+FFFD, a cut character waits.
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    self.text.push_str(valid);
                    break;
                }
                Err(error) => {
                    let (valid, tail) = rest.split_at(error.valid_up_to());
                    self.text.push_str(&String::from_utf8_lossy(valid));
                    let Some(bad) = error.error_len() else {
                        self.bytes = tail.to_vec();
                        break;
                    };
                    self.text.push('\u{FFFD}');
                    rest = &tail[bad..];
                }
            }
        }
        if !self.started && !self.text.is_empty() {
            self.started = true;
            if self.text.starts_with('\u{FEFF}') {
                self.text.remove(0);
            }
        }
        self.scan()?;
        Ok(self.has_content())
    }

    /// The stream ended: its last line may have no newline.
    pub fn finish(&mut self) -> Result<(), String> {
        if self.text.is_empty() {
            return Ok(());
        }
        self.text.push('\n');
        self.scan()
    }

    fn scan(&mut self) -> Result<(), String> {
        let text = std::mem::take(&mut self.text);
        let state = scan_sse_buffer(Value::String(text), &mut self.state)?;
        self.text = state["pending"].as_str().unwrap_or("").to_owned();
        Ok(())
    }

    fn field(&self, name: &str) -> Value {
        self.state
            .as_ref()
            .map_or(Value::Null, |state| state[name].clone())
    }

    pub fn has_content(&self) -> bool {
        self.field("sawContent") == true
    }

    pub fn finish_reason(&self) -> Value {
        self.field("finishReason")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A counter per thread would give every one of these requests the first model.
    #[test]
    fn rotation_is_shared_between_threads() {
        let models = || vec!["a/1".to_owned(), "b/2".to_owned(), "c/3".to_owned()];
        let workers: Vec<_> = (0..6)
            .map(|_| {
                std::thread::spawn(move || {
                    (0..50)
                        .map(|_| rotate(models(), "threads", "round-robin", &json!(1)).remove(0))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let firsts: Vec<String> = workers
            .into_iter()
            .flat_map(|worker| worker.join().unwrap())
            .collect();
        for model in models() {
            assert_eq!(firsts.iter().filter(|first| **first == model).count(), 100);
        }
    }

    #[test]
    fn smart_and_fusion_need_their_own_order() {
        for strategy in ["smart", "fusion"] {
            let models = vec!["a/1".to_owned(), "b/2".to_owned()];
            let run = ComboRun::new(&json!({}), models, "x", strategy, &json!(1), |_| None);
            assert!(run.is_err());
        }
    }
}
