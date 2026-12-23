//! Pure `BaseExecutor` methods from `open-sse/executors/base.js` (ADR-042).

use futures_util::stream;
use serde_json::{Map, Value, json};

fn local_response(value: Value) -> crate::transport::UpstreamResponse {
    let status = value.get("status").and_then(Value::as_u64).unwrap_or(200) as u16;
    let headers = value
        .get("headers")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or("").to_owned()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let body = value
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .as_bytes()
        .to_vec();
    crate::transport::UpstreamResponse {
        status,
        headers: crate::headers::normalize_response_headers(&headers),
        body: Box::pin(stream::once(async move { Ok(body) })),
    }
}

use crate::error::{ExecError, ExecFailure};
use crate::hooks::Hooks;
use crate::transport::Transport;

/// The common executor surface shared by base and provider implementations.
/// Inputs to one upstream execution, including the caller-owned abort signal.
#[derive(Clone, Default)]
pub struct ExecuteArgs {
    pub value: Value,
    pub signal: Option<crate::abort::AbortSignal>,
}

/// The live upstream response and the request metadata produced by the executor.
pub struct ExecuteOutput {
    pub response: crate::transport::UpstreamResponse,
    pub url: Value,
    pub headers: Value,
    pub transformed_body: Value,
}

pub trait Executor {
    /// Execute one upstream request through the injected seams.
    fn execute<'a>(
        &'a mut self,
        args: ExecuteArgs,
        hooks: &'a mut dyn Hooks,
        transport: &'a mut dyn Transport,
    ) -> futures_util::future::BoxFuture<'a, Result<ExecuteOutput, ExecFailure>>;

    /// Optional local answer, matching `beforeUpstreamFetch` in base.js.
    fn before_upstream_fetch(&self, _args: &Value) -> Option<Value> {
        None
    }
    /// Return configured upstream URLs.
    fn get_base_urls(&self) -> Value;
    /// Return the number of fallback URLs.
    fn get_fallback_count(&self) -> Value;
    /// Build the upstream URL.
    fn build_url(
        &self,
        model: Value,
        stream: Value,
        index: Value,
        credentials: Value,
    ) -> Result<Value, String>;
    /// Build upstream headers.
    fn build_headers(&self, credentials: Value, stream: Value) -> Result<Value, String>;
    /// Transform a request body.
    fn transform_request(
        &self,
        model: Value,
        body: Value,
        stream: Value,
        credentials: Value,
    ) -> Value;
    /// Decide whether a response should use a fallback.
    fn should_retry(&self, status: Value, index: Value) -> bool;
    /// Refresh credentials; the base implementation has no refresh operation.
    fn refresh_credentials<'a>(
        &'a mut self,
        _credentials: Value,
        _log: Value,
        _proxy_options: Value,
    ) -> futures_util::future::BoxFuture<'a, Result<Value, ExecFailure>> {
        Box::pin(async { Ok(Value::Null) })
    }
    /// Determine whether credentials need refresh. The source defaults `nowMs` to `Date.now()`;
    /// `None` means the caller has no clock and the shared port uses its pinned clock.
    fn needs_refresh(&self, credentials: Value, now_ms: Option<f64>) -> Result<Value, String>;
    /// Parse an upstream error.
    fn parse_error(&self, response: Value, body: Value) -> Result<Value, String>;
}

/// Which subclass the shared retry loop calls for `buildUrl`, `transformRequest`, `buildHeaders`.
#[derive(Clone, Debug, Default)]
pub enum Overrides {
    #[default]
    Base,
    Default,
    Codex(crate::codex::CodexTurn),
}

/// Constructor state and pure utility methods of `BaseExecutor`.
#[derive(Clone)]
pub struct BaseExecutor {
    pub provider: Value,
    pub config: Value,
    pub no_auth: bool,
    pub overrides: Overrides,
}

impl BaseExecutor {
    /// `new BaseExecutor(provider, config)` (base.js:12-16).
    pub fn new(provider: impl Into<String>, config: Value) -> Self {
        Self::from_value(Value::String(provider.into()), config)
    }

    /// Constructor variant retaining a non-string JavaScript provider value for optional chaining.
    pub fn from_value(provider: Value, config: Value) -> Self {
        let no_auth = nr_jsw::truthy(&nr_jsw::props::opt(&config, "noAuth"));
        Self {
            provider,
            config,
            no_auth,
            overrides: Overrides::Base,
        }
    }

    /// `getProvider()` (base.js:18-20).
    pub fn get_provider(&self) -> Value {
        self.provider.clone()
    }

    /// `getBaseUrls()` (base.js:22-24).
    pub fn get_base_urls(&self) -> Value {
        let base_urls = nr_jsw::props::opt(&self.config, "baseUrls");
        if nr_jsw::truthy(&base_urls) {
            return base_urls;
        }
        let base_url = nr_jsw::props::opt(&self.config, "baseUrl");
        if nr_jsw::truthy(&base_url) {
            return Value::Array(vec![base_url]);
        }
        Value::Array(Vec::new())
    }

