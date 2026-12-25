//! `open-sse/executors/codex.js`: the Codex executor (OpenAI Responses over a ChatGPT login).
//!
//! `request` holds what runs before the upstream call (`transformRequest`, `buildHeaders`,
//! `buildUrl`), `bootstrap` holds the start of the answer until it can be committed, and this
//! file joins them. The shared retry loop of `base.rs` calls `request` through
//! `Overrides::Codex`.

pub mod bootstrap;
pub mod data;
pub mod request;

use bootstrap::{Overload, Peek};
use futures_util::future::BoxFuture;
use futures_util::stream;
use nr_jsw::props::opt;
use nr_jsw::{is_undefined, number_to_string, to_number, truthy};
use serde_json::{Value, json};

use crate::base::{
    BaseExecutor, ExecuteArgs, ExecuteOutput, Executor, Overrides, js_seconds, resolve_retry_entry,
    retry_config,
};
use crate::error::ExecFailure;
use crate::headers::normalize_response_headers;
use crate::hooks::Hooks;
use crate::transport::{Transport, UpstreamResponse};

const SERVICE_UNAVAILABLE: u16 = 503;
const GATEWAY_TIMEOUT: u16 = 504;
/// `ResponsesJsonIdleTimeoutError`'s message.
const IDLE_TIMEOUT_MESSAGE: &str = "Upstream Responses stream stalled while preparing JSON";

/// The two fields the source keeps on the executor instance between its methods.
#[derive(Clone, Debug, Default)]
pub struct CodexTurn {
    /// `this._currentSessionId`.
    pub session_id: Option<String>,
    /// `this._isCompact`, read by `buildUrl` BEFORE `transformRequest` sets it (base.js:130).
    pub is_compact: bool,
}

pub struct CodexExecutor {
    pub base: BaseExecutor,
}

impl Default for CodexExecutor {
    fn default() -> Self {
        let config = nr_xlate_shared::providers_registry::provider("codex");
        let mut base = BaseExecutor::new("codex", config);
        base.overrides = Overrides::Codex(CodexTurn::default());
        Self { base }
    }
}

impl CodexExecutor {
    /// codex.js:352-362: the start line and the images.
    async fn prepare(
        &self,
        body: &mut Value,
        hooks: &mut dyn Hooks,
        transport: &mut dyn Transport,
    ) -> Result<(), ExecFailure> {
        let images = request::count_images(body)?;
        let items = opt(body, "input").as_array().map_or(0, Vec::len);
        let session = match &self.base.overrides {
            Overrides::Codex(turn) => turn.session_id.as_deref().filter(|id| !id.is_empty()),
            _ => None,
        };
        let session = session.unwrap_or("pending");
        let text =
            format!("execute start | inputItems={items} | images={images} | sessionId={session}");
        hooks.dbg("CODEX", &text);
        if images == 0 {
            return request::prefetch_images(body, transport).await;
        }
        let started = hooks.now_ms();
        request::prefetch_images(body, transport).await?;
        let took = number_to_string(hooks.now_ms() - started);
        hooks.dbg("CODEX", &format!("prefetchImages done | {took}ms"));
        Ok(())
    }
}

/// `new Response(JSON.stringify(body), { status, headers })`.
fn json_response(status: u16, body: &Value, extra: &[(&str, &str)]) -> UpstreamResponse {
    let mut headers = vec![("content-type".to_owned(), "application/json".to_owned())];
    headers.extend(
        extra
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
    );
    let bytes = nr_jsw::stringify(body).into_bytes();
    UpstreamResponse {
        status,
        headers: normalize_response_headers(&headers),
        body: Box::pin(stream::iter([Ok(bytes)])),
    }
}

/// `codexSseErrorResponse(503, message)` (codex.js:264-275).
fn overloaded_response(message: &str) -> UpstreamResponse {
    let error = json!({"message": message, "type": "server_error", "code": "service_unavailable"});
    json_response(SERVICE_UNAVAILABLE, &json!({"error": error}), &[])
}

