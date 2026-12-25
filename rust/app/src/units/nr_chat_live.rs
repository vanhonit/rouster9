//! Production adapters for the standalone chat core and executor seams.
//!
//! The adapters remain disconnected from the HTTP routes until the live chat glue step.

use std::collections::HashMap;
use std::env;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use nr_chat_core::seams::{
    BypassPolicy, Callbacks, ChatExecutor, CredentialRefresher, Hooks as CoreHooks, Logger,
    PendingHandle, RequestTrace, SaverClients, StreamSink, UsageStore,
};
use nr_executors::base::{ExecuteArgs, Executor};
use nr_executors::error::{ExecError, ExecFailure};
use nr_executors::hooks::{Hooks as ExecHooks, OnFire};
use nr_executors::token_refresh::refresh_provider_credentials;
use nr_executors::transport::{
    BodyStream, InlinedImages, Transport, UpstreamRequest, UpstreamResponse, read_body,
};
use serde_json::{Value, json};
use tokio::runtime::Handle;
use tokio::task::JoinHandle;

use super::super::nr_console_log as console;
use crate::db::Database;

fn random_bytes<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("OS randomness is unavailable");
    bytes
}

pub(crate) fn uuid_v4() -> String {
    let mut bytes = random_bytes::<16>();
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15]
    )
}

fn proxy_string(value: &Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(Value::as_str)
        .is_some_and(|v| !v.is_empty())
}

fn proxy_truthy(value: &Value, key: &str) -> bool {
    value
        .get(key)
        .is_some_and(|v| !v.is_null() && v != &Value::Bool(false) && v != "")
}

/// The proxy environment variables `getEnvProxyUrl` reads (`proxyFetch.js:242-256`).
const PROXY_ENV: [&str; 6] = [
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// Whether a proxy environment variable could route the request (`proxyFetch.js:509`). An
/// empty or blank value is no proxy in Node (`||` skips `""`, `normalizeProxyUrl` turns a blank
/// one into null), so only a non-blank value counts. Refusing more than Node would route is
/// safe: the request then goes to Node.
pub(super) fn env_proxy_set() -> bool {
    env_proxy_set_with(|key| env::var(key).ok())
}

fn env_proxy_set_with(read: impl Fn(&str) -> Option<String>) -> bool {
    PROXY_ENV
        .iter()
        .any(|key| read(key).is_some_and(|value| !value.trim().is_empty()))
}

/// `MITM_BYPASS_HOSTS` of `proxyFetch.js:155-161`: such hosts take Node's DNS-bypass path
/// (`proxyFetch.js:534-554`), which this transport does not port. The gate refuses them before
/// the commit point too.
pub(super) fn mitm_bypass(url: &str) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let hostname = parsed.host_str().unwrap_or_default();
    [
        "cloudcode-pa.googleapis.com",
        "daily-cloudcode-pa.googleapis.com",
        "api.individual.githubcopilot.com",
        "q.us-east-1.amazonaws.com",
        "codewhisperer.us-east-1.amazonaws.com",
        "api2.cursor.sh",
    ]
    .iter()
    .any(|host| hostname.contains(host))
}

/// ECMAScript `StrWhiteSpace` (the set `parseInt` skips): TAB..CR (U+0009-U+000D), SP, NBSP,
/// U+1680, U+2000-U+200A, LS/PS (U+2028/U+2029), U+202F, U+205F, U+3000 and BOM (U+FEFF).
/// U+0085 is NOT in the set: `parseInt("\u{0085}90000", 10)` is NaN on the original (probed).
fn is_js_str_white_space(c: char) -> bool {
    matches!(
    c,
    '\u{0009}'..='\u{000D}'
        | '\u{0020}'
        | '\u{00A0}'
        | '\u{1680}'
        | '\u{2000}'..='\u{200A}'
        | '\u{2028}'
        | '\u{2029}'
        | '\u{202F}'
        | '\u{205F}'
        | '\u{3000}'
        | '\u{FEFF}'
    )
}

/// `parseInt(raw, 10)` of `envMs` (runtimeConfig.js:38): skip the leading StrWhiteSpace, an
/// optional sign, then the longest run of ASCII decimal digits; any other character ends the
/// run (`"90000abc"` -> 90000, `"12.9"` -> 12, `"1e3"` -> 1, `"0x10"` -> 0). No digits is NaN
/// (`None`). The digit run is the mathematical integer rounded to the nearest f64 like JS
/// (Rust's f64 parse rounds the same: `"9007199254740993"` -> 9007199254740992, probed).
fn parse_int_radix_10(raw: &str) -> Option<f64> {
    let body = raw.trim_start_matches(is_js_str_white_space);
    let unsigned = body
        .strip_prefix(|c: char| c == '+' || c == '-')
        .unwrap_or(body);
    let digits = unsigned
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(unsigned.len());
    if digits == 0 {
        return None;
    }
    let sign = if body.starts_with('-') { "-" } else { "" };
    format!("{sign}{}", &unsigned[..digits]).parse::<f64>().ok()
}

/// The stall timeout `pipeWithDisconnect` arms on every upstream chunk
/// (streamingHandler.js:103-104): `PROVIDERS[provider]?.stallTimeoutMs ||
/// STREAM_STALL_TIMEOUT_MS`. The env part ports `envMs` of runtimeConfig.js:34-40 over the
/// injected `env_value` (None = unset); the registry part is the verbatim `PROVIDERS` table
/// (`nr_xlate_shared::providers_registry::provider(id)`), where only qoder / qoder-cn carry
/// `stallTimeoutMs` (120000) today. JS `||`: a truthy override wins, else the env value.
pub fn stall_timeout_ms(env_value: Option<&str>, provider: &str) -> f64 {
    const DEFAULT_MS: f64 = 360.0 * 1000.0;
    let fallback = match env_value {
        // `raw == null || raw === ""` (runtimeConfig.js:37).
        None | Some("") => DEFAULT_MS,
        // `Number.isFinite(n) && n > 0 ? n : def` (runtimeConfig.js:39): a zero or negative
        // parse goes back to the default.
        Some(raw) => parse_int_radix_10(raw)
            .filter(|n| n.is_finite() && *n > 0.0)
            .unwrap_or(DEFAULT_MS),
    };
    // An unknown provider reads as `Value::Null` (`provider(id)` keeps `PROVIDERS[id]?.x`
    // semantics) and a missing field is absent: both falsy, so the env value stands. A truthy
    // non-number `stallTimeoutMs` does not exist in the verbatim table; one would fall through.
    nr_xlate_shared::providers_registry::provider(provider)
        .get("stallTimeoutMs")
        .filter(|value| nr_jsw::truthy(value))
        .and_then(Value::as_f64)
        .unwrap_or(fallback)
}