    /// `getFallbackCount()` (base.js:26-28).
    pub fn get_fallback_count(&self) -> Value {
        let urls = self.get_base_urls();
        let length = nr_jsw::props::opt(&urls, "length");
        if nr_jsw::truthy(&length) {
            length
        } else {
            json!(1)
        }
    }

    /// `buildUrl(model, stream, urlIndex, credentials)` (base.js:30-44).
    pub fn build_url(
        &self,
        _model: Value,
        _stream: Value,
        url_index: Value,
        credentials: Value,
    ) -> Result<Value, String> {
        if let Some(provider) = self.provider.as_str() {
            if provider.starts_with("openai-compatible-") {
                let base = nr_jsw::props::opt(
                    &nr_jsw::props::opt(&credentials, "providerSpecificData"),
                    "baseUrl",
                );
                let base = if nr_jsw::truthy(&base) {
                    base
                } else {
                    Value::String(
                        nr_xlate_shared::providers_shared::merge_beta::OPENAI_COMPAT_BASE
                            .to_owned(),
                    )
                };
                let normalized = replace_trailing_slash(&base)?;
                let api_type =
                    nr_xlate_shared::services_provider::resolve_open_ai_compatible_api_type(
                        self.provider.clone(),
                        credentials,
                    )?;
                let path = if api_type == Value::String("responses".to_owned()) {
                    "/responses"
                } else {
                    "/chat/completions"
                };
                return Ok(Value::String(format!("{normalized}{path}")));
            }
            if provider.starts_with("anthropic-compatible-") {
                let base = nr_jsw::props::opt(
                    &nr_jsw::props::opt(&credentials, "providerSpecificData"),
                    "baseUrl",
                );
                let base = if nr_jsw::truthy(&base) {
                    base
                } else {
                    Value::String(
                        nr_xlate_shared::providers_shared::merge_beta::ANTHROPIC_COMPAT_BASE
                            .to_owned(),
                    )
                };
                return Ok(Value::String(format!(
                    "{}/messages",
                    replace_trailing_slash(&base)?
                )));
            }
        }
        let urls = self.get_base_urls();
        let selected = array_property(&urls, &nr_jsw::to_string(&url_index));
        if nr_jsw::truthy(&selected) {
            Ok(selected)
        } else {
            let first = array_property(&urls, "0");
            if nr_jsw::truthy(&first) {
                Ok(first)
            } else {
                Ok(nr_jsw::props::opt(&self.config, "baseUrl"))
            }
        }
    }

    /// `buildHeaders(credentials, stream)` (base.js:46-75).
    pub fn build_headers(&self, credentials: Value, stream: Value) -> Result<Value, String> {
        let initial = json!({"Content-Type": "application/json"});
        let configured = nr_jsw::props::opt(&self.config, "headers");
        let mut headers = if nr_jsw::is_undefined(&configured) {
            initial
        } else {
            nr_jsw::spread(&initial, &configured)
        };
        let anthropic = self
            .provider
            .as_str()
            .is_some_and(|p| p.starts_with("anthropic-compatible-"));
        if anthropic {
            let api_key = nr_jsw::props::get(&credentials, "apiKey")?;
            if nr_jsw::truthy(&api_key) {
                set_obj(&mut headers, "x-api-key", api_key);
            } else {
                let token = nr_jsw::props::get(&credentials, "accessToken")?;
                if nr_jsw::truthy(&token) {
                    set_obj(
                        &mut headers,
                        "Authorization",
                        Value::String(format!("Bearer {}", nr_jsw::to_string(&token))),
                    );
                }
            }
            let version = nr_jsw::props::opt(&headers, "anthropic-version");
            if !nr_jsw::truthy(&version) {
                set_obj(&mut headers, "anthropic-version", json!("2023-06-01"));
            }
        } else {
            let token = nr_jsw::props::get(&credentials, "accessToken")?;
            if nr_jsw::truthy(&token) {
                set_obj(
                    &mut headers,
                    "Authorization",
                    Value::String(format!("Bearer {}", nr_jsw::to_string(&token))),
                );
            } else {
                let key = nr_jsw::props::get(&credentials, "apiKey")?;
                if nr_jsw::truthy(&key) {
                    set_obj(
                        &mut headers,
                        "Authorization",
                        Value::String(format!("Bearer {}", nr_jsw::to_string(&key))),
                    );
                }
            }
        }
        if nr_jsw::truthy(&stream) {
            set_obj(&mut headers, "Accept", json!("text/event-stream"));
        }
        Ok(headers)
    }

    /// `transformRequest(model, body, stream, credentials)` (base.js:78-81).
    pub fn transform_request(
        &self,
        _model: Value,
        body: Value,
        _stream: Value,
        _credentials: Value,
    ) -> Value {
        body
    }

    /// `shouldRetry(status, urlIndex)` (base.js:83-85).
    pub fn should_retry(&self, status: Value, url_index: Value) -> bool {
        status == json!(429)
            && nr_jsw::to_number(&url_index) + 1.0 < nr_jsw::to_number(&self.get_fallback_count())
    }

    /// `needsRefresh(credentials)` with an optional pinned clock supplied by the caller.
    pub fn needs_refresh(&self, credentials: Value, now_ms: Option<f64>) -> Result<Value, String> {
        nr_xlate_shared::services_oauth_credential_manager::should_refresh_credentials(
            self.provider.clone(),
            credentials,
            now_ms.map(Value::from),
        )
    }