/// `errorResponse(504, message)` of `utils/error.js`.
fn idle_timeout_response() -> Result<UpstreamResponse, String> {
    let status = f64::from(GATEWAY_TIMEOUT);
    let message = IDLE_TIMEOUT_MESSAGE.to_owned();
    let body = nr_xlate_shared::utils_error::build_error_body(status, message)?;
    let cors = [("access-control-allow-origin", "*")];
    Ok(json_response(GATEWAY_TIMEOUT, &body, &cors))
}

impl Executor for CodexExecutor {
    fn execute<'a>(
        &'a mut self,
        args: ExecuteArgs,
        hooks: &'a mut dyn Hooks,
        transport: &'a mut dyn Transport,
    ) -> BoxFuture<'a, Result<ExecuteOutput, ExecFailure>> {
        // codex.js:352-419. An overload in a 200 stream reuses the 503 retry entry.
        Box::pin(async move {
            let mut args = args;
            let mut body = opt(&args.value, "body");
            self.prepare(&mut body, hooks, &mut *transport).await?;
            args.value["body"] = body;
            let (attempts, delay_ms) =
                resolve_retry_entry(retry_config(&self.base.config).get("503"));
            let count = opt(&opt(&args.value, "credentials"), "availableAccountCount");
            let single_account =
                !count.is_null() && !is_undefined(&count) && to_number(&count) <= 1.0;
            let buffers_json = opt(&args.value, "clientRequestedStreaming") == false;
            let has_log = truthy(&opt(&args.value, "log"));
            let warn = |hooks: &mut dyn Hooks, text: String| {
                if has_log {
                    hooks.log("warn", "RETRY", &text);
                }
            };
            let mut attempt = 0.0;
            loop {
                let mut result =
                    Executor::execute(&mut self.base, args.clone(), &mut *hooks, &mut *transport)
                        .await?;
                let found = match bootstrap::peek(result.response, buffers_json, hooks).await {
                    Peek::Commit(response) => {
                        result.response = response;
                        return Ok(result);
                    }
                    Peek::IdleTimeout => {
                        result.response = idle_timeout_response()?;
                        return Ok(result);
                    }
                    Peek::Overload(found) => found,
                };
                let Overload {
                    matched,
                    message,
                    account_fallback,
                    startup,
                } = found;
                let tried = number_to_string(attempt);
                let limit = number_to_string(attempts);
                let refusal = if startup && !single_account {
                    Some(format!(
                        "CODEX | SSE startup overload \"{message}\" → account failover"
                    ))
                } else if account_fallback {
                    Some(format!("CODEX | SSE account fallback \"{message}\""))
                } else if attempt >= attempts {
                    Some(format!(
                        "CODEX | SSE overloaded \"{matched}\" — retries exhausted ({tried}/{limit})"
                    ))
                } else {
                    None
                };
                if let Some(text) = refusal {
                    warn(hooks, text);
                    result.response = overloaded_response(&message);
                    return Ok(result);
                }
                attempt += 1.0;
                let step = format!("{}/{limit}", number_to_string(attempt));
                if has_log {
                    let wait = js_seconds(delay_ms);
                    let text = format!("CODEX | SSE \"{matched}\" retry {step} after {wait}s");
                    hooks.log("debug", "RETRY", &text);
                }
                let wait = number_to_string(delay_ms);
                let text = format!("SSE overloaded \"{matched}\" → retry {step} in {wait}ms");
                hooks.dbg("CODEX", &text);
                let (fired, wake) = tokio::sync::oneshot::channel();
                hooks.set_timer(
                    delay_ms,
                    Box::new(move || {
                        let _ = fired.send(());
                    }),
                );
                let _ = wake.await;
                // The source edits one `body` object, so the next attempt starts from its edits.
                args.value["body"] = result.transformed_body;
            }
        })
    }
    fn get_base_urls(&self) -> Value {
        self.base.get_base_urls()
    }
    fn get_fallback_count(&self) -> Value {
        self.base.get_fallback_count()
    }
    fn build_url(
        &self,
        model: Value,
        stream: Value,
        index: Value,
        credentials: Value,
    ) -> Result<Value, String> {
        self.base.build_url(model, stream, index, credentials)
    }
    fn build_headers(&self, credentials: Value, stream: Value) -> Result<Value, String> {
        request::build_headers(
            &self.base,
            credentials,
            stream,
            &nr_jsw::undefined(),
            &Value::Null,
        )
    }
    fn transform_request(
        &self,
        _model: Value,
        body: Value,
        _stream: Value,
        _credentials: Value,
    ) -> Value {
        // The live path goes through `request::transform_request`, which can throw.
        body
    }
    fn should_retry(&self, status: Value, index: Value) -> bool {
        self.base.should_retry(status, index)
    }
    fn refresh_credentials<'a>(
        &'a mut self,
        _credentials: Value,
        _log: Value,
        _proxy_options: Value,
    ) -> BoxFuture<'a, Result<Value, ExecFailure>> {
        // Unit H2. A refresh token is single use: never answer "nothing to refresh" here.
        Box::pin(async {
            Err(ExecFailure::Unsupported(
                "Codex token refresh is not ported yet".to_owned(),
            ))
        })
    }
    fn needs_refresh(&self, credentials: Value, now_ms: Option<f64>) -> Result<Value, String> {
        self.base.needs_refresh(credentials, now_ms)
    }
    fn parse_error(&self, response: Value, body: Value) -> Result<Value, String> {
        let now = nr_xlate_shared::rng::now_ms();
        match usage_limit(&response, &body, now) {
            Some(error) => Ok(error),
            None => self.base.parse_error(response, body),
        }
    }
}