/// `stall_timeout_ms` over the real environment: the call the handler makes per request
/// instead of a hardcoded 360_000 const, which ignored `STREAM_STALL_TIMEOUT_MS`.
pub fn live_stall_timeout_ms(provider: &str) -> f64 {
    let value = env::var("STREAM_STALL_TIMEOUT_MS").ok();
    stall_timeout_ms(value.as_deref(), provider)
}

/// Codex has fixed addresses: a test sends every https request to its fake server instead.
#[cfg(test)]
pub(in crate::units) mod tests_redirect {
    use super::{Mutex, UpstreamRequest};

    pub static TARGET: Mutex<Option<String>> = Mutex::new(None);

    pub fn apply(mut request: UpstreamRequest) -> UpstreamRequest {
        let target = TARGET.lock().expect("redirect lock").clone();
        if let Some(target) = target
            && let Ok(url) = reqwest::Url::parse(&request.url)
            && url.scheme() == "https"
        {
            request.url = format!("{target}{}", url.path());
        }
        request
    }
}

/// `fetch` joins names that differ only in letter case into one header (undici headers.js:236-253);
/// reqwest would send two lines. A provider override can create such a pair.
fn joined_headers(headers: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut joined: Vec<(String, String)> = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        let same = joined
            .iter_mut()
            .find(|(known, _)| known.eq_ignore_ascii_case(&name));
        if let Some((known, first)) = same {
            let cookie = known.eq_ignore_ascii_case("cookie");
            first.push_str(if cookie { "; " } else { ", " });
            first.push_str(&value);
        } else {
            joined.push((name, value));
        }
    }
    joined
}

/// Direct reqwest transport. `proxyFetch.js:483-590` rejects these cases before fetch.
/// Unlike Node's `fetchWithTlsFallback` (`proxyFetch.js:242-285`), rustls verification stays enabled.
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    pub fn new() -> Result<Self, String> {
        crate::outbound::through(reqwest::Client::builder().no_proxy())?
            .build()
            .map(|client| Self { client })
            .map_err(|error| error.to_string())
    }
}

impl Transport for ReqwestTransport {
    fn inline_images(
        &mut self,
        urls: Vec<String>,
        timeout_ms: u64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = InlinedImages> + Send + '_>> {
        Box::pin(async move {
            let loads = urls
                .iter()
                .map(|url| crate::remote_image::fetch(url, timeout_ms));
            Ok(futures_util::future::join_all(loads).await)
        })
    }

    fn supports(&self, request: &UpstreamRequest) -> Result<(), String> {
        let proxy = &request.proxy_options;
        if proxy.get("enabled") == Some(&Value::Bool(true))
            || proxy.get("connectionProxyEnabled") == Some(&Value::Bool(true))
            || proxy_string(proxy, "url")
            || proxy_string(proxy, "connectionProxyUrl")
            || proxy_string(proxy, "vercelRelayUrl")
            || proxy_truthy(proxy, "proxyPoolId")
            || request.direct_fetch
            || env_proxy_set()
            || mitm_bypass(&request.url)
        {
            return Err("direct transport does not support proxy routing".to_owned());
        }
        Ok(())
    }

    fn fetch(
        &mut self,
        request: UpstreamRequest,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<UpstreamResponse, ExecError>> + Send + '_>,
    > {
        Box::pin(async move {
            self.supports(&request).map_err(ExecError::error)?;
            #[cfg(test)]
            let request = tests_redirect::apply(request);
            let method = reqwest::Method::from_bytes(request.method.as_bytes())
                .map_err(|error| ExecError::error(error.to_string()))?;
            let mut builder = self.client.request(method, &request.url);
            for (name, value) in joined_headers(request.headers) {
                builder = builder.header(name, value);
            }
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            // undici rejects `fetch` with `TypeError: fetch failed` for any network failure,
            // and with `signal.reason` when the merged signal aborts (base.js:150-167).
            let signal = request.signal.clone();
            let response = tokio::select! {
                sent = builder.send() => sent.map_err(|_| ExecError::type_error("fetch failed"))?,
                () = signal.wait_aborted() => {
                    return Err(signal.reason().unwrap_or_else(|| ExecError::abort("This operation was aborted")));
                }
            };
            let status = response.status().as_u16();
            let headers = response
                .headers()
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_owned()))
                .collect::<Vec<_>>();
            // The body keeps listening to the signal, as an undici body stream does.
            let body: BodyStream = Box::pin(futures_util::stream::unfold(
                Some((response, signal)),
                |state| async move {
                    let (mut response, signal) = state?;
                    tokio::select! {
                        chunk = response.chunk() => match chunk {
                            Ok(Some(chunk)) => Some((Ok(chunk.to_vec()), Some((response, signal)))),
                            Ok(None) => None,
                            Err(_) => Some((Err(ExecError::type_error("terminated")), None)),
                        },
                        () = signal.wait_aborted() => {
                            let reason = signal
                                .reason()
                                .unwrap_or_else(|| ExecError::abort("This operation was aborted"));
                            Some((Err(reason), None))
                        }
                    }
                },
            ));
            Ok(UpstreamResponse {
                status,
                headers: nr_executors::headers::normalize_response_headers(&headers),
                body,
            })
        })
    }
}

/// Executor hooks use real time and OS randomness; unlike the recorder, UUIDs never repeat.
pub struct LiveExecHooks {
    handle: Handle,
    timers: Arc<Mutex<HashMap<u64, JoinHandle<()>>>>,
    next_timer: u64,
}

impl LiveExecHooks {
    pub fn new(handle: Handle) -> Self {
        Self {
            handle,
            timers: Arc::new(Mutex::new(HashMap::new())),
            next_timer: 1,
        }
    }
}