    /// `refreshCredentials` is a no-op on the base executor.
    pub fn refresh_credentials<'a>(
        &'a mut self,
        _credentials: Value,
        _log: Value,
        _proxy_options: Value,
    ) -> futures_util::future::BoxFuture<'a, Result<Value, ExecFailure>> {
        Box::pin(async { Ok(Value::Null) })
    }

    /// `parseError(response, bodyText)` (base.js:96-98).
    pub fn parse_error(&self, response: Value, body_text: Value) -> Result<Value, String> {
        let status = nr_jsw::props::get(&response, "status")?;
        let message = if nr_jsw::truthy(&body_text) {
            body_text
        } else {
            Value::String(format!("HTTP {}", nr_jsw::to_string(&status)))
        };
        let mut out = Map::new();
        out.insert("status".to_owned(), status);
        out.insert("message".to_owned(), message);
        Ok(Value::Object(out))
    }
}

/// Retry constants from `open-sse/config/runtimeConfig.js:130-151`.
pub(crate) fn retry_config(config: &Value) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("429".into(), json!({"attempts": 0, "delayMs": 0}));
    out.insert("502".into(), json!({"attempts": 3, "delayMs": 3000}));
    out.insert("503".into(), json!({"attempts": 3, "delayMs": 2000}));
    out.insert("504".into(), json!({"attempts": 2, "delayMs": 3000}));
    let retry = nr_jsw::props::opt(config, "retry");
    if let Some(overrides) = retry.as_object() {
        for (key, value) in overrides {
            out.insert(key.clone(), value.clone());
        }
    }
    out
}

pub(crate) fn resolve_retry_entry(entry: Option<&Value>) -> (f64, f64) {
    let Some(entry) = entry else {
        return (0.0, 2000.0);
    };
    if entry.is_null() || nr_jsw::is_undefined(entry) {
        return (0.0, 2000.0);
    }
    if let Some(number) = entry.as_f64() {
        return (number, 2000.0);
    }
    let attempts = nr_jsw::props::opt(entry, "attempts");
    let delay = nr_jsw::props::opt(entry, "delayMs");
    (
        if nr_jsw::truthy(&attempts) {
            nr_jsw::to_number(&attempts)
        } else {
            0.0
        },
        if !nr_jsw::is_undefined(&delay) && !delay.is_null() {
            nr_jsw::to_number(&delay)
        } else {
            2000.0
        },
    )
}

pub(crate) fn js_seconds(ms: f64) -> String {
    nr_jsw::number_to_string(ms / 1000.0)
}

/// `replace_trailing_slash` retains JavaScript's string method failure.
fn replace_trailing_slash(value: &Value) -> Result<String, String> {
    let Value::String(value) = value else {
        return Err("TypeError: baseUrl.replace is not a function".to_owned());
    };
    Ok(value.strip_suffix('/').unwrap_or(value).to_owned())
}

/// `urls[key]`: an array has own properties only for canonical numeric index strings. Other
/// values retain `props::opt` semantics (`baseUrls` may itself be an object in the source).
fn array_property(urls: &Value, key: &str) -> Value {
    if let Value::Array(values) = urls {
        if let Ok(index) = key.parse::<usize>()
            && index.to_string() == key
        {
            return values.get(index).cloned().unwrap_or_else(nr_jsw::undefined);
        }
        return nr_jsw::undefined();
    }
    nr_jsw::props::opt(urls, key)
}

fn set_obj(object: &mut Value, key: &str, value: Value) {
    if let Value::Object(map) = object {
        map.insert(key.to_owned(), value);
    }
}