/// `parseError` of codex.js:532-555: a used-up quota names the moment it resets, so the account
/// rests until then and not for a default time.
fn usage_limit(response: &Value, body: &Value, now: f64) -> Option<Value> {
    if opt(response, "status") != 429 {
        return None;
    }
    let error = opt(&nr_jsw::parse(body.as_str()?)?, "error");
    if opt(&error, "type") != "usage_limit_reached" {
        return None;
    }
    let positive = |key: &str| opt(&error, key).as_f64().filter(|value| *value > 0.0);
    let at = positive("resets_at").map(|seconds| seconds * 1000.0);
    let after = positive("resets_in_seconds").map(|seconds| now + seconds * 1000.0);
    let resets_at = at.filter(|ms| *ms > now).or(after)?;
    let message = opt(&error, "message");
    let message = if truthy(&message) { &message } else { body };
    Some(json!({"status": 429, "message": message, "resetsAtMs": nr_jsw::number(resets_at)}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_700_000_000_000.0;

    fn limit(status: u16, error: Value) -> Option<Value> {
        let body = json!({"error": error}).to_string();
        let found = usage_limit(&json!({"status": status}), &json!(body), NOW)?;
        Some(opt(&found, "resetsAtMs"))
    }

    #[test]
    fn a_used_up_quota_names_its_reset_time() {
        let kind = "usage_limit_reached";
        let at = json!({"type": kind, "resets_at": 1_700_000_100, "resets_in_seconds": 5});
        assert_eq!(limit(429, at.clone()), Some(json!(1_700_000_100_000_u64)));
        assert_eq!(limit(400, at), None);
        let past = json!({"type": kind, "resets_at": 1, "resets_in_seconds": 5});
        assert_eq!(limit(429, past), Some(json!(1_700_000_005_000_u64)));
        assert_eq!(limit(429, json!({"type": kind, "resets_at": "9"})), None);
        assert_eq!(
            limit(429, json!({"type": "other", "resets_in_seconds": 5})),
            None
        );
    }
}