impl ExecHooks for LiveExecHooks {
    fn now_ms(&mut self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64)
    }
    fn dbg(&mut self, _tag: &str, _msg: &str) {}
    fn log(&mut self, level: &str, tag: &str, msg: &str) {
        match level {
            "error" => console::error(tag, msg),
            "warn" => console::warn(tag, msg),
            "debug" => console::debug(tag, msg),
            _ => console::info(tag, msg),
        }
    }
    fn random_uuid(&mut self) -> String {
        uuid_v4()
    }
    fn tls_ready(&mut self) -> bool {
        false
    }
    fn set_timer(&mut self, ms: f64, on_fire: OnFire) -> u64 {
        let id = self.next_timer;
        self.next_timer += 1;
        let handle = self.handle.clone();
        let task = handle.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(ms.max(1.0) as u64)).await;
            on_fire();
        });
        self.timers.lock().expect("timer lock").insert(id, task);
        id
    }
    fn clear_timer(&mut self, id: u64) {
        if let Some(task) = self.timers.lock().expect("timer lock").remove(&id) {
            task.abort();
        }
    }
    fn sleep(
        &mut self,
        ms: f64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(tokio::time::sleep(std::time::Duration::from_millis(
            ms.max(0.0) as u64,
        )))
    }
}

/// Synchronous ChatExecutor facade. Callers must invoke it from `spawn_blocking`.
pub struct LiveExecutor {
    provider: String,
    executor: Box<dyn Executor + Send>,
    /// A login that refreshes over the network through `nr_executors::token_refresh`.
    refreshes_over_network: bool,
    no_auth: bool,
    transport: ReqwestTransport,
    hooks: LiveExecHooks,
    handle: Handle,
    credentials: Value,
    proxy_options: Value,
    pub unsupported: Option<String>,
    live_stream_enabled: bool,
    /// `chatCore.js:541`: such an upstream is read here when the client wants JSON.
    forces_stream: bool,
    live_body: Option<BodyStream>,
    request_abort: Option<nr_executors::AbortController>,
}

impl LiveExecutor {
    pub fn new(provider: &str, handle: Handle) -> Result<Self, String> {
        let entry = nr_xlate_shared::providers_registry::provider(provider);
        let forces_stream = nr_jsw::truthy(&nr_jsw::props::opt(&entry, "forceStream"))
            || nr_jsw::props::opt(&entry, "format") == "openai-responses";
        // `open-sse/executors/index.js`: only these providers have an executor of their own;
        // every other one runs the default executor over its registry transport.
        let (executor, no_auth): (Box<dyn Executor + Send>, bool) = match provider {
            "codex" => {
                let codex = nr_executors::CodexExecutor::default();
                let no_auth = codex.base.no_auth;
                (Box::new(codex), no_auth)
            }
            "claude" => {
                let claude = nr_executors::ClaudeExecutor::default();
                let no_auth = claude.default.base.no_auth;
                (Box::new(claude), no_auth)
            }
            _ => {
                let default = nr_executors::DefaultExecutor::new(provider);
                let no_auth = default.base.no_auth;
                (Box::new(default), no_auth)
            }
        };
        // A rotating refresh token has one owner: Codex and Claude refresh through the shared
        // coordinator (`nr_executors::token_refresh`), never through a second path.
        let refreshes_over_network = matches!(provider, "codex" | "claude");
        Ok(Self {
            provider: provider.to_owned(),
            forces_stream,
            executor,
            refreshes_over_network,
            no_auth,
            transport: ReqwestTransport::new()?,
            hooks: LiveExecHooks::new(handle.clone()),
            handle,
            credentials: Value::Null,
            proxy_options: Value::Null,
            unsupported: None,
            live_stream_enabled: false,
            live_body: None,
            request_abort: None,
        })
    }

    /// Opt this executor into retaining successful SSE response bodies for a later adapter.
    pub fn enable_live_streaming(&mut self) {
        self.live_stream_enabled = true;
    }

    /// Transfer the retained response body exactly once; clears the slot.
    pub fn take_live_body(&mut self) -> Option<BodyStream> {
        self.live_body.take()
    }

    /// Clone the request controller handle for a future adapter to abort this body.
    pub fn request_abort_controller(&self) -> Option<nr_executors::AbortController> {
        self.request_abort.clone()
    }
}

impl ChatExecutor for LiveExecutor {
    fn execute(&mut self, args: Value) -> Result<Value, String> {
        self.live_body = None;
        self.request_abort = None;
        self.credentials = args.get("credentials").cloned().unwrap_or(Value::Null);
        self.proxy_options = args.get("proxyOptions").cloned().unwrap_or(Value::Null);
        let controller = self
            .live_stream_enabled
            .then(nr_executors::AbortController::new);
        self.request_abort = controller.clone();
        // chatCore.js decides `stream` after the client's flag: only then is the body piped.
        let read_as_json =
            self.forces_stream && args.get("clientRequestedStreaming") == Some(&Value::Bool(false));
        let piped = self.live_stream_enabled
            && !read_as_json
            && args.get("stream") == Some(&Value::Bool(true));
        let result = self.handle.block_on(self.executor.execute(
            ExecuteArgs {
                value: args,
                signal: controller.as_ref().map(|controller| controller.signal()),
            },
            &mut self.hooks,
            &mut self.transport,
        ));
        match result {
            Ok(mut output) => {
                let status = output.response.status;
                let headers = output.response.headers.clone();
                // streamingHandler.js:86: SSE, JSON and an absent type go through the transform.
                let content_type = headers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-type"))
                    .map(|(_, value)| value.to_ascii_lowercase())
                    .unwrap_or_default();
                let streamable = content_type.is_empty()
                    || content_type.contains("text/event-stream")
                    || content_type.contains("application/json");
                if piped && (200..300).contains(&status) && streamable {
                    self.live_body = Some(std::mem::replace(
                        &mut output.response.body,
                        Box::pin(futures_util::stream::empty()),
                    ));
                    let header_value = headers
                        .iter()
                        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                        .collect::<serde_json::Map<_, _>>();
                    return Ok(json!({
                        "response": {"status": status, "headers": header_value, "body": Value::Null, "chunks": []},
                        "url": output.url,
                        "headers": output.headers,
                        "transformedBody": output.transformed_body,
                        "responseFormat": nr_jsw::undefined(),
                    }));
                }
                let body = self
                    .handle
                    .block_on(read_body(&mut output.response))
                    .map_err(|e| e.to_string_js())?;
                let text = String::from_utf8_lossy(&body).into_owned();
                // A null-body status answers `body: null` (recorders.rs:146, fetch semantics).
                let body_value = if matches!(status, 204 | 205 | 304) {
                    Value::Null
                } else {
                    Value::String(text.clone())
                };
                let header_value = headers
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                    .collect::<serde_json::Map<_, _>>();
                Ok(json!({
                    "response": {
                        "status": status,
                        "headers": header_value,
                        "body": body_value,
                        "chunks": [text],
                    },
                    "url": output.url,
                    "headers": output.headers,
                    "transformedBody": output.transformed_body,
                    "responseFormat": nr_jsw::undefined(),
                }))
            }
            Err(ExecFailure::Unsupported(reason)) => {
                self.unsupported = Some(reason.clone());
                Err(reason)
            }
            Err(ExecFailure::Thrown(error)) => Err(error.to_string_js()),
        }
    }
    fn refresh_credentials(&mut self) -> Option<Value> {
        let refreshed = if self.refreshes_over_network {
            self.handle.block_on(refresh_provider_credentials(
                &self.provider,
                &self.credentials,
                &mut self.hooks,
                &mut self.transport,
            ))
        } else {
            self.handle.block_on(self.executor.refresh_credentials(
                self.credentials.clone(),
                Value::Null,
                self.proxy_options.clone(),
            ))
        };
        match refreshed {
            Ok(value) if !value.is_null() => Some(value),
            Ok(_) | Err(ExecFailure::Thrown(_)) => None,
            Err(ExecFailure::Unsupported(reason)) => {
                self.unsupported = Some(reason);
                None
            }
        }
    }
    fn no_auth(&self) -> bool {
        self.no_auth
    }
    /// `executor.parseError(response, bodyText)`: every executor of the original has one.
    fn parse_error(&mut self, response: &Value) -> Option<Value> {
        let body = response.get("body").and_then(Value::as_str).unwrap_or("");
        self.executor
            .parse_error(response.clone(), json!(body))
            .ok()
    }
}