impl Executor for BaseExecutor {
    fn execute<'a>(
        &'a mut self,
        args: ExecuteArgs,
        hooks: &'a mut dyn Hooks,
        transport: &'a mut dyn Transport,
    ) -> futures_util::future::BoxFuture<'a, Result<ExecuteOutput, ExecFailure>> {
        Box::pin(async move {
            let caller_signal = args.signal.clone();
            let args = args.value;
            let model = nr_jsw::props::opt(&args, "model");
            // base.js:130 passes the same `body` object to every attempt; the default.js
            // transform can leave edits on it, so the loop keeps one mutable copy.
            let mut body = nr_jsw::props::opt(&args, "body");
            let stream = nr_jsw::props::opt(&args, "stream");
            let credentials = nr_jsw::props::opt(&args, "credentials");
            let proxy = nr_jsw::props::opt(&args, "proxyOptions");
            let overrides = nr_jsw::props::opt(&args, "providerOverrides");
            let fallback_count = self.get_fallback_count().as_u64().unwrap_or(1) as usize;
            let retry_config = retry_config(&self.config);
            let mut attempts = vec![0u64; fallback_count];
            let mut fresh = vec![false; fallback_count];
            let mut last_error: Option<ExecError> = None;
            let mut last_status = 0u16;
            let mut url_index = 0usize;
            while url_index < fallback_count {
                // base.js:129-131 calls `this.buildUrl/transformRequest/buildHeaders`: for a
                // subclass those are its overrides.
                let build_url = match self.overrides {
                    Overrides::Base => BaseExecutor::build_url,
                    Overrides::Default => crate::default::default_build_url,
                    Overrides::Codex(_) => crate::codex::request::build_url,
                };
                let url = build_url(
                    self,
                    model.clone(),
                    stream.clone(),
                    json!(url_index),
                    credentials.clone(),
                )?;
                let transformed = match self.overrides {
                    Overrides::Base => body.clone(),
                    Overrides::Default => crate::default::default_transform_request(
                        self,
                        model.clone(),
                        &mut body,
                        stream.clone(),
                        credentials.clone(),
                    ),
                    Overrides::Codex(_) => {
                        crate::codex::request::transform_request(
                            self,
                            &model,
                            &mut body,
                            &credentials,
                            hooks,
                        )?;
                        body.clone()
                    }
                };
                let mut headers = match self.overrides {
                    Overrides::Base => self.build_headers(credentials.clone(), stream.clone())?,
                    Overrides::Default => crate::default::default_build_headers(
                        self,
                        credentials.clone(),
                        stream.clone(),
                        hooks,
                        &model,
                        &transformed,
                    )?,
                    Overrides::Codex(_) => crate::codex::request::build_headers(
                        self,
                        credentials.clone(),
                        stream.clone(),
                        &model,
                        &transformed,
                    )?,
                };
                if let Some(extra) = overrides.get("headers").and_then(Value::as_object)
                    && let Some(map) = headers.as_object_mut()
                {
                    for (key, value) in extra {
                        map.insert(key.clone(), value.clone());
                    }
                }
                if let Some(local) = self.before_upstream_fetch(&json!({
                    // Mirrors base.js: beforeUpstreamFetch(transformedBody, { model, body, stream, credentials, url }).
                    "transformedBody": transformed,
                    "model": model,
                    "body": body,
                    "stream": stream,
                    "credentials": credentials,
                    "url": url,
                })) {
                    return Ok(ExecuteOutput {
                        response: local_response(local),
                        url,
                        headers,
                        transformed_body: transformed,
                    });
                }
                let timeout = nr_jsw::props::opt(&self.config, "timeoutMs");
                let timeout_ms = if nr_jsw::truthy(&timeout) {
                    nr_jsw::to_number(&timeout)
                } else {
                    60_000.0
                };
                let connect = crate::abort::AbortController::new();
                let connect_signal = connect.signal();
                let timer = hooks.set_timer(
                    timeout_ms,
                    Box::new({
                        let connect = connect.clone();
                        move || {
                            connect.abort(ExecError::error(format!(
                                "Upstream did not send response headers within {timeout_ms} ms"
                            )))
                        }
                    }),
                );
                let caller_signal = caller_signal
                    .clone()
                    .unwrap_or_else(|| connect_signal.clone());
                let merged = if caller_signal.id() != connect_signal.id() {
                    crate::abort::AbortSignal::any(&[caller_signal, connect_signal.clone()])
                } else {
                    connect_signal.clone()
                };
                let body_str = nr_jsw::stringify(&transformed);
                let t0 = hooks.now_ms();
                hooks.dbg(
                    "FETCH",
                    &format!(
                        "{} → {} | body={}B | connectTimeout={}ms",
                        nr_jsw::to_string(&self.provider).to_uppercase(),
                        nr_jsw::to_string(&url),
                        body_str.encode_utf16().count(),
                        nr_jsw::number_to_string(timeout_ms)
                    ),
                );
                let proxy_options = if fresh[url_index] {
                    let mut p = proxy.as_object().cloned().unwrap_or_default();
                    p.insert("forceFreshSocket".to_owned(), json!(true));
                    Value::Object(p)
                } else {
                    proxy.clone()
                };
                let request = crate::transport::UpstreamRequest {
                    method: "POST".to_owned(),
                    url: nr_jsw::to_string(&url),
                    headers: crate::headers::object_entries(&headers),
                    body: Some(body_str),
                    signal: merged.clone(),
                    proxy_options,
                    direct_fetch: nr_jsw::truthy(&nr_jsw::props::opt(&args, "directFetch")),
                };
                let fetched = transport.fetch(request).await;
                hooks.clear_timer(timer);
                match fetched {
                    Ok(response) => {
                        let status = response.status;
                        let ct = response.header("content-type").unwrap_or("").to_owned();
                        let cl = response.header("content-length").unwrap_or("?").to_owned();
                        let ttft = (hooks.now_ms() - t0) as i64;
                        hooks.dbg(
                            "FETCH",
                            &format!(
                                "{} ← {} | ttft={}ms | ct={} | cl={}",
                                nr_jsw::to_string(&self.provider).to_uppercase(),
                                status,
                                ttft,
                                ct,
                                cl
                            ),
                        );
                        let (max_attempts, delay_ms) =
                            resolve_retry_entry(retry_config.get(&status.to_string()));
                        if max_attempts > attempts[url_index] as f64 && max_attempts > 0.0 {
                            attempts[url_index] += 1;
                            hooks.log(
                                "debug",
                                "RETRY",
                                &format!(
                                    "status {status} retry {}/{} after {}s",
                                    attempts[url_index],
                                    nr_jsw::number_to_string(max_attempts),
                                    js_seconds(delay_ms)
                                ),
                            );
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            hooks.set_timer(
                                delay_ms,
                                Box::new(move || {
                                    let _ = tx.send(());
                                }),
                            );
                            let _ = rx.await;
                            if status == 502 {
                                fresh[url_index] = true;
                            }
                            continue;
                        }
                        if self.should_retry(json!(status), json!(url_index))
                            && url_index + 1 < fallback_count
                        {
                            last_status = status;
                            hooks.log(
                                "debug",
                                "RETRY",
                                &format!(
                                    "{status} on {}, trying fallback {}",
                                    nr_jsw::to_string(&url),
                                    url_index + 1
                                ),
                            );
                            url_index += 1;
                            continue;
                        }
                        return Ok(ExecuteOutput {
                            response,
                            url,
                            headers,
                            transformed_body: transformed,
                        });
                    }
                    Err(mut error) => {
                        let is_connect_timeout = connect_signal.aborted()
                            && merged.reason_with_origin().map(|(origin, _)| origin)
                                == connect_signal
                                    .reason_with_origin()
                                    .map(|(origin, _)| origin);
                        if is_connect_timeout {
                            error = connect_signal.reason().unwrap_or(error);
                        }
                        last_error = Some(error.clone());
                        hooks.dbg(
                            "FETCH",
                            &format!(
                                "{} ✖ {}: {}{}",
                                nr_jsw::to_string(&self.provider).to_uppercase(),
                                error.name,
                                error.message,
                                if is_connect_timeout {
                                    " (connect timeout)"
                                } else {
                                    ""
                                }
                            ),
                        );
                        if error.name == "AbortError" && !is_connect_timeout {
                            return Err(error.into());
                        }
                        let (max_attempts, delay_ms) = resolve_retry_entry(retry_config.get("502"));
                        if max_attempts > attempts[url_index] as f64 && max_attempts > 0.0 {
                            attempts[url_index] += 1;
                            fresh[url_index] = true;
                            hooks.log(
                                "debug",
                                "RETRY",
                                &format!(
                                    "network \"{}\" retry {}/{} after {}s",
                                    error.message,
                                    attempts[url_index],
                                    nr_jsw::number_to_string(max_attempts),
                                    js_seconds(delay_ms)
                                ),
                            );
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            hooks.set_timer(
                                delay_ms,
                                Box::new(move || {
                                    let _ = tx.send(());
                                }),
                            );
                            let _ = rx.await;
                            continue;
                        }
                        if url_index + 1 < fallback_count {
                            hooks.log(
                                "debug",
                                "RETRY",
                                &format!(
                                    "Error on {}, trying fallback {}",
                                    nr_jsw::to_string(&url),
                                    url_index + 1
                                ),
                            );
                            url_index += 1;
                            continue;
                        }
                        return Err(error.into());
                    }
                }
            }
            Err(last_error
                .unwrap_or_else(|| {
                    ExecError::error(format!(
                        "All {fallback_count} URLs failed with status {last_status}"
                    ))
                })
                .into())
        })
    }

    fn get_base_urls(&self) -> Value {
        self.get_base_urls()
    }
    fn get_fallback_count(&self) -> Value {
        self.get_fallback_count()
    }
    fn build_url(
        &self,
        model: Value,
        stream: Value,
        index: Value,
        credentials: Value,
    ) -> Result<Value, String> {
        self.build_url(model, stream, index, credentials)
    }
    fn build_headers(&self, credentials: Value, stream: Value) -> Result<Value, String> {
        self.build_headers(credentials, stream)
    }
    fn transform_request(
        &self,
        model: Value,
        body: Value,
        stream: Value,
        credentials: Value,
    ) -> Value {
        self.transform_request(model, body, stream, credentials)
    }
    fn should_retry(&self, status: Value, index: Value) -> bool {
        self.should_retry(status, index)
    }
    fn needs_refresh(&self, credentials: Value, now_ms: Option<f64>) -> Result<Value, String> {
        BaseExecutor::needs_refresh(self, credentials, now_ms)
    }
    fn parse_error(&self, response: Value, body: Value) -> Result<Value, String> {
        self.parse_error(response, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn constructor_keeps_provider_config_and_no_auth() {
        let executor = BaseExecutor::new("test", json!({ "noAuth": true }));
        assert_eq!(executor.provider, json!("test"));
        assert!(executor.no_auth);
    }

    #[test]
    fn empty_base_urls_is_truthy_and_fallback_count_is_one() {
        let executor = BaseExecutor::new("test", json!({ "baseUrls": [], "baseUrl": "fallback" }));
        assert_eq!(executor.get_base_urls(), json!([]));
        assert_eq!(executor.get_fallback_count(), json!(1));
    }

    #[test]
    fn build_url_removes_one_trailing_slash() {
        let executor = BaseExecutor::new("openai-compatible-test", json!({}));
        assert_eq!(
            executor
                .build_url(
                    json!("m"),
                    json!(false),
                    json!(0),
                    json!({"providerSpecificData":{"baseUrl":"https://x//"}})
                )
                .expect("URL"),
            json!("https://x//chat/completions")
        );
    }

    #[test]
    fn ordinary_provider_reads_the_selected_base_urls_element() {
        let executor = BaseExecutor::new(
            "test",
            json!({"baseUrls":["https://first", "https://selected"], "baseUrl":"https://fallback"}),
        );
        assert_eq!(
            executor
                .build_url(json!("m"), json!(false), json!(1), json!({}))
                .expect("URL"),
            json!("https://selected")
        );
    }

    #[test]
    fn a_non_string_custom_compat_base_url_throws_at_replace() {
        let executor = BaseExecutor::new("openai-compatible-test", json!({}));
        let error = executor
            .build_url(
                json!("m"),
                json!(false),
                json!(0),
                json!({"providerSpecificData":{"baseUrl":42}}),
            )
            .expect_err("number has no replace method");
        assert_eq!(error, "TypeError: baseUrl.replace is not a function");
    }

    #[test]
    fn headers_spread_overwrites_without_moving_content_type_and_stream_false_has_no_accept() {
        let executor = BaseExecutor::new(
            "test",
            json!({"headers":{"Content-Type":"text/plain","X-Test":"yes"}}),
        );
        let headers = executor
            .build_headers(json!({}), json!(false))
            .expect("headers");
        assert_eq!(
            nr_jsw::stringify(&headers),
            r#"{"Content-Type":"text/plain","X-Test":"yes"}"#
        );
    }

    #[test]
    fn parse_error_uses_http_fallback_for_falsy_body() {
        let executor = BaseExecutor::new("test", json!({}));
        assert_eq!(
            executor
                .parse_error(json!({"status": 500}), json!(""))
                .expect("error"),
            json!({"status":500,"message":"HTTP 500"})
        );
    }

    #[test]
    fn needs_refresh_is_false_without_credentials() {
        let executor = BaseExecutor::new("openai", json!({}));
        assert_eq!(
            executor
                .needs_refresh(json!({"apiKey":"sk-test-key"}), None)
                .unwrap(),
            json!(false)
        );
    }

    #[test]
    fn needs_refresh_is_true_for_an_expired_token() {
        let executor = BaseExecutor::new("openai", json!({}));
        assert_eq!(
            executor
                .needs_refresh(
                    json!({"expiresAt":"2000-01-01T00:00:00.000Z"}),
                    Some(1_700_000_000_000.0)
                )
                .unwrap(),
            json!(true)
        );
    }

    #[tokio::test]
    async fn refresh_credentials_returns_null() {
        let mut executor = BaseExecutor::new("openai", json!({}));
        assert_eq!(
            executor
                .refresh_credentials(json!({}), json!(null), json!(null))
                .await
                .unwrap(),
            json!(null)
        );
    }

    use crate::hooks::{OnFire, Rng};
    use crate::transport::{BodyStream, UpstreamRequest, UpstreamResponse};
    use futures_util::stream;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll, Waker};

    struct PendingTimer {
        id: u64,
        due_ms: f64,
        fire: OnFire,
    }

    struct TestHooks {
        clock: f64,
        next_id: u64,
        rng: Rng,
        lines: Arc<Mutex<Vec<(String, String, String)>>>,
        pending: Arc<Mutex<Vec<PendingTimer>>>,
    }

    impl TestHooks {
        fn new() -> Self {
            Self {
                clock: 1_700_000_000_000.0,
                next_id: 1,
                rng: Rng::new(1),
                lines: Arc::new(Mutex::new(Vec::new())),
                pending: Arc::new(Mutex::new(Vec::new())),
            }
        }
        fn fire_pending(pending_list: &Arc<Mutex<Vec<PendingTimer>>>) -> bool {
            let mut pending = pending_list.lock().unwrap();
            if pending.is_empty() {
                return false;
            }
            let index = (0..pending.len())
                .min_by(|&a, &b| {
                    pending[a]
                        .due_ms
                        .partial_cmp(&pending[b].due_ms)
                        .unwrap()
                        .then_with(|| pending[a].id.cmp(&pending[b].id))
                })
                .unwrap();
            let timer = pending.remove(index);
            drop(pending);
            (timer.fire)();
            true
        }
    }

    impl Hooks for TestHooks {
        fn now_ms(&mut self) -> f64 {
            let now = self.clock;
            self.clock += 1.0;
            now
        }
        fn dbg(&mut self, tag: &str, msg: &str) {
            self.lines
                .lock()
                .unwrap()
                .push(("dbg".into(), tag.into(), msg.into()));
        }
        fn log(&mut self, level: &str, tag: &str, msg: &str) {
            self.lines
                .lock()
                .unwrap()
                .push((level.into(), tag.into(), msg.into()));
        }
        fn random_uuid(&mut self) -> String {
            self.rng.uuid_v4()
        }
        fn tls_ready(&mut self) -> bool {
            false
        }
        fn set_timer(&mut self, ms: f64, on_fire: OnFire) -> u64 {
            let id = self.next_id;
            self.next_id += 1;
            self.pending.lock().unwrap().push(PendingTimer {
                id,
                due_ms: self.clock + ms,
                fire: on_fire,
            });
            id
        }
        fn clear_timer(&mut self, id: u64) {
            self.pending.lock().unwrap().retain(|timer| timer.id != id);
        }
        fn sleep(&mut self, ms: f64) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
            let (tx, rx) = tokio::sync::oneshot::channel();
            self.set_timer(
                ms,
                Box::new(move || {
                    let _ = tx.send(());
                }),
            );
            Box::pin(async move {
                let _ = rx.await;
            })
        }
    }

    struct ScriptTransport {
        steps: Vec<Result<u16, ExecError>>,
        hang_until_abort: bool,
        requests: Arc<Mutex<Vec<UpstreamRequest>>>,
    }

    impl ScriptTransport {
        fn new(steps: Vec<Result<u16, ExecError>>, hang_until_abort: bool) -> Self {
            Self {
                steps,
                hang_until_abort,
                requests: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    impl Transport for ScriptTransport {
        fn supports(&self, _request: &UpstreamRequest) -> Result<(), String> {
            Ok(())
        }
        fn fetch(
            &mut self,
            request: UpstreamRequest,
        ) -> Pin<Box<dyn Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>>
        {
            self.requests.lock().unwrap().push(request.clone());
            let step = if self.steps.is_empty() {
                Ok(200)
            } else {
                self.steps.remove(0)
            };
            if self.hang_until_abort {
                let signal = request.signal;
                return Box::pin(async move {
                    signal.wait_aborted().await;
                    Err(signal
                        .reason()
                        .unwrap_or_else(|| ExecError::abort("aborted")))
                });
            }
            Box::pin(async move {
                match step {
                    Ok(status) => Ok(UpstreamResponse {
                        status,
                        headers: vec![("content-type".into(), "application/json".into())],
                        body: Box::pin(stream::once(async { Ok(b"ok".to_vec()) })) as BodyStream,
                    }),
                    Err(error) => Err(error),
                }
            })
        }
    }

    async fn drive<E: Executor>(
        executor: &mut E,
        args: ExecuteArgs,
        hooks: &mut TestHooks,
        transport: &mut ScriptTransport,
    ) -> Result<ExecuteOutput, ExecFailure> {
        let pending = hooks.pending.clone();
        let mut future = executor.execute(args, hooks, transport);
        loop {
            let waker = Waker::noop();
            let mut cx = Context::from_waker(waker);
            match Pin::new(&mut future).poll(&mut cx) {
                Poll::Ready(result) => return result,
                Poll::Pending => assert!(
                    TestHooks::fire_pending(&pending),
                    "deadlock: execute future is pending with no pending timer"
                ),
            }
        }
    }

    struct LocalExecutor(BaseExecutor);
    impl Executor for LocalExecutor {
        fn execute<'a>(
            &'a mut self,
            args: ExecuteArgs,
            hooks: &'a mut dyn Hooks,
            transport: &'a mut dyn Transport,
        ) -> futures_util::future::BoxFuture<'a, Result<ExecuteOutput, ExecFailure>> {
            if let Some(local) = self.before_upstream_fetch(&args.value) {
                let url = self
                    .0
                    .build_url(
                        nr_jsw::props::opt(&args.value, "model"),
                        nr_jsw::props::opt(&args.value, "stream"),
                        json!(0),
                        nr_jsw::props::opt(&args.value, "credentials"),
                    )
                    .unwrap();
                let headers = self
                    .0
                    .build_headers(
                        nr_jsw::props::opt(&args.value, "credentials"),
                        nr_jsw::props::opt(&args.value, "stream"),
                    )
                    .unwrap();
                return Box::pin(async move {
                    Ok(ExecuteOutput {
                        response: local_response(local),
                        url,
                        headers,
                        transformed_body: nr_jsw::props::opt(&args.value, "body"),
                    })
                });
            }
            self.0.execute(args, hooks, transport)
        }
        fn before_upstream_fetch(&self, _args: &Value) -> Option<Value> {
            Some(json!({"status": 200, "body": "local"}))
        }
        fn get_base_urls(&self) -> Value {
            self.0.get_base_urls()
        }
        fn get_fallback_count(&self) -> Value {
            self.0.get_fallback_count()
        }
        fn build_url(&self, m: Value, s: Value, i: Value, c: Value) -> Result<Value, String> {
            self.0.build_url(m, s, i, c)
        }
        fn build_headers(&self, c: Value, s: Value) -> Result<Value, String> {
            self.0.build_headers(c, s)
        }
        fn transform_request(&self, m: Value, b: Value, s: Value, c: Value) -> Value {
            self.0.transform_request(m, b, s, c)
        }
        fn should_retry(&self, s: Value, i: Value) -> bool {
            self.0.should_retry(s, i)
        }
        fn refresh_credentials<'a>(
            &'a mut self,
            c: Value,
            log: Value,
            proxy_options: Value,
        ) -> futures_util::future::BoxFuture<'a, Result<Value, ExecFailure>> {
            self.0.refresh_credentials(c, log, proxy_options)
        }
        fn needs_refresh(&self, c: Value, now_ms: Option<f64>) -> Result<Value, String> {
            self.0.needs_refresh(c, now_ms)
        }
        fn parse_error(&self, r: Value, b: Value) -> Result<Value, String> {
            self.0.parse_error(r, b)
        }
    }

    fn args() -> ExecuteArgs {
        ExecuteArgs {
            value: json!({"model":"m", "body": {"messages": []}, "stream": false, "credentials": {}}),
            signal: None,
        }
    }
    fn retry_lines(hooks: &TestHooks) -> Vec<String> {
        hooks
            .lines
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, tag, _)| tag == "RETRY")
            .map(|(_, _, msg)| msg.clone())
            .collect()
    }

    #[tokio::test]
    async fn try_retry_stops_at_attempts() {
        let mut executor = BaseExecutor::new(
            "t",
            json!({"baseUrl":"http://u.test","retry":{"502":{"attempts":3,"delayMs":0}}}),
        );
        let mut hooks = TestHooks::new();
        let mut transport = ScriptTransport::new(vec![Ok(502), Ok(502), Ok(502), Ok(200)], false);
        let output = drive(&mut executor, args(), &mut hooks, &mut transport)
            .await
            .expect("result");
        assert_eq!(output.response.status, 200);
        assert_eq!(
            retry_lines(&hooks),
            vec![
                "status 502 retry 1/3 after 0s",
                "status 502 retry 2/3 after 0s",
                "status 502 retry 3/3 after 0s"
            ]
        );
    }

    #[tokio::test]
    async fn connect_timeout_is_a_retryable_network_error() {
        let mut executor = BaseExecutor::new(
            "t",
            json!({"baseUrl":"http://u.test","timeoutMs":5,"retry":{"502":{"attempts":0}}}),
        );
        let mut hooks = TestHooks::new();
        let mut transport = ScriptTransport::new(vec![], true);
        match drive(&mut executor, args(), &mut hooks, &mut transport).await {
            Err(ExecFailure::Thrown(e)) => {
                assert_eq!(e.name, "Error");
                assert!(
                    e.message
                        .starts_with("Upstream did not send response headers within 5 ms")
                );
            }
            _ => panic!("unexpected result"),
        }
        assert!(
            hooks
                .lines
                .lock()
                .unwrap()
                .iter()
                .any(|(_, _, msg)| msg.contains(" (connect timeout)"))
        );
    }

    #[tokio::test]
    async fn abort_error_is_rethrown_without_retry() {
        let mut executor = BaseExecutor::new(
            "t",
            json!({"baseUrl":"http://u.test","retry":{"502":{"attempts":3}}}),
        );
        let mut hooks = TestHooks::new();
        let mut transport = ScriptTransport::new(vec![Err(ExecError::abort("x"))], false);
        match drive(&mut executor, args(), &mut hooks, &mut transport).await {
            Err(ExecFailure::Thrown(e)) => {
                assert_eq!(e.name, "AbortError");
                assert_eq!(e.message, "x");
            }
            _ => panic!("unexpected result"),
        }
        assert!(retry_lines(&hooks).is_empty());
    }

    #[tokio::test]
    async fn fallback_moves_to_the_next_base_url() {
        let mut executor = BaseExecutor::new(
            "t",
            json!({"baseUrls":["http://first.test","http://second.test"]}),
        );
        let mut hooks = TestHooks::new();
        let mut transport = ScriptTransport::new(vec![Ok(429), Ok(200)], false);
        let output = drive(&mut executor, args(), &mut hooks, &mut transport)
            .await
            .expect("result");
        assert_eq!(output.url, json!("http://second.test"));
        assert_eq!(
            retry_lines(&hooks),
            vec!["429 on http://first.test, trying fallback 1"]
        );
    }

    #[tokio::test]
    async fn provider_override_headers_are_assigned_in_place() {
        let mut executor = BaseExecutor::new(
            "t",
            json!({"baseUrl":"http://u.test","headers":{"Content-Type":"application/json","X-A":"1"}}),
        );
        let mut value = args().value;
        value["providerOverrides"] = json!({"headers":{"X-A":"2","X-B":"3"}});
        let mut hooks = TestHooks::new();
        let mut transport = ScriptTransport::new(vec![Ok(200)], false);
        drive(
            &mut executor,
            ExecuteArgs {
                value,
                signal: None,
            },
            &mut hooks,
            &mut transport,
        )
        .await
        .expect("result");
        assert_eq!(
            transport.requests.lock().unwrap()[0].headers,
            vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-A".into(), "2".into()),
                ("X-B".into(), "3".into())
            ]
        );
    }

    #[tokio::test]
    async fn before_upstream_fetch_local_answer_skips_fetch() {
        let mut executor =
            LocalExecutor(BaseExecutor::new("t", json!({"baseUrl":"http://u.test"})));
        let mut hooks = TestHooks::new();
        let mut transport = ScriptTransport::new(vec![Ok(200)], false);
        drive(&mut executor, args(), &mut hooks, &mut transport)
            .await
            .expect("result");
        assert!(transport.requests.lock().unwrap().is_empty());
        assert!(
            !hooks
                .lines
                .lock()
                .unwrap()
                .iter()
                .any(|(_, tag, _)| tag == "FETCH")
        );
    }
}