/// Live chat-core hooks. `open-sse/handlers/chatCore.js:68,435,510` reads wall time.
pub struct LiveCoreHooks {
    handle: Handle,
}
impl LiveCoreHooks {
    pub fn new(handle: Handle) -> Self {
        Self { handle }
    }
}
impl CoreHooks for LiveCoreHooks {
    fn now_ms(&mut self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_millis() as f64)
    }
    fn random(&mut self) -> f64 {
        // 53 random bits, so the value stays in [0, 1) like `Math.random()`.
        (u64::from_le_bytes(random_bytes()) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn uuid(&mut self) -> String {
        uuid_v4()
    }
    /// `process.env[name]` at call time (`envMs` of runtimeConfig.js:34-40 reads it lazily).
    fn env_var(&mut self, name: &str) -> Option<String> {
        env::var(name).ok()
    }
    fn sleep(&mut self, ms: f64) {
        self.handle
            .block_on(tokio::time::sleep(std::time::Duration::from_millis(
                ms.max(0.0) as u64,
            )));
    }
}

/// Usage calls already arrive as arrays in `chatCore.js:485-490,530-537`; do not nest them.
pub struct DbUsage {
    database: Arc<Database>,
    /// `streamingHandler.js:130` `streamDetailId`: the id the streaming detail row (1) was
    /// saved under (streaming.rs:112-134), captured here so the pump's completion callback
    /// can update the same row (streamingHandler.js:140-152). `None` until a save carries
    /// an `id`.
    pub last_detail_id: Option<String>,
    /// chatCore.js:358 binds `pending = usage.trackPendingRequest(...)` (the `{finish, touch}`
    /// object); the core seam carries it as `PendingHandle { id }`. The repo's handle is
    /// opaque and `Copy`, so the bridge is a table keyed by the core's id.
    pending: HashMap<u64, nr_db::repos::usage_repo::PendingHandle>,
    /// Next core-side id; monotonic so a finished handle's id is never reused.
    next_pending_id: u64,
    /// The repo handle `chatCore.js:358` binds as `pending` for the request in flight; the
    /// live pump's `onTerminal: trackDone` (chatCore.js:563) finishes it at the stream's
    /// terminal (`stream.js:116 finalizeStream`) through [`finish_handle`]. Set on every
    /// started `track_pending`.
    pub last_pending_handle: Option<nr_db::repos::usage_repo::PendingHandle>,
    /// What PXPipe did, for the request details the stream saves at its end.
    pxpipe: Option<Value>,
}
impl DbUsage {
    /// Adds `summary` to every request detail that is saved.
    pub fn with_pxpipe(mut self, summary: Option<Value>) -> Self {
        self.pxpipe = summary;
        self
    }
    pub fn new(database: Arc<Database>) -> Self {
        Self {
            database,
            last_detail_id: None,
            pending: HashMap::new(),
            next_pending_id: 0,
            last_pending_handle: None,
            pxpipe: None,
        }
    }
    /// `pending.touch()` on the repo handle while raw stream activity arrives.
    pub fn touch_handle(&mut self, handle: nr_db::repos::usage_repo::PendingHandle) {
        let database = self.database.clone();
        database.run(|ctx| nr_db::repos::usage_repo::pending_touch(&ctx.clock, &handle));
    }
    /// `pending.finish(failed)` on a repo handle directly (the pump's terminal callback).
    pub fn finish_handle(&mut self, handle: nr_db::repos::usage_repo::PendingHandle, failed: bool) {
        let database = self.database.clone();
        let _ = database
            .run(|ctx| nr_db::repos::usage_repo::pending_finish(&ctx.clock, &handle, failed));
    }
    /// The database every `DbUsage` over this front door shares.
    pub(crate) fn database(&self) -> &Arc<Database> {
        &self.database
    }
}
impl DbUsage {
    fn call(&self, name: &str, args: Value) {
        let values = args.as_array().cloned().unwrap_or_default();
        let _ = self.database.call(name, &values);
    }
}
impl UsageStore for DbUsage {
    fn track_pending(&mut self, args: Value) -> Option<PendingHandle> {
        let started = args.get(3).map(nr_jsw::truthy).unwrap_or(false);
        if !started {
            // usageRepo.js:172-177: the legacy call finishes the group's first request and
            // returns no handle.
            self.call("trackPendingRequest", args);
            return None;
        }
        let model = args.get(0).cloned().unwrap_or_else(|| Value::Null);
        let provider = args.get(1).cloned().unwrap_or_else(|| Value::Null);
        let connection_id = args.get(2).cloned().unwrap_or_else(|| Value::Null);
        let database = self.database.clone();
        let handle = database.run(|ctx| {
            nr_db::repos::usage_repo::pending_start(&ctx.clock, &model, &provider, &connection_id)
        });
        let id = self.next_pending_id;
        self.next_pending_id += 1;
        self.pending.insert(id, handle);
        self.last_pending_handle = Some(handle);
        Some(PendingHandle { id })
    }
    fn pending_finish(&mut self, id: u64, failed: bool) {
        if let Some(handle) = self.pending.remove(&id) {
            let database = self.database.clone();
            let _ = database
                .run(|ctx| nr_db::repos::usage_repo::pending_finish(&ctx.clock, &handle, failed));
        }
    }
    fn pending_touch(&mut self, id: u64) {
        if let Some(handle) = self.pending.get(&id).copied() {
            let database = self.database.clone();
            database.run(|ctx| nr_db::repos::usage_repo::pending_touch(&ctx.clock, &handle));
        }
    }
    fn append_request_log(&mut self, _args: Value) {}
    fn save_request_detail(&mut self, mut args: Value) {
        let detail = args.get_mut(0).and_then(Value::as_object_mut);
        if let (Some(detail), Some(summary)) = (detail, &self.pxpipe) {
            detail.insert("pxpipe".into(), summary.clone());
        }
        // `buildRequestDetail`'s id override lands at `detail.id` of the `json!([detail])`
        // array (streaming.rs:132, streamingHandler.js:117/152).
        if let Some(id) = args
            .get(0)
            .and_then(|detail| detail.get("id"))
            .and_then(Value::as_str)
        {
            self.last_detail_id = Some(id.to_owned());
        }
        self.call("saveRequestDetail", args);
    }
    fn save_request_usage(&mut self, args: Value) {
        self.call("saveRequestUsage", args);
    }
    // nr-chat-core inlines requestDetail.js:119-147 saveUsageStats and calls
    // `save_request_usage` with the canonical entry; this seam has no caller. Writing here would
    // record a request twice, so it stays a no-op.
    fn save_usage_stats(&mut self, _args: Value) {}
}

/// `createRequestLogger` (requestLogger.js:117-121) is a no-op unless
/// `ENABLE_REQUEST_LOGS=true`; the enabled path writes session files of bodies and headers
/// (they carry API keys) and is not ported, so the live trace stays the disabled path.
pub struct LiveTrace;
impl RequestTrace for LiveTrace {
    fn record(&mut self, _level: &str, _args: Value) {}
}

/// `tag` marks every line of one conversation (`reqTag`, chatCore.js:69-77).
#[derive(Default)]
pub struct StdoutLogger {
    pub tag: &'static str,
}
impl Logger for StdoutLogger {
    fn debug(&mut self, tag: &str, message: &str) {
        console::debug(tag, message);
    }
    fn info(&mut self, tag: &str, message: &str) {
        console::info(tag, message);
    }
    fn warn(&mut self, tag: &str, message: &str) {
        console::warn(tag, message);
    }
    fn line(&mut self, _req_tag: &str, icon: &str, text: &str) {
        console::line(self.tag, icon, text);
    }
    fn error_line(&mut self, _req_tag: &str, icon: &str, text: &str) {
        console::error_line(self.tag, icon, text);
    }
    /// `fmtThink` (src/sse/utils/logger.js:47-58); `null` prints as "null" in the template.
    fn fmt_think(&self, intent: &Value) -> String {
        let mode = intent.get("mode").and_then(Value::as_str).unwrap_or("");
        match mode {
            "none" => "off".to_owned(),
            "auto" => "auto".to_owned(),
            "budget" => {
                let budget = intent.get("budget").and_then(Value::as_f64).unwrap_or(0.0);
                if budget >= 1000.0 {
                    format!("{}k", (budget / 1000.0).round())
                } else {
                    nr_jsw::to_string(&json!(budget))
                }
            }
            "level" => intent
                .get("level")
                .map_or_else(String::new, nr_jsw::to_string),
            _ => String::new(),
        }
    }
    fn tag_for_session(&self, seed: &str) -> String {
        seed.to_owned()
    }
}

#[cfg(test)]
pub struct NoCallbacks;
#[cfg(test)]
impl Callbacks for NoCallbacks {
    fn on_request_success(&mut self, _: &Value) {}
    fn on_credentials_refreshed(&mut self, _: &Value) {}
    fn on_disconnect(&mut self) {}
}
pub struct NoRefresh;
impl CredentialRefresher for NoRefresh {}
#[cfg(test)]
pub struct NoSavers;
#[cfg(test)]
impl SaverClients for NoSavers {}
pub struct NoBypass;
impl BypassPolicy for NoBypass {
    fn bypass(&self) -> Option<Value> {
        None
    }
}
pub struct NoSink;
impl StreamSink for NoSink {
    fn write(&mut self, _: String) {}
    fn close(&mut self) {}
    fn error(&mut self, _: String) {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::time::Duration;

    use axum::Router;
    use axum::body::{Body, Bytes};
    use axum::extract::State;
    use axum::http::{HeaderMap, Method, StatusCode, Uri};
    use axum::response::{IntoResponse, Response};
    use nr_executors::AbortController;

    /// One scripted upstream answer: status, body, delay before answering.
    type Reply = (u16, String, u64);
    type Seen = Arc<Mutex<Vec<Value>>>;
    type FakeState = (Seen, Arc<Mutex<VecDeque<Reply>>>);

    const API_KEY: &str = "sk-live-test";

    async fn answer(
        State((seen, replies)): State<FakeState>,
        method: Method,
        uri: Uri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let header_rows = headers
            .iter()
            .map(|(name, value)| json!([name.as_str(), value.to_str().unwrap_or("")]))
            .collect::<Vec<_>>();
        seen.lock().unwrap().push(json!({
            "method": method.as_str(),
            "path": uri.path(),
            "headers": header_rows,
            "body": String::from_utf8_lossy(&body),
        }));
        let reply = replies.lock().unwrap().pop_front();
        let (status, text, delay) = reply.unwrap_or((500, "no reply scripted".into(), 0));
        if delay > 0 {
            tokio::time::sleep(Duration::from_millis(delay)).await;
        }
        let status = StatusCode::from_u16(status).unwrap();
        (status, [("content-type", "application/json")], text).into_response()
    }

    /// A fake provider on 127.0.0.1 that records every request it receives.
    async fn fake_upstream(replies: Vec<Reply>) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let state: FakeState = (seen.clone(), Arc::new(Mutex::new(replies.into())));
        let app = Router::new().fallback(answer).with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}"), seen)
    }

    /// A listener that accepts and drops every connection without answering.
    async fn closing_upstream() -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });
        format!("http://{address}")
    }

    /// A fake SSE upstream: `first` bytes at once, `second` after `gap_ms` more.
    async fn sse_upstream(first: String, second: String, gap_ms: u64) -> String {
        let app = Router::new()
            .fallback(sse_answer)
            .with_state((first, second, gap_ms));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{address}")
    }

    async fn sse_answer(State((first, second, gap_ms)): State<(String, String, u64)>) -> Response {
        let stream = futures_util::stream::unfold(
            (vec![first, second], 0u8, gap_ms),
            |(mut chunks, step, gap_ms)| async move {
                match step {
                    0 => {
                        let chunk = chunks.remove(0);
                        Some((
                            Ok::<Bytes, std::convert::Infallible>(Bytes::from(chunk)),
                            (chunks, 1, gap_ms),
                        ))
                    }
                    1 => {
                        tokio::time::sleep(Duration::from_millis(gap_ms)).await;
                        let chunk = chunks.remove(0);
                        Some((Ok(Bytes::from(chunk)), (chunks, 2, gap_ms)))
                    }
                    _ => None,
                }
            },
        );
        (
            StatusCode::OK,
            [("content-type", "text/event-stream")],
            Body::from_stream(stream),
        )
            .into_response()
    }

    /// The proxy options object ChatCore always passes (nr-chat-core core.rs:514-521).
    fn chat_core_proxy() -> Value {
        json!({
            "connectionProxyEnabled": false,
            "connectionProxyUrl": "",
            "connectionNoProxy": "",
            "vercelRelayUrl": "",
            "proxyPoolId": null,
            "strictProxy": false,
        })
    }

    fn env_proxy_set() -> bool {
        super::env_proxy_set()
    }

    /// The front-door launcher exports `HTTPS_PROXY=""`: Node treats it as no proxy.
    #[test]
    fn blank_proxy_variables_are_no_proxy() {
        let read =
            |value: &'static str| move |key: &str| (key == "HTTPS_PROXY").then(|| value.to_owned());
        assert!(!super::env_proxy_set_with(read("")));
        assert!(!super::env_proxy_set_with(read("  ")));
        assert!(super::env_proxy_set_with(read("http://127.0.0.1:3128")));
        assert!(!super::env_proxy_set_with(|_| None));
    }

    /// runtimeConfig.js:53: no `STREAM_STALL_TIMEOUT_MS` (None) and no registry override is
    /// the `envMs` default 360 * 1000.
    #[test]
    fn stall_timeout_default_when_env_unset() {
        assert_eq!(
            stall_timeout_ms(None, "openai-compatible-chat-x"),
            360_000.0
        );
    }

    #[test]
    fn stall_timeout_env_plain_digits() {
        assert_eq!(
            stall_timeout_ms(Some("120000"), "openai-compatible-chat-x"),
            120_000.0
        );
    }

    /// `raw === ""` (runtimeConfig.js:37) falls back before the parse.
    #[test]
    fn stall_timeout_env_empty_uses_default() {
        assert_eq!(
            stall_timeout_ms(Some(""), "openai-compatible-chat-x"),
            360_000.0
        );
    }

    /// `parseInt("abc", 10)` is NaN, so `Number.isFinite` (runtimeConfig.js:39) falls back.
    #[test]
    fn stall_timeout_env_junk_uses_default() {
        assert_eq!(
            stall_timeout_ms(Some("abc"), "openai-compatible-chat-x"),
            360_000.0
        );
    }

    /// `parseInt(" 90000 ", 10)` is 90000: leading StrWhiteSpace is skipped and parsing stops
    /// at the trailing space. Probed against the original envMs.
    #[test]
    fn stall_timeout_env_padded_digits() {
        assert_eq!(
            stall_timeout_ms(Some(" 90000 "), "openai-compatible-chat-x"),
            90_000.0
        );
    }

    /// `parseInt("-5", 10)` is -5 and `n > 0` (runtimeConfig.js:39) sends it to the default;
    /// the original answers 360000 for "-5" (probed).
    #[test]
    fn stall_timeout_env_negative_uses_default() {
        assert_eq!(
            stall_timeout_ms(Some("-5"), "openai-compatible-chat-x"),
            360_000.0
        );
    }

    /// parseInt neighbours probed against the original envMs: the digit run stops at the first
    /// other character (`"90000abc"` -> 90000, `"12.9"` -> 12, `"1e3"` -> 1, `"0x10"` -> 0 ->
    /// default), an explicit sign parses (`"+5"` -> 5), `"0"` is not > 0, U+0085 is NOT
    /// StrWhiteSpace (NaN -> default) while U+3000 is, and a 17-digit run rounds to the
    /// nearest f64 like JS.
    #[test]
    fn stall_timeout_env_parse_int_neighbors() {
        assert_eq!(
            stall_timeout_ms(Some("90000abc"), "openai-compatible-chat-x"),
            90_000.0
        );
        assert_eq!(
            stall_timeout_ms(Some("12.9"), "openai-compatible-chat-x"),
            12.0
        );
        assert_eq!(
            stall_timeout_ms(Some("1e3"), "openai-compatible-chat-x"),
            1.0
        );
        assert_eq!(
            stall_timeout_ms(Some("0x10"), "openai-compatible-chat-x"),
            360_000.0
        );
        assert_eq!(
            stall_timeout_ms(Some("+5"), "openai-compatible-chat-x"),
            5.0
        );
        assert_eq!(
            stall_timeout_ms(Some("0"), "openai-compatible-chat-x"),
            360_000.0
        );
        assert_eq!(
            stall_timeout_ms(Some("\u{0085}90000"), "openai-compatible-chat-x"),
            360_000.0
        );
        assert_eq!(
            stall_timeout_ms(Some("\u{3000}90000"), "openai-compatible-chat-x"),
            90_000.0
        );
        assert_eq!(
            stall_timeout_ms(Some("9007199254740993"), "openai-compatible-chat-x"),
            9_007_199_254_740_992.0
        );
    }

    /// streamingHandler.js:103: the verbatim registry carries `stallTimeoutMs: 120000` for
    /// qoder / qoder-cn only, and the override wins over the env value (JS `||` reads the
    /// registry first).
    #[test]
    fn stall_timeout_registry_override_wins_over_env() {
        assert_eq!(stall_timeout_ms(Some("999999"), "qoder"), 120_000.0);
        assert_eq!(stall_timeout_ms(Some("999999"), "qoder-cn"), 120_000.0);
        assert_eq!(stall_timeout_ms(None, "qoder"), 120_000.0);
    }

    /// A provider whose registry entry has no `stallTimeoutMs` (or an unknown id) falls
    /// through to the env value.
    #[test]
    fn stall_timeout_provider_without_field_uses_env() {
        assert_eq!(
            stall_timeout_ms(Some("120000"), "openai-compatible-chat-x"),
            120_000.0
        );
        assert_eq!(
            stall_timeout_ms(Some("120000"), "not-a-provider"),
            120_000.0
        );
    }

    fn upstream_request(url: &str, proxy_options: Value) -> UpstreamRequest {
        UpstreamRequest {
            method: "POST".into(),
            url: url.into(),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("X-First".into(), "1".into()),
                ("X-Second".into(), "2".into()),
            ],
            body: Some(r#"{"hello":"world"}"#.into()),
            signal: AbortController::new().signal(),
            proxy_options,
            direct_fetch: false,
        }
    }

    /// The executor args nr-chat-core builds (core.rs:522), pointed at the fake upstream.
    fn exec_args(base: &str, body: Value) -> Value {
        json!({
            "model": "gpt-test",
            "body": body,
            "stream": false,
            "credentials": {
                "apiKey": API_KEY,
                "providerSpecificData": {"baseUrl": format!("{base}/v1")},
            },
            "providerSessionId": "conn-1",
            "clientTool": null,
            "signal": nr_jsw::undefined(),
            "log": nr_jsw::undefined(),
            "proxyOptions": chat_core_proxy(),
            "providerOverrides": null,
        })
    }

    /// A live executor whose network retries do not wait (base.js retry 502 = 3 x 3 s).
    fn executor(handle: Handle, timeout_ms: Option<u64>) -> LiveExecutor {
        let mut live = LiveExecutor::new("openai-compatible-test", handle).unwrap();
        let mut default = nr_executors::DefaultExecutor::new("openai-compatible-test");
        let config = &mut default.base.config;
        config["retry"] = json!({"502": {"attempts": 0, "delayMs": 0}});
        if let Some(ms) = timeout_ms {
            config["timeoutMs"] = json!(ms);
        }
        live.executor = Box::new(default);
        live
    }

    fn header<'a>(row: &'a Value, name: &str) -> Option<&'a str> {
        row["headers"]
            .as_array()?
            .iter()
            .find(|pair| pair[0] == name)
            .and_then(|pair| pair[1].as_str())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn transport_sends_and_reads() {
        let (base, seen) = fake_upstream(vec![(201, r#"{"ok":true}"#.into(), 0)]).await;
        let mut transport = ReqwestTransport::new().unwrap();
        let url = format!("{base}/echo");
        let mut response = transport
            .fetch(upstream_request(&url, Value::Null))
            .await
            .unwrap();
        assert_eq!(response.status, 201);
        assert_eq!(response.header("content-type"), Some("application/json"));
        let body = read_body(&mut response).await.unwrap();
        assert_eq!(body, br#"{"ok":true}"#);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["method"], "POST");
        assert_eq!(seen[0]["path"], "/echo");
        assert_eq!(seen[0]["body"], r#"{"hello":"world"}"#);
        let names = seen[0]["headers"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|pair| pair[0].as_str())
            .filter(|name| name.starts_with("x-"))
            .collect::<Vec<_>>();
        assert_eq!(names, ["x-first", "x-second"]);
    }

    #[test]
    fn supports_rules() {
        let transport = ReqwestTransport::new().unwrap();
        let url = "https://api.example.test/v1/chat/completions";
        let plain = transport.supports(&upstream_request(url, chat_core_proxy()));
        assert_eq!(plain.is_ok(), !env_proxy_set(), "{plain:?}");
        let refused = [
            json!({"connectionProxyEnabled": true, "connectionProxyUrl": "http://127.0.0.1:9"}),
            json!({"enabled": true, "url": "http://127.0.0.1:9"}),
            json!({"vercelRelayUrl": "https://relay.example.test"}),
            json!({"proxyPoolId": "pool-1"}),
        ];
        for options in refused {
            let answer = transport.supports(&upstream_request(url, options.clone()));
            assert!(answer.is_err(), "{options}");
        }
        let mitm = "https://api2.cursor.sh/v1/chat";
        assert!(
            transport
                .supports(&upstream_request(mitm, chat_core_proxy()))
                .is_err()
        );
        let mut direct = upstream_request(url, chat_core_proxy());
        direct.direct_fetch = true;
        assert!(transport.supports(&direct).is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn executor_against_fake_upstream() {
        let reply = r#"{"id":"chatcmpl-1","choices":[]}"#;
        let (base, seen) = fake_upstream(vec![(200, reply.into(), 0)]).await;
        let handle = Handle::current();
        let body = json!({
            "model": "gpt-test",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": false,
            "stream_options": {"include_usage": true},
        });
        let args = exec_args(&base, body);
        let result = tokio::task::spawn_blocking(move || executor(handle, None).execute(args))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result["response"]["status"], 200);
        assert_eq!(result["response"]["body"], reply);
        assert_eq!(
            result["response"]["headers"]["content-type"],
            "application/json"
        );
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["method"], "POST");
        assert_eq!(seen[0]["path"], "/v1/chat/completions");
        let bearer = format!("Bearer {API_KEY}");
        assert_eq!(header(&seen[0], "authorization"), Some(bearer.as_str()));
        let sent: Value = serde_json::from_str(seen[0]["body"].as_str().unwrap()).unwrap();
        assert!(sent.get("stream_options").is_none(), "{sent}");
        assert_eq!(sent["messages"][0]["content"], "hi");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn executor_429_then_connection_closed() {
        let (base, seen) = fake_upstream(vec![(429, r#"{"error":"slow down"}"#.into(), 0)]).await;
        let handle = Handle::current();
        let args = exec_args(&base, json!({"model": "gpt-test", "messages": []}));
        let limited = tokio::task::spawn_blocking(move || executor(handle, None).execute(args))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(limited["response"]["status"], 429);
        assert_eq!(seen.lock().unwrap().len(), 1);

        let closed = closing_upstream().await;
        let handle = Handle::current();
        let args = exec_args(&closed, json!({"model": "gpt-test", "messages": []}));
        let failed = tokio::task::spawn_blocking(move || executor(handle, None).execute(args))
            .await
            .unwrap();
        assert_eq!(failed, Err("TypeError: fetch failed".to_owned()));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn timer_cleared_after_response() {
        let (base, _) = fake_upstream(vec![(200, "{}".into(), 0)]).await;
        let handle = Handle::current();
        let args = exec_args(&base, json!({"model": "gpt-test", "messages": []}));
        let live = tokio::task::spawn_blocking(move || {
            let mut live = executor(handle, Some(100));
            let result = live.execute(args);
            (live, result)
        })
        .await
        .unwrap();
        let (live, result) = live;
        assert_eq!(result.unwrap()["response"]["status"], 200);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(live.hooks.timers.lock().unwrap().is_empty());

        // A slow upstream is cut by the connect timer (base.js:145-149, 195-196).
        let (slow, seen) = fake_upstream(vec![(200, "{}".into(), 2_000)]).await;
        let handle = Handle::current();
        let args = exec_args(&slow, json!({"model": "gpt-test", "messages": []}));
        let cut = tokio::task::spawn_blocking(move || executor(handle, Some(100)).execute(args))
            .await
            .unwrap();
        let message = cut.unwrap_err();
        assert!(
            message.contains("Upstream did not send response headers within 100 ms"),
            "{message}"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    /// Executor args for a client-side streaming request.
    fn live_args(base: &str) -> Value {
        let mut args = exec_args(
            base,
            json!({
                "model": "gpt-test",
                "messages": [{"role": "user", "content": "hi"}],
                "stream": true,
            }),
        );
        args["stream"] = json!(true);
        args
    }

    /// F7: the live handoff gives the caller the body before the second chunk and the
    /// request controller can still cut that body mid-stream.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_streaming_hands_off_body_before_second_chunk() {
        let first = "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n".to_owned();
        let second = "data: {\"choices\":[{\"delta\":{\"content\":\"two\"}}]}\n\n".to_owned();
        let base = sse_upstream(first.clone(), second.clone(), 200).await;
        let handle = Handle::current();
        let args = live_args(&base);
        let started = std::time::Instant::now();
        let (mut live, result) = tokio::task::spawn_blocking(move || {
            let mut live = executor(handle, None);
            live.enable_live_streaming();
            let result = live.execute(args);
            (live, result)
        })
        .await
        .unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(150),
            "execute must return before the 200 ms second chunk, took {:?}",
            started.elapsed()
        );
        let result = result.unwrap();
        assert_eq!(result["response"]["status"], 200);
        assert_eq!(result["response"]["body"], Value::Null);
        assert_eq!(result["response"]["chunks"], json!([]));
        assert_eq!(
            result["response"]["headers"]["content-type"],
            "text/event-stream"
        );
        assert!(live.request_abort_controller().is_some());
        assert!(live.hooks.timers.lock().unwrap().is_empty());

        let mut body = live.take_live_body().expect("live body retained");
        let chunk = tokio::time::timeout(Duration::from_millis(150), body.next())
            .await
            .expect("first chunk timed out")
            .expect("stream ended early")
            .expect("first chunk errored");
        assert!(String::from_utf8_lossy(&chunk).contains("one"), "{chunk:?}");
        let waited = std::time::Instant::now();
        let chunk = tokio::time::timeout(Duration::from_millis(1_000), body.next())
            .await
            .expect("second chunk timed out")
            .expect("stream ended early")
            .expect("second chunk errored");
        assert!(String::from_utf8_lossy(&chunk).contains("two"), "{chunk:?}");
        assert!(
            waited.elapsed() >= Duration::from_millis(40),
            "second chunk arrived without its 200 ms gap: {:?}",
            waited.elapsed()
        );
        let end = tokio::time::timeout(Duration::from_millis(1_000), body.next())
            .await
            .expect("end of stream timed out");
        assert!(end.is_none(), "expected end of stream, got {end:?}");
        assert!(live.take_live_body().is_none(), "take must be one-shot");

        // Aborting the request controller mid-stream ends the retained body.
        let base = sse_upstream(first, second, 200).await;
        let handle = Handle::current();
        let args = live_args(&base);
        let (mut live, result) = tokio::task::spawn_blocking(move || {
            let mut live = executor(handle, None);
            live.enable_live_streaming();
            let result = live.execute(args);
            (live, result)
        })
        .await
        .unwrap();
        result.unwrap();
        let controller = live
            .request_abort_controller()
            .expect("request abort controller");
        let mut body = live.take_live_body().expect("live body retained");
        let chunk = tokio::time::timeout(Duration::from_millis(150), body.next())
            .await
            .expect("first chunk timed out")
            .expect("stream ended early")
            .expect("first chunk errored");
        assert!(String::from_utf8_lossy(&chunk).contains("one"), "{chunk:?}");
        controller.abort_default();
        let ended = tokio::time::timeout(Duration::from_millis(1_000), body.next())
            .await
            .expect("abort did not end the stream");
        assert!(
            matches!(ended, None | Some(Err(_))),
            "abort must end the stream, got {ended:?}"
        );
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn core_end_to_end() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let database =
            Arc::new(Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap());
        let reply = json!({
            "id": "chatcmpl-live",
            "object": "chat.completion",
            "model": "gpt-test",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hello"},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 2, "total_tokens": 5},
        });
        let (base, seen) = fake_upstream(vec![(200, reply.to_string(), 0)]).await;
        let body = json!({
            "model": "gpt-test",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": false,
        });
        let call = json!({
            "body": body,
            "modelInfo": {"provider": "openai-compatible-test", "model": "gpt-test"},
            "credentials": {
                "apiKey": API_KEY,
                "providerSpecificData": {"baseUrl": format!("{base}/v1")},
            },
            "connectionId": "conn-live",
            "clientRawRequest": {
                "endpoint": "/v1/chat/completions",
                "body": body,
                "headers": {"content-type": "application/json", "accept": "application/json"},
            },
        });
        let handle = Handle::current();
        let store = Arc::clone(&database);
        let result = tokio::task::spawn_blocking(move || {
            let mut live = executor(handle.clone(), None);
            nr_chat_core::handle_chat_core_logged(
                call,
                &mut LiveCoreHooks::new(handle),
                &mut DbUsage::new(store),
                &mut LiveTrace,
                &mut NoSink,
                &mut NoRefresh,
                &mut NoSavers,
                &NoBypass,
                &mut live,
                &mut NoCallbacks,
                &mut StdoutLogger::default(),
            )
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(result["success"], true, "{result}");
        let text = result["response"]["body"].as_str().unwrap_or_default();
        assert!(text.contains("hello"), "{result}");
        assert_eq!(seen.lock().unwrap().len(), 1);
        let history = database
            .call("getUsageHistory", &[json!({})])
            .unwrap()
            .unwrap();
        let rows = history.as_array().cloned().unwrap_or_default();
        assert_eq!(rows.len(), 1, "{history}");
        assert_eq!(rows[0]["provider"], "openai-compatible-test");
        nr_db::runtime::reset();
    }
}
