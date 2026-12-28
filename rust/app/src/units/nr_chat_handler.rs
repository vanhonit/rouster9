//! Glue from the front door to `nr-chat-handler`.
//!
//! The pre-core seams (settings, API key, key access, model and combo resolution) run on the
//! front door's database through `nr-chat-seams` (ADR-046). Every later seam (credentials,
//! token refresh, the chat core) still ends in a typed `Unsupported`, so a valid request is
//! proxied to the Node original. Any database error in a seam also defers to the original:
//! the Rust side answers only from a complete, error-free read.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use nr_chat_core::live_stream::{DEBUG_TAG, LiveStream};
use nr_chat_core::seams::{Hooks as CoreHooks, Logger as PumpLogger, UsageStore as PumpUsageStore};
use nr_chat_core::sse_stream::{SseIo, SseStreamOptions};
use nr_chat_core::stream_controller::{PipeEffect, StreamError};
use nr_executors::error::ExecFailure;
use nr_executors::token_refresh::refresh_provider_credentials;
use nr_executors::transport::BodyStream;
use serde_json::{Map, Value, json};

use self::nr_chat_live::{
    DbUsage, LiveCoreHooks, LiveExecHooks, LiveExecutor, LiveTrace, NoBypass, NoRefresh, NoSink,
    ReqwestTransport, StdoutLogger,
};
use super::nr_console_log as console;
use super::nr_savers::LiveSavers;
use crate::db::Database;
use crate::original::{self, Original};
use crate::peer::{self, PeerContext};
use crate::standalone::{chat_local, remote_refusal};

// Declared here, not in the generated units/mod.rs (rewritten by `rust-anything app wire`).
#[path = "nr_chat_combo.rs"]
mod nr_chat_combo;
#[path = "nr_chat_gate.rs"]
mod nr_chat_gate;
pub(crate) use nr_chat_gate::{has_own_proxy, owns_logins, takes_api_key};
pub(super) use nr_chat_live::{ReqwestTransport as DirectTransport, uuid_v4};
#[path = "nr_chat_live.rs"]
pub(super) mod nr_chat_live;

pub(super) const VARY_BODY: &str = "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding";
const MAX_BODY: usize = 64 * 1024 * 1024;

const READ_FAILED: &str = "a database read failed before the commit point";

fn standalone(req: &Request) -> bool {
    req.extensions()
        .get::<Original>()
        .is_some_and(Original::is_standalone)
}

/// Hybrid: Node answers. Standalone: 501 carrying `reason`.
async fn fallback(req: Request, reason: &str) -> Response {
    match req.extensions().get::<Original>().cloned() {
        Some(original) if original.is_standalone() => {
            console::warn(
                "CHAT",
                &format!("Not supported by the Rust server: {reason}"),
            );
            original::port_gap(reason)
        }
        Some(original) => original::proxy(axum::extract::State(original), req).await,
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `Object.fromEntries(request.headers)` / `Headers.get`: lowercase names, repeated values
/// joined with ", ".
pub(super) fn headers_value(req: &Request) -> Value {
    let mut headers = Map::new();
    for (name, value) in req.headers() {
        let Ok(value) = value.to_str() else {
            continue;
        };
        let joined = match headers.get(name.as_str()).and_then(Value::as_str) {
            Some(previous) => format!("{previous}, {value}"),
            None => value.to_owned(),
        };
        headers.insert(name.as_str().to_owned(), Value::String(joined));
    }
    Value::Object(headers)
}

pub(super) fn response_from_handler(value: Value) -> Response {
    let status = value["status"].as_u64().unwrap_or(500) as u16;
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    if let Some(headers) = value["headers"].as_array() {
        for pair in headers {
            if let (Some(name), Some(value)) = (pair[0].as_str(), pair[1].as_str()) {
                builder = builder.header(name, value);
            }
        }
    }
    builder = builder.header("vary", VARY_BODY);
    builder
        .body(Body::from(body_text(&value)))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Error responses carry a JSON value; bypass responses already carry exact raw JSON/SSE text.
fn body_text(value: &Value) -> String {
    value["body"].as_str().map_or_else(
        || serde_json::to_string(&value["body"]).unwrap_or_else(|_| "{}".to_owned()),
        str::to_owned,
    )
}

/// `response_from_handler` for a streaming answer: the same status and header handling
/// (every pair, then `vary`), with the axum stream body instead of buffered text.
fn response_from_stream(value: Value, body: Body) -> Response {
    let status = value["status"].as_u64().unwrap_or(500) as u16;
    let mut builder = Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR));
    if let Some(headers) = value["headers"].as_array() {
        for pair in headers {
            if let (Some(name), Some(value)) = (pair[0].as_str(), pair[1].as_str()) {
                builder = builder.header(name, value);
            }
        }
    }
    builder = builder.header("vary", VARY_BODY);
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Where the request stands against the commit point (the first database write).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// No write yet: any failure proxies to the Node original.
    Pending,
    /// The eligibility gate refused the request: Node owns it, every later seam is inert.
    Deferred,
    /// The gate passed and the first write ran: Rust must answer, never proxy.
    Committed,
}

/// The pump context of `chatCore.js:549 sharedCtx`: what the streaming completion callback
/// (`buildOnStreamComplete`) and the F5 options need after the handoff.
struct PumpCtx {
    provider: Value,
    model: Value,
    connection_id: Value,
    api_key: Value,
    request_body: Value,
    endpoint: Value,
    started_at_ms: f64,
    /// `streamingHandler.js:130` `streamDetailId`: row (1)'s id, captured from the `DbUsage`
    /// seam after the core ran; the pump's row (2) updates the same row.
    detail_id: Option<String>,
    /// What PXPipe did with the request; `None` when it is off.
    pxpipe: Option<Value>,
    /// `chatCore.js:358` `pending`: the handle the pre-pump core started; the pump's
    /// `onTerminal: trackDone` (chatCore.js:563) finishes it at the stream's terminal.
    pending_handle: Option<nr_db::repos::usage_repo::PendingHandle>,
    /// `chatCore.js:559-562`: `{source, target, toolNameMap, customToolNames}` of the streaming
    /// call, as the core's outcome carries them; `None` on the stubbed path. The pump picks
    /// `translate` iff `source !== target` (streamingHandler.js:38 `needsTranslation`).
    stream_formats: Option<Value>,
    /// `chatCore.js:559-562` `credentials`: the credentials after chatCore's mutations, as the
    /// core's outcome carries them (`value.credentials`); the translate transform reads them.
    credentials: Value,
    /// chat.js `userAgent`: `buildTransformStream` reads it.
    user_agent: String,
    /// The dot of the conversation's console lines.
    tag: &'static str,
}

/// The pump context plus the retained upstream body: one committed streaming request.
struct PumpJob {
    body: BodyStream,
    abort: nr_executors::AbortController,
    database: Arc<Database>,
    ctx: PumpCtx,
}

/// `debugLog.js` prints only when `NODE_ENV !== "production"`; the launcher serves production.
const STREAM_DEBUG_ENABLED: bool = false;

/// State shared by the live seams of one request.
struct Live {
    database: Arc<Database>,
    url: String,
    key_access: Option<nr_chat_seams::KeyAccessContext>,
    /// Set by the first seam whose database read failed before the commit point: the outcome
    /// is then discarded and Node answers.
    failed: bool,
    gate: GateEnv,
    body: Value,
    phase: Phase,
    /// The first internal failure after the commit point; the request then ends in a Rust 500.
    fatal: Option<String>,
    /// The request's start (`chat.js` `requestStartTime`), captured at `run_handler` entry.
    started_at_ms: f64,
    /// The retained upstream SSE body of a committed streaming call, handed to the axum
    /// layer through `RunOutcome::Stream`.
    live_stream: Option<BodyStream>,
    /// The request abort controller of the retained body: the client's disconnect cuts it.
    live_abort: Option<nr_executors::AbortController>,
    /// The successful streaming outcome the retained body belongs to.
    live_response: Option<Value>,
    /// The `sharedCtx` captured at the live handoff, moved into the pump with the body.
    live_ctx: Option<PumpCtx>,
    /// Why the gate refused; standalone answers it in its 501.
    deferred: Option<String>,
}

/// What the gate reads from the process, captured once by `handle`.
#[derive(Clone)]
struct GateEnv {
    enabled: bool,
    env_proxy: bool,
    logins: bool,
    /// No Node behind this server.
    alone: bool,
    handle: tokio::runtime::Handle,
    committed: Arc<AtomicBool>,
}

type Shared = Rc<RefCell<Live>>;

pub(super) struct DbCall<'a>(pub(super) &'a Database);
impl nr_chat_seams::Db for DbCall<'_> {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        match self.0.call(name, args) {
            Some(result) => result.map_err(|error| error.to_string()),
            None => Err(format!("unknown repository call {name}")),
        }
    }
}

/// Runs one `nr-chat-seams` call; an error answers `default` and marks the request: before the
/// commit point it defers to Node, after it the request ends in a Rust 500.
fn with_db<T>(
    shared: &Shared,
    default: T,
    run: impl FnOnce(&mut dyn nr_chat_seams::Db, &mut Live) -> Result<T, String>,
) -> T {
    let mut live = shared.borrow_mut();
    let database = Arc::clone(&live.database);
    let mut db = DbCall(&database);
    match run(&mut db, &mut live) {
        Ok(value) => value,
        Err(error) => {
            if live.phase == Phase::Committed {
                live.fatal.get_or_insert(error);
            } else {
                live.failed = true;
            }
            default
        }
    }
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_millis() as f64)
}

/// `console.warn` / `console.error` of src/sse/services/auth.js; account-state lines carry no
/// credentials.
struct StderrSink;
impl nr_chat_seams::LogSink for StderrSink {
    fn warn(&mut self, line: &str) {
        eprintln!("[{}] {line}", console::time());
    }
    fn error(&mut self, line: &str) {
        eprintln!("{line}");
    }
}

/// The placeholder a deferred request carries through the inert seams; it is never used.
fn deferred_credentials(provider: &str, model: &str) -> Option<Value> {
    Some(
        json!({"connectionId": "deferred", "connectionName": "deferred", "provider": provider, "model": model}),
    )
}

/// The eligibility gate at the commit point: read-only reads of the settings and the provider's
/// active connections, then `nr_chat_gate::eligible`.
fn gate(
    db: &mut dyn nr_chat_seams::Db,
    live: &Live,
    provider: &str,
    model: &str,
) -> Result<Result<(), String>, String> {
    let settings = nr_chat_seams::get_settings(db)?;
    let connections = db.call(
        "getProviderConnections",
        &[json!({"provider": provider, "isActive": true})],
    )?;
    let connections = connections.as_array().cloned().unwrap_or_default();
    Ok(nr_chat_gate::eligible(&nr_chat_gate::GateInput {
        enabled: live.gate.enabled,
        env_proxy: live.gate.env_proxy,
        logins: live.gate.logins,
        url: &live.url,
        body: &live.body,
        settings: &settings,
        provider,
        model,
        connections: &connections,
    }))
}

struct Auth(Shared);
impl nr_chat_handler::seams::AuthProvider for Auth {
    fn extract_api_key(&mut self, request: &Value) -> Option<String> {
        nr_chat_seams::extract_api_key(&request["headers"])
    }
    fn is_valid_api_key(&mut self, key: &str) -> bool {
        with_db(&self.0, false, |db, _| {
            nr_chat_seams::is_valid_api_key(db, Some(key)).map(|valid| nr_jsw::truthy(&valid))
        })
    }
    /// src/sse/services/auth.js:40-180 getProviderCredentials. Selection WRITES round-robin
    /// state, so this is the commit point: the gate runs first, and a refused request never
    /// reaches the write (Node then selects and writes once).
    fn get_provider_credentials(
        &mut self,
        provider: &str,
        exclude: &BTreeSet<String>,
        model: &str,
        opts: &Value,
    ) -> Option<Value> {
        let phase = self.0.borrow().phase;
        if phase == Phase::Pending {
            let mut decision = with_db(&self.0, None, |db, live| {
                gate(db, live, provider, model).map(Some)
            });
            // auth.js:113-116. Without Node behind it, Rust answers the 404 of a provider that has
            // no account; one that needs none is still selected there and stays refused.
            let alone = self.0.borrow().gate.alone;
            if alone
                && matches!(&decision, Some(Err(reason)) if reason == nr_chat_gate::NO_CONNECTIONS)
            {
                let absent = with_db(&self.0, false, |db, _| {
                    let none = Value::Array(Vec::new());
                    nr_chat_seams::get_provider_credentials(
                        db,
                        provider,
                        Some(&none),
                        Some(model),
                        opts,
                        now_ms(),
                    )
                    .map(|selected| selected.is_null())
                });
                if absent {
                    console::warn("AUTH", &format!("No credentials for {provider}"));
                    decision = Some(Ok(()));
                }
            }
            let mut live = self.0.borrow_mut();
            match decision {
                Some(Ok(())) => {
                    // Terminal only, as the next one: the console page has the request's line.
                    std::eprintln!("[RUST-CHAT] answered by Rust: {provider}/{model}");
                    live.phase = Phase::Committed;
                    live.gate.committed.store(true, Ordering::SeqCst);
                }
                Some(Err(reason)) => {
                    std::eprintln!("[RUST-CHAT] deferred to Node: {reason}");
                    live.phase = Phase::Deferred;
                    live.deferred = Some(reason);
                }
                // A failed read already marked the request for Node.
                None => live.phase = Phase::Deferred,
            }
        }
        if self.0.borrow().phase != Phase::Committed {
            return deferred_credentials(provider, model);
        }
        let excluded = Value::Array(exclude.iter().cloned().map(Value::String).collect());
        with_db(&self.0, None, |db, _| {
            let selected = nr_chat_seams::get_provider_credentials(
                db,
                provider,
                Some(&excluded),
                Some(model),
                opts,
                now_ms(),
            )?;
            Ok((!selected.is_null()).then_some(selected))
        })
    }
    fn mark_account_unavailable(&mut self, args: Value) -> Value {
        let inert = json!({"shouldFallback": false, "cooldownMs": 0});
        if self.0.borrow().phase != Phase::Committed {
            return inert;
        }
        let arg = |index: usize| args.get(index).cloned().unwrap_or_else(nr_jsw::undefined);
        with_db(&self.0, inert, |db, _| {
            nr_chat_seams::mark_account_unavailable(
                db,
                &mut StderrSink,
                &arg(0),
                &arg(1),
                &arg(2),
                &arg(3),
                &arg(4),
                &arg(5),
                now_ms(),
            )
        })
    }
    fn clear_account_error(&mut self, args: Value) {
        if self.0.borrow().phase != Phase::Committed {
            return;
        }
        let arg = |index: usize| args.get(index).cloned().unwrap_or_else(nr_jsw::undefined);
        with_db(&self.0, (), |db, _| {
            nr_chat_seams::clear_account_error(
                db,
                &mut StderrSink,
                &arg(0),
                &arg(1),
                &arg(2),
                now_ms(),
            )
            .map(|_| ())
        });
    }
}

struct Settings(Shared);
impl nr_chat_handler::seams::SettingsStore for Settings {
    fn get_settings(&mut self) -> Value {
        with_db(&self.0, Value::Null, |db, _| {
            nr_chat_seams::get_settings(db)
        })
    }
}

struct Models(Shared);
impl nr_chat_handler::seams::ModelService for Models {
    fn get_model_info(&mut self, model: &str) -> Value {
        with_db(&self.0, Value::Null, |db, _| {
            nr_chat_seams::get_model_info(db, model)
        })
    }
    fn get_combo_models(&mut self, model: &str) -> Option<Vec<String>> {
        with_db(&self.0, None, |db, _| {
            let models = nr_chat_seams::get_combo_models(db, model)?;
            Ok(models.map(|models| {
                models
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|item| {
                                item.as_str()
                                    .map_or_else(|| item.to_string(), str::to_owned)
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }))
        })
    }
}

/// The refresh before a request (`checkAndRefreshToken`). Codex is ported; another provider's
/// login ends the request. A refresh token is single use, and Node's background refresh would spend
/// the same one: the gate admits a login only when this process owns it (`owns_logins`).
pub(super) struct LiveRefreshClients(pub(super) tokio::runtime::Handle);
impl nr_chat_seams::RefreshClients for LiveRefreshClients {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        credentials: &Value,
    ) -> Result<Option<Value>, String> {
        let mut transport = ReqwestTransport::new()?;
        let mut hooks = LiveExecHooks::new(self.0.clone());
        let refreshed = self.0.block_on(refresh_provider_credentials(
            provider,
            credentials,
            &mut hooks,
            &mut transport,
        ));
        match refreshed {
            Ok(value) => Ok((!value.is_null()).then_some(value)),
            Err(ExecFailure::Thrown(error)) => Err(error.to_string_js()),
            Err(ExecFailure::Unsupported(reason)) => Err(reason),
        }
    }
    fn refresh_copilot_token(&mut self, _token: &Value) -> Option<Value> {
        None
    }
}

struct Refresh(Shared);
impl nr_chat_handler::seams::TokenRefresh for Refresh {
    /// chat.js:316 `checkAndRefreshToken(provider, credentials)`.
    fn check_and_refresh_token(&mut self, provider: &str, credentials: Value) -> Value {
        if self.0.borrow().phase != Phase::Committed {
            return credentials;
        }
        let fallback = credentials.clone();
        with_db(&self.0, fallback, |db, live| {
            nr_chat_seams::check_and_refresh_token(
                db,
                &mut LiveRefreshClients(live.gate.handle.clone()),
                provider,
                &credentials,
                &json!({}),
                now_ms(),
            )
        })
    }
    fn update_provider_credentials(&mut self, id: &str, value: Value) {
        if self.0.borrow().phase != Phase::Committed {
            return;
        }
        with_db(&self.0, (), |db, _| {
            nr_chat_seams::update_provider_credentials(db, &json!(id), &value, now_ms());
            Ok(())
        });
    }
}

struct Bypass;
impl nr_chat_handler::seams::Bypass for Bypass {
    fn handle_bypass_request(
        &mut self,
        body: &Value,
        model: &str,
        user_agent: &str,
        cc_filter_naming: bool,
    ) -> nr_chat_handler::seams::BypassDecision {
        let mut clock = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |duration| duration.as_millis() as f64)
        };
        match nr_chat_seams::bypass::handle_bypass_request(
            body,
            model,
            user_agent,
            cc_filter_naming,
            &mut clock,
        ) {
            Ok(None) => nr_chat_handler::seams::BypassDecision::Pass,
            Ok(Some(response)) => nr_chat_handler::seams::BypassDecision::Response(json!({
                "status": response.status,
                "headers": response.headers,
                "body": response.body,
            })),
            Err(error) => nr_chat_handler::seams::BypassDecision::Unsupported(error),
        }
    }
}

struct KeyAccess(Shared);
impl nr_chat_handler::seams::KeyAccess for KeyAccess {
    fn get_key_access_context(&mut self, request: &Value) -> Value {
        with_db(&self.0, Value::Null, |db, live| {
            let now = now_ms() as i64;
            live.key_access =
                nr_chat_seams::get_key_access_context(db, &request["headers"], &live.url, now)?;
            Ok(Value::Null)
        })
    }
    fn enforce_key_access(&mut self, _context: &Value, model: &str) -> Option<Value> {
        with_db(&self.0, None, |db, live| {
            let requested = Value::String(model.to_owned());
            let denied =
                nr_chat_seams::enforce_key_access(db, live.key_access.as_mut(), &requested)?;
            Ok(denied.map(|denied| {
                denied.limit_response().unwrap_or_else(|| {
                    nr_chat_handler::error_response(denied.status, &denied.message)
                })
            }))
        })
    }
}

struct Router;
impl nr_chat_handler::seams::SmartRouter for Router {
    fn resolve_smart_choice(&mut self, _body: &Value, _models: &[String]) -> Option<String> {
        None
    }
}

struct Logger;
impl nr_chat_handler::seams::Logger for Logger {
    fn debug(&mut self, source: &str, args: &[Value]) {
        console::debug(source, &console::with_data(args));
    }
    fn warn(&mut self, source: &str, args: &[Value]) {
        console::warn(source, &console::with_data(args));
    }
    fn info(&mut self, source: &str, args: &[Value]) {
        console::info(source, &console::with_data(args));
    }
    fn error_line(&mut self, source: &str, args: &[Value]) {
        console::error(source, &console::with_data(args));
    }
}

struct Savers;
impl nr_chat_handler::seams::Savers for Savers {}

/// chat.js:338-359 `onCredentialsRefreshed` / `onRequestSuccess`, the same composition as the
/// proven rust/nr-chat-handler/examples/f4_handler_probe.rs:202-236.
struct LiveCallbacks {
    shared: Shared,
    model: Value,
    connection_id: Value,
    provider_specific_data: Value,
}
impl nr_chat_core::seams::Callbacks for LiveCallbacks {
    fn on_request_success(&mut self, credentials: &Value) {
        let connection = credentials
            .get("connectionId")
            .cloned()
            .unwrap_or_else(nr_jsw::undefined);
        let model = self.model.clone();
        with_db(&self.shared, (), |db, _| {
            nr_chat_seams::clear_account_error(
                db,
                &mut StderrSink,
                &connection,
                credentials,
                &model,
                now_ms(),
            )
            .map(|_| ())
        });
    }
    fn on_credentials_refreshed(&mut self, new_credentials: &Value) {
        let mut value = new_credentials.clone();
        let specific = value
            .get("providerSpecificData")
            .cloned()
            .unwrap_or_else(|| self.provider_specific_data.clone());
        if let Some(object) = value.as_object_mut() {
            object.insert("existingProviderSpecificData".into(), specific);
            object.insert("testStatus".into(), json!("active"));
        }
        let connection = self.connection_id.clone();
        with_db(&self.shared, (), |db, _| {
            nr_chat_seams::update_provider_credentials(db, &connection, &value, now_ms());
            Ok(())
        });
    }
    fn on_disconnect(&mut self) {}
}

/// `sessionSeed` (chatCore.js:69-76): the client's session, else the account.
fn conversation_tag(call: &Value, provider: &str) -> &'static str {
    let (request, account) = (&call["clientRawRequest"], &call["connectionId"]);
    let session = nr_xlate_shared::utils_session_manager::conversation_session(
        &request["headers"],
        &call["body"],
        account,
        provider,
    );
    let account = account.as_str().unwrap_or_default();
    console::tag_for_session(session.as_deref().unwrap_or(account))
}

struct Core(Shared);
impl nr_chat_handler::seams::ChatCore for Core {
    /// chat.js:312 `handleChatCore(...)` over the live adapters of `nr_chat_live`.
    fn handle_chat_core(&mut self, args: Value) -> Value {
        let (database, handle) = {
            let live = self.0.borrow();
            if live.phase != Phase::Committed {
                return Value::Null;
            }
            (Arc::clone(&live.database), live.gate.handle.clone())
        };
        let info = args.get("modelInfo").cloned().unwrap_or(Value::Null);
        let provider = info.get("provider").and_then(Value::as_str).unwrap_or("");
        // `chatCore.js:549 sharedCtx`: the fields the streaming completion callback and the F5
        // options read after the handoff. Captured before `args` moves into the core.
        let mut ctx = PumpCtx {
            provider: json!(provider),
            model: info.get("model").cloned().unwrap_or(Value::Null),
            connection_id: args
                .get("connectionId")
                .cloned()
                .unwrap_or_else(nr_jsw::undefined),
            // chat.js:89: the client's gateway key. `credentials.apiKey` is the upstream
            // provider's secret and must never reach usage rows. An empty key is keyless
            // (requestDetail.js:146 `apiKey || undefined`).
            api_key: args
                .get("apiKey")
                .filter(|key| nr_jsw::truthy(key))
                .cloned()
                .unwrap_or(Value::Null),
            request_body: args.get("body").cloned().unwrap_or(Value::Null),
            endpoint: args
                .get("clientRawRequest")
                .and_then(|request| request.get("endpoint"))
                .cloned()
                .unwrap_or(Value::Null),
            started_at_ms: self.0.borrow().started_at_ms,
            detail_id: None,
            pxpipe: None,
            pending_handle: None,
            stream_formats: None,
            credentials: Value::Null,
            user_agent: args["clientRawRequest"]["headers"]["user-agent"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
            tag: conversation_tag(&args, provider),
        };
        let mut logger = StdoutLogger { tag: ctx.tag };
        // chatCore.js:146-148 classes a body as streaming unless `stream` is exactly false —
        // the same test the gate applies (`nr_chat_gate::non_streaming`). Only such a body
        // can end with a live upstream body to hand to the axum layer.
        let streaming_class = !matches!(
            args.get("body").and_then(|body| body.get("stream")),
            Some(Value::Bool(false))
        );
        let mut executor = match LiveExecutor::new(provider, handle.clone()) {
            Ok(executor) => executor,
            Err(error) => return self.fail(error),
        };
        if streaming_class {
            executor.enable_live_streaming();
        }
        let mut callbacks = LiveCallbacks {
            shared: Rc::clone(&self.0),
            model: info.get("model").cloned().unwrap_or(Value::Null),
            connection_id: args
                .get("connectionId")
                .cloned()
                .unwrap_or_else(nr_jsw::undefined),
            provider_specific_data: args
                .get("credentials")
                .and_then(|value| value.get("providerSpecificData"))
                .cloned()
                .unwrap_or_else(|| json!({})),
        };
        let mut usage = DbUsage::new(Arc::clone(&database));
        let mut savers = LiveSavers::new(handle.clone(), &database);
        let result = nr_chat_core::handle_chat_core_logged(
            args,
            &mut LiveCoreHooks::new(handle),
            &mut usage,
            &mut LiveTrace,
            &mut NoSink,
            &mut NoRefresh,
            &mut savers,
            &NoBypass,
            &mut executor,
            &mut callbacks,
            &mut logger,
        );
        if let Some(reason) = executor.unsupported.take() {
            return self.fail(reason);
        }
        match result {
            Ok(value) => {
                // chat.js:362 `if (result.success) return result.response;` — with the live
                // handoff the response's bytes stay in the executor's retained body, which
                // `run_handler` moves into the axum answer; the value itself is unchanged.
                if let Some(body) = executor.take_live_body()
                    && live_streaming_outcome(&value)
                {
                    // chatCore.js:558 `buildOnStreamComplete` carries the `streamDetailId`
                    // row (1) was saved under; the seam captured it during the save.
                    ctx.detail_id = usage.last_detail_id.take();
                    ctx.pxpipe = savers.summary.take();
                    // chatCore.js:563 `onTerminal: trackDone`: the pump finishes the handle
                    // the core started; the seam captured it during the start.
                    ctx.pending_handle = usage.last_pending_handle.take();
                    // chatCore.js:559-562: the streaming call's format facts and credentials.
                    ctx.stream_formats = value.get("streamFormats").cloned();
                    ctx.credentials = value.get("credentials").cloned().unwrap_or(Value::Null);
                    let mut live = self.0.borrow_mut();
                    live.live_stream = Some(body);
                    live.live_abort = executor.request_abort_controller();
                    live.live_response = Some(value.clone());
                    live.live_ctx = Some(ctx);
                }
                value
            }
            Err(error) => self.fail(error.to_string()),
        }
    }
}

impl Core {
    /// An internal failure after the commit point: recorded, answered as a Rust 500 by
    /// `run_handler`. The value keeps the handler from retrying another account.
    fn fail(&mut self, reason: String) -> Value {
        self.0.borrow_mut().fatal.get_or_insert(reason);
        Value::Null
    }
}

/// A successful streaming outcome of the core (chat.js:362 takes `result.response`): the
/// status is 2xx, the headers carry `text/event-stream`, and the body slot holds the
/// passthrough chunks, plain text — or null, which is what the live handoff carries: the
/// executor keeps the bytes in the retained body (`nr_chat_live.rs` answers
/// `{"body": null, "chunks": []}`, so the core's `handler_body` falls back to that null).
fn live_streaming_outcome(value: &Value) -> bool {
    if value.get("success") == Some(&Value::Bool(false)) {
        return false;
    }
    let response = &value["response"];
    let status = response["status"].as_i64().unwrap_or(0);
    if !(200..300).contains(&status) {
        return false;
    }
    let sse = response["headers"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            row.get(0)
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case("content-type"))
                && row
                    .get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.to_ascii_lowercase().contains("text/event-stream"))
        })
    });
    sse && matches!(
        response["body"],
        Value::Null | Value::String(_) | Value::Array(_)
    )
}

struct Clock;
impl nr_chat_handler::seams::Clock for Clock {
    fn now_ms(&mut self) -> f64 {
        now_ms()
    }
    fn uuid(&mut self) -> String {
        nr_chat_live::uuid_v4()
    }
}

/// How one handler run ended.
enum RunOutcome {
    /// Node answers: the gate refused, a pre-commit read failed, or a seam is unsupported.
    /// Carries the reason, which standalone reports instead.
    Original(String),
    /// Rust answers with this handler response.
    Answer(Value),
    /// Rust answers with this handler response streamed through the F5/F6 pump over the
    /// retained upstream body (`pipeWithDisconnect`, streamHandler.js:195-259).
    Stream(Value, Box<PumpJob>),
    /// Rust answers through the combo loop of `nr_chat_combo`; nothing is sent yet.
    Combo(Box<nr_chat_handler::ComboPlan>),
}

/// One member of an admitted combo: `handleSingleModelChat(body, model, ...)`.
struct Member {
    body: Value,
    model: String,
    /// One of a fusion panel: the logged request has no tools either (chat.js:151-156).
    panel: bool,
    api_key: Option<String>,
}

fn raw_request(input: &Value, panel: bool) -> Value {
    let mut raw = nr_chat_handler::client_raw_request(input);
    if panel {
        raw["body"] = nr_chat_handler::fusion::without_tools(&raw["body"]);
    }
    raw
}

/// The handler's answer. Before the commit point any failure proxies to Node; after it the
/// request is Rust's and every failure is a Rust 500. A combo `member` is past that point.
fn run_handler(
    database: Arc<Database>,
    url: String,
    input: &Value,
    gate_env: GateEnv,
    member: Option<Member>,
) -> RunOutcome {
    let alone = gate_env.alone;
    let started_at_ms = now_ms();
    let body = member.as_ref().map_or(&input["body"], |m| &m.body).clone();
    let phase = if member.is_some() {
        Phase::Committed
    } else {
        Phase::Pending
    };
    let shared: Shared = Rc::new(RefCell::new(Live {
        database,
        url,
        key_access: None,
        failed: false,
        gate: gate_env,
        body,
        phase,
        fatal: None,
        started_at_ms,
        live_stream: None,
        live_abort: None,
        live_response: None,
        live_ctx: None,
        deferred: None,
    }));
    let mut auth = Auth(Rc::clone(&shared));
    let mut settings = Settings(Rc::clone(&shared));
    let mut models = Models(Rc::clone(&shared));
    let mut refresh = Refresh(Rc::clone(&shared));
    let mut key_access = KeyAccess(Rc::clone(&shared));
    let mut bypass = Bypass;
    let mut router = Router;
    let mut logger = Logger;
    let mut savers = Savers;
    let mut core = Core(Rc::clone(&shared));
    let mut clock = Clock;
    let mut seams = nr_chat_handler::seams::HandlerSeams {
        auth: &mut auth,
        settings: &mut settings,
        models: &mut models,
        refresh: &mut refresh,
        key_access: &mut key_access,
        bypass: &mut bypass,
        router: &mut router,
        logger: &mut logger,
        savers: &mut savers,
        chat_core: &mut core,
        clock: &mut clock,
    };
    let outcome = match &member {
        None => nr_chat_handler::handle_chat_with_seams(input, None, &mut seams),
        Some(member) => nr_chat_handler::handle_single_model(
            input,
            &raw_request(input, member.panel),
            &member.body,
            &member.model,
            member.api_key.as_deref(),
            &mut seams,
        ),
    };
    if member.is_none()
        && let Ok(nr_chat_handler::HandlerOutcome::Combo(plan)) = outcome
    {
        return match nr_chat_combo::admit(&shared, *plan, alone) {
            _ if shared.borrow().failed => RunOutcome::Original(READ_FAILED.to_owned()),
            Ok(plan) => RunOutcome::Combo(Box::new(plan)),
            Err(reason) => {
                std::eprintln!("[RUST-CHAT] deferred to Node: {reason}");
                RunOutcome::Original(reason)
            }
        };
    }
    let mut live = shared.borrow_mut();
    let stream = live.live_stream.take();
    let abort = live.live_abort.take();
    let stream_response = live.live_response.take();
    let stream_ctx = live.live_ctx.take();
    match live.phase {
        Phase::Committed => {
            if let Some(reason) = &live.fatal {
                return committed_failure(reason);
            }
            match outcome {
                Ok(nr_chat_handler::HandlerOutcome::Response(value)) => {
                    if let Some(body) = stream {
                        let response = stream_response
                            .map(|outcome| outcome["response"].clone())
                            .unwrap_or(value);
                        return RunOutcome::Stream(
                            response,
                            Box::new(PumpJob {
                                body,
                                abort: abort.unwrap_or_default(),
                                database: Arc::clone(&live.database),
                                ctx: stream_ctx.unwrap_or(PumpCtx {
                                    provider: Value::Null,
                                    model: Value::Null,
                                    connection_id: Value::Null,
                                    api_key: Value::Null,
                                    request_body: live.body.clone(),
                                    endpoint: Value::Null,
                                    started_at_ms,
                                    detail_id: None,
                                    pxpipe: None,
                                    pending_handle: None,
                                    stream_formats: None,
                                    credentials: Value::Null,
                                    user_agent: String::new(),
                                    tag: "",
                                }),
                            }),
                        );
                    }
                    RunOutcome::Answer(value)
                }
                Ok(nr_chat_handler::HandlerOutcome::Combo(plan)) => RunOutcome::Combo(plan),
                Err(error) => committed_failure(&format!("{error:?}")),
            }
        }
        Phase::Deferred => RunOutcome::Original(
            live.deferred
                .take()
                .unwrap_or_else(|| READ_FAILED.to_owned()),
        ),
        Phase::Pending if live.failed => RunOutcome::Original(READ_FAILED.to_owned()),
        Phase::Pending => match outcome {
            Ok(nr_chat_handler::HandlerOutcome::Response(value)) => RunOutcome::Answer(value),
            Ok(nr_chat_handler::HandlerOutcome::Combo(plan)) => RunOutcome::Combo(plan),
            Err(nr_chat_handler::HandlerError::Unsupported(reason)) => RunOutcome::Original(reason),
            Err(nr_chat_handler::HandlerError::InvalidJson) => {
                RunOutcome::Original("invalid request body".to_owned())
            }
        },
    }
}

/// A committed request that failed inside Rust. The reason goes to stderr only: it never
/// carries the request body or credentials.
fn committed_failure(reason: &str) -> RunOutcome {
    eprintln!("[RUST-CHAT] internal failure after commit: {reason}");
    RunOutcome::Answer(nr_chat_handler::error_response(500, "Internal error"))
}

/// This slice's pump: `pipeWithDisconnect` (open-sse/utils/streamHandler.js:195-259) driven by
/// the F7 [`LiveStream`] state machine over the retained upstream body. The tokio side reads
/// the upstream `BodyStream` (and watches the client sink for a disconnect) and forwards pump
/// messages to a `spawn_blocking` thread that owns the machine; the machine's `PipeEffect`s
/// are executed there: `streamHandler.js` timers become tokio tasks reporting back through
/// the same channel, `Abort`/`CancelReader` cut the upstream request through its abort
/// controller, `EmitTerminal` writes the abort terminal bytes, and the F5 transform's output
/// strings stream to the client. The completion callback is `buildOnStreamComplete`
/// (open-sse/handlers/chatCore/streamingHandler.js:132-157): it persists the flushed usage and
/// logs the `📊 DONE` line.
fn streaming_body(job: PumpJob, logger: SendLogger) -> Body {
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(16);
    let (pump_tx, mut pump_rx) = tokio::sync::mpsc::unbounded_channel::<PumpMsg>();
    // The reader watches the client sink through this clone: `closed()` fires when the axum
    // body's receiver is dropped (streamHandler.js:171-175 cancel → handleDisconnect).
    let watcher_tx = tx.clone();
    let upstream_tx = pump_tx.clone();
    let PumpJob {
        body,
        abort,
        database,
        ctx,
    } = job;
    tokio::spawn(async move {
        let mut body = body;
        loop {
            tokio::select! {
                item = body.next() => match item {
                    Some(Ok(chunk)) => {
                        if upstream_tx.send(PumpMsg::Chunk(chunk)).is_err() {
                            return;
                        }
                    }
                    Some(Err(error)) => {
                        let _ = upstream_tx.send(PumpMsg::ReadError {
                            name: error.name,
                            message: error.message,
                        });
                        return;
                    }
                    None => {
                        let _ = upstream_tx.send(PumpMsg::Eof);
                        return;
                    }
                },
                () = watcher_tx.closed() => {
                    let _ = upstream_tx.send(PumpMsg::Disconnected);
                    return;
                }
            }
        }
    });
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let table = Arc::new(Mutex::new(TimerTable {
            next: 1,
            tasks: HashMap::new(),
        }));
        let mut hooks = PumpHooks {
            table: Arc::clone(&table),
            fire: pump_tx.clone(),
            handle: handle.clone(),
        };
        let io_hooks = PumpHooks {
            table,
            fire: pump_tx.clone(),
            handle,
        };
        let provider = nr_jsw::js_to_string(&ctx.provider);
        let model = nr_jsw::js_to_string(&ctx.model);
        // `streamingHandler.js:38` `needsTranslation(targetFormat, sourceFormat)` =
        // `sourceFormat !== targetFormat`: the transform translates iff the client format
        // differs from the provider's response format; otherwise the passthrough transform
        // (which has no tool-name map, :42).
        let options = match &ctx.stream_formats {
            Some(formats)
                if nr_chat_core::streaming::translates_stream(
                    &provider,
                    formats,
                    &ctx.user_agent,
                ) =>
            {
                SseStreamOptions::translate(
                    formats.get("target").cloned().unwrap_or(Value::Null),
                    formats.get("source").cloned().unwrap_or(Value::Null),
                    ctx.provider.clone(),
                    formats.get("toolNameMap").cloned().unwrap_or(Value::Null),
                    ctx.model.clone(),
                    ctx.connection_id.clone(),
                    ctx.request_body.clone(),
                    ctx.api_key.clone(),
                    formats
                        .get("customToolNames")
                        .cloned()
                        .unwrap_or(Value::Null),
                    ctx.credentials.clone(),
                    STREAM_DEBUG_ENABLED,
                )
            }
            _ => SseStreamOptions::passthrough(
                ctx.provider.clone(),
                ctx.model.clone(),
                ctx.connection_id.clone(),
                ctx.request_body.clone(),
                ctx.api_key.clone(),
                json!({"$map": []}),
                STREAM_DEBUG_ENABLED,
            ),
        };
        let live = match LiveStream::new(
            options,
            &provider,
            &model,
            nr_chat_live::live_stall_timeout_ms(&provider),
            &mut hooks,
        ) {
            Ok(mut live) => {
                let client_format = ctx
                    .stream_formats
                    .as_ref()
                    .and_then(|formats| formats.get("source"))
                    .cloned()
                    .unwrap_or_else(|| json!("openai"));
                // streamingHandler.js:99-102: Responses on both sides ends in `response.failed`.
                let responses = client_format == "openai-responses"
                    && ctx
                        .stream_formats
                        .as_ref()
                        .is_some_and(|f| f["target"] == client_format);
                live.set_terminal(Box::new(move |message| {
                    if responses {
                        aborted_responses_bytes()
                    } else {
                        stream_error_bytes_for_format(message, &client_format)
                    }
                }));
                if let Some(handle) = ctx.pending_handle {
                    let mut finish = DbUsage::new(Arc::clone(&database));
                    let mut activity = DbUsage::new(Arc::clone(&database));
                    live.controller.set_callbacks(
                        Some(Box::new(move || finish.finish_handle(handle, false))),
                        Some(Box::new(move || activity.touch_handle(handle))),
                    );
                }
                live
            }
            Err(error) => {
                eprintln!("[RUST-CHAT] live pump failed to start: {error}");
                return;
            }
        };
        let mut run = PumpRun {
            live,
            hooks,
            io_hooks,
            usage: DbUsage::new(Arc::clone(&database)),
            complete_usage: DbUsage::new(Arc::clone(&database)).with_pxpipe(ctx.pxpipe),
            done: DoneCtx {
                provider: ctx.provider,
                model: ctx.model,
                connection_id: ctx.connection_id,
                api_key: ctx.api_key,
                endpoint: ctx.endpoint,
                started_at_ms: ctx.started_at_ms,
                detail_id: ctx.detail_id,
                pending_handle: ctx.pending_handle,
                translated_body: ctx.request_body.clone(),
            },
            done_line: None,
            logger,
            sink_logger: SendLogger(Box::new(StdoutLogger { tag: ctx.tag })),
            debug_enabled: STREAM_DEBUG_ENABLED,
            tx,
            request_abort: abort,
        };
        // streamHandler.js:230-231: armStall before piping, then the pipe-start debug line.
        let start_effects = run.live.start(&mut run.hooks, &mut run.logger);
        run_effects(start_effects, &mut run);
        while let Some(message) = pump_rx.blocking_recv() {
            if !run.process(message) {
                break;
            }
        }
        // `CloseOutput`: dropping `tx` closes the client sink exactly once.
    });
    // tokio's Receiver is not a Stream; recv() doubles as the poll.
    Body::from_stream(futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    }))
}

/// One message the pump thread reacts to (the `pipeWithDisconnect` read loop's observations,
/// plus timer firings).
enum PumpMsg {
    Chunk(Vec<u8>),
    Eof,
    ReadError { name: String, message: String },
    Disconnected,
    Timer { id: u64, generation: u64 },
}

/// `setTimeout`/`clearTimeout` of streamHandler.js as tokio tasks reporting back to the pump
/// thread. Watchdog deadlines carry their `ArmTimer` generation; the JS-adjacent timers (the
/// controller's 500 ms disconnect abort, the stream's completion flush) carry generation 0.
struct TimerTable {
    next: u64,
    tasks: HashMap<u64, tokio::task::JoinHandle<()>>,
}

struct PumpHooks {
    table: Arc<Mutex<TimerTable>>,
    fire: tokio::sync::mpsc::UnboundedSender<PumpMsg>,
    handle: tokio::runtime::Handle,
}

impl PumpHooks {
    fn arm(&self, delay_ms: f64, generation: u64) -> u64 {
        let mut table = self.table.lock().expect("pump timer table");
        let id = table.next;
        table.next += 1;
        let fire = self.fire.clone();
        let delay = Duration::from_millis(delay_ms.max(0.0) as u64);
        table.tasks.insert(
            id,
            self.handle.spawn(async move {
                tokio::time::sleep(delay).await;
                let _ = fire.send(PumpMsg::Timer { id, generation });
            }),
        );
        id
    }

    fn cancel(&self, id: u64) {
        if let Some(task) = self
            .table
            .lock()
            .expect("pump timer table")
            .tasks
            .remove(&id)
        {
            task.abort();
        }
    }
}

impl CoreHooks for PumpHooks {
    fn now_ms(&mut self) -> f64 {
        now_ms()
    }
    // Only requestDetail's random seeding reads it; the passthrough stream never does.
    fn random(&mut self) -> f64 {
        0.5
    }
    fn uuid(&mut self) -> String {
        nr_chat_live::uuid_v4()
    }
    fn set_timer(&mut self, delay_ms: f64) -> u64 {
        self.arm(delay_ms, 0)
    }
    fn clear_timer(&mut self, id: u64) {
        self.cancel(id)
    }
}

/// `dyn Logger` is not `Send`; the pump thread crosses `spawn_blocking` with one.
struct SendLogger(Box<dyn PumpLogger + Send>);

impl PumpLogger for SendLogger {
    fn debug(&mut self, tag: &str, message: &str) {
        self.0.debug(tag, message)
    }
    fn line(&mut self, req_tag: &str, icon: &str, text: &str) {
        self.0.line(req_tag, icon, text)
    }
    fn error_line(&mut self, req_tag: &str, icon: &str, text: &str) {
        self.0.error_line(req_tag, icon, text)
    }
    fn fmt_think(&self, thinking: &Value) -> String {
        self.0.fmt_think(thinking)
    }
    fn tag_for_session(&self, seed: &str) -> String {
        self.0.tag_for_session(seed)
    }
}

/// The fields `buildOnStreamComplete` reads from `sharedCtx`.
struct DoneCtx {
    provider: Value,
    model: Value,
    connection_id: Value,
    api_key: Value,
    endpoint: Value,
    started_at_ms: f64,
    /// `streamingHandler.js:130` `streamDetailId`: row (1)'s id; row (2) updates that row.
    detail_id: Option<String>,
    /// `chatCore.js:563` `onTerminal: trackDone`: the handle the core started; the pump's
    /// terminal callback finishes it (`stream.js:116 finalizeStream`).
    pending_handle: Option<nr_db::repos::usage_repo::PendingHandle>,
    /// `streamingHandler.js:141` `finalBody || translatedBody`: the request body as the core
    /// translated it (`chatCore.js:431` `finalBody`, `chatCore.js:203` the model rewrite).
    translated_body: Value,
}

/// One pump thread: the machine, its two `SseIo`-facing hook instances over one timer table,
/// the seam stores, and the client sink.
struct PumpRun {
    live: LiveStream,
    hooks: PumpHooks,
    io_hooks: PumpHooks,
    usage: DbUsage,
    complete_usage: DbUsage,
    done: DoneCtx,
    done_line: Option<String>,
    logger: SendLogger,
    /// The tap sink's own logger handle: the machine call holds `logger` while the sink
    /// dispatches. Both are `StdoutLogger` (the pump's one injected logger), so the
    /// sink's rows print exactly as `run_effects` prints them.
    sink_logger: SendLogger,
    debug_enabled: bool,
    tx: tokio::sync::mpsc::Sender<Result<Bytes, std::io::Error>>,
    request_abort: nr_executors::AbortController,
}

impl PumpRun {
    /// One pump event; `false` when the pipe is over and the client sink must close.
    fn process(&mut self, message: PumpMsg) -> bool {
        let ended = matches!(
            message,
            PumpMsg::Eof | PumpMsg::Disconnected | PumpMsg::ReadError { .. }
        );
        let mut out: Vec<String> = Vec::new();
        // The tap effects dispatch synchronously through the sink, in the order the JS
        // pipe observes them: a chunk's dbg/clear/arm before the transform runs
        // (streamHandler.js:238-254), the EOF dbg/clear before the F5 flush (:253), and
        // the complete dbg/clear before the controller's onFinish (:229). The sink hands
        // an `ArmTimer`'s pump id back and the machine records it on the watchdog BEFORE
        // the transform runs, so a transform error's clear names the freshly armed
        // deadline (a post-call acknowledgement leaked the new timer into an
        // already-errored stream). Effects the sink cannot dispatch run through
        // `run_effects` afterwards.
        let mut deferred: Vec<PipeEffect> = Vec::new();
        let effects = {
            let PumpRun {
                live,
                hooks,
                io_hooks,
                usage,
                complete_usage,
                done,
                done_line,
                logger,
                sink_logger,
                debug_enabled,
                ..
            } = self;
            let mut complete = done_callback(done, complete_usage, done_line);
            let mut dbg = |tag: &str, text: &str| {
                if *debug_enabled {
                    println!("[{tag}] {text}");
                }
            };
            let mut time = console::time;
            // `chatCore.js:563` `onTerminal: trackDone` = `pending.finish()` at the stream's
            // terminal (`stream.js:116 finalizeStream`). The repo's pending state is
            // process-global and its handle is `Copy`, so the pump finishes the handle the
            // pre-pump `DbUsage` started through its own `DbUsage` on the same database.
            let terminal_handle = done.pending_handle;
            let terminal_database = Arc::clone(usage.database());
            let mut terminal = || {
                if let Some(handle) = terminal_handle {
                    // A fresh `DbUsage` over the same database: the repo's pending state is
                    // process-global and the handle is `Copy`, so this finishes the handle the
                    // pre-pump seam started without borrowing `complete_usage`.
                    DbUsage::new(Arc::clone(&terminal_database)).finish_handle(handle, false);
                }
            };
            let mut io = SseIo {
                hooks: io_hooks,
                usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: Some(&mut complete),
                time_string: &mut time,
                on_terminal: Some(&mut terminal),
            };
            // The sink borrows its own timer-table handle: the machine call holds `hooks`
            // meanwhile, and the table and channel are shared state, so both instances arm
            // and cancel the same timers in one sequence.
            let sink_hooks = PumpHooks {
                table: Arc::clone(&hooks.table),
                fire: hooks.fire.clone(),
                handle: hooks.handle.clone(),
            };
            let mut sink =
                |effect: PipeEffect| match dispatch_tap_effect(effect, &sink_hooks, sink_logger) {
                    TapDispatch::Armed(id) => Some(id),
                    TapDispatch::Handled => None,
                    TapDispatch::Deferred(effect) => {
                        deferred.push(effect);
                        None
                    }
                };
            match message {
                PumpMsg::Chunk(chunk) => {
                    live.on_raw_chunk_with(&chunk, &mut io, &mut out, hooks, logger, &mut sink)
                }
                PumpMsg::Timer { id, generation } => {
                    live.on_timer(id, generation, &mut io, &mut out, hooks, logger)
                }
                PumpMsg::Eof => {
                    live.on_upstream_eof_with(&mut io, &mut out, hooks, logger, &mut sink)
                }
                PumpMsg::Disconnected => live.on_disconnect("client_closed", hooks, logger),
                PumpMsg::ReadError { name, message } => {
                    let error = StreamError {
                        name,
                        message,
                        stack: None,
                    };
                    live.on_read_error(&error, hooks, logger)
                }
            }
        };
        let mut late = deferred;
        late.extend(effects);
        run_effects(late, self);
        // buildOnStreamComplete's log line (streamingHandler.js:156); kept out of the closure
        // so the one injected logger stays free for the machine's calls.
        if let Some(line) = self.done_line.take() {
            self.logger.line("", "📊", &line);
        }
        for text in out {
            let _ = self.tx.blocking_send(Ok(Bytes::from(text)));
        }
        !ended
    }
}

/// `buildOnStreamComplete` (open-sse/handlers/chatCore/streamingHandler.js:132-157): the
/// latency, the completion's requestDetails row update (`:140-152`, F7b a), the silent usage
/// save, the `📊 DONE` line. The math and the exact clock reads (falsy-`ttftAt` latency read,
/// `total`, the detail timestamp, the silent-usage timestamp) live in
/// [`nr_chat_core::streaming::stream_completion`]; this closure only hands it the real clock
/// and writes the results through the pump's saver.
fn done_callback<'a>(
    done: &'a DoneCtx,
    complete_usage: &'a mut DbUsage,
    slot: &'a mut Option<String>,
) -> impl FnMut(Value, Value, Value) + 'a {
    move |content: Value, tokens: Value, ttft: Value| {
        let completion = nr_chat_core::streaming::stream_completion(
            &nr_chat_core::streaming::StreamCompletionCtx {
                provider: done.provider.clone(),
                model: done.model.clone(),
                connection_id: done.connection_id.clone(),
                api_key: done.api_key.clone(),
                endpoint: done.endpoint.clone(),
                translated_body: done.translated_body.clone(),
                detail_id: done.detail_id.clone(),
                started_at_ms: done.started_at_ms,
            },
            &content,
            &tokens,
            &ttft,
            &mut || now_ms(),
        );
        if done.detail_id.is_some() {
            complete_usage.save_request_detail(json!([completion.detail]));
        }
        if let Some(usage_row) = completion.usage {
            complete_usage.save_request_usage(json!([usage_row]));
        }
        // streamingHandler.js:156 `log.line(reqTag, "📊", formatDoneLine({usage, latency}))`;
        // kept out of the closure body so the one injected logger stays free.
        *slot = Some(completion.done_line);
    }
}

/// The result of dispatching one tap effect over the disjoint pump fields.
enum TapDispatch {
    /// An `ArmTimer` created pump timer `id`, handed back through the sink so the
    /// machine records it on the watchdog before the transform runs (`ArmTimer` never
    /// comes back from `run_effects` in practice; the `Some` there is defensive).
    Armed(u64),
    /// Dispatched.
    Handled,
    /// Not a tap effect: `run_effects` owns the error/abort/terminal paths.
    Deferred(PipeEffect),
}

/// Dispatches one tap effect (`Debug`/`Activity`/`ClearTimer`/`ArmTimer`, the only
/// effects `raw_chunk_effects`, `eof_effects` and `complete_effects` produce) against the
/// disjoint `hooks`/`logger` fields; shared with `run_effects`, which applies the same
/// arms over the whole `PumpRun`.
fn dispatch_tap_effect(
    effect: PipeEffect,
    hooks: &PumpHooks,
    logger: &mut SendLogger,
) -> TapDispatch {
    match effect {
        PipeEffect::Debug(message) => {
            logger.debug(DEBUG_TAG, &message);
            TapDispatch::Handled
        }
        PipeEffect::ArmTimer {
            generation,
            delay_ms,
        } => TapDispatch::Armed(hooks.arm(delay_ms as f64, generation)),
        PipeEffect::ClearTimer(id) => {
            hooks.cancel(id);
            TapDispatch::Handled
        }
        // Activity already ran through the controller before the transform.
        PipeEffect::Activity => TapDispatch::Handled,
        other => TapDispatch::Deferred(other),
    }
}

/// Executes the machine's effects against the real world (streamHandler.js:249-259 wiring).
/// The tap effects share [`dispatch_tap_effect`]; only the machine's own error/abort/
/// terminal effects are handled here.
fn run_effects(effects: Vec<PipeEffect>, run: &mut PumpRun) {
    let PumpRun {
        live,
        hooks,
        logger,
        tx,
        request_abort,
        ..
    } = run;
    for effect in effects {
        match dispatch_tap_effect(effect, hooks, logger) {
            TapDispatch::Armed(id) => live.watchdog.timer_armed(id),
            TapDispatch::Handled => {}
            TapDispatch::Deferred(effect) => match effect {
                // `streamHandler.js:225-227`: handleError already ran inside the machine;
                // AbortWriter is the upstream writable, separately closed by Abort.
                PipeEffect::HandleError | PipeEffect::AbortWriter => {}
                // The executor's controller owns the request signal the upstream body listens on.
                PipeEffect::Abort | PipeEffect::CancelReader => request_abort.abort_default(),
                PipeEffect::EmitTerminal => {
                    if let Some(terminal) = live.take_terminal() {
                        let message = live.watchdog.abort_message().to_owned();
                        let _ = tx.blocking_send(Ok(Bytes::from(terminal(&message))));
                    }
                }
                PipeEffect::CloseOutput => {}
                PipeEffect::ErrorOutput => {
                    let _ = tx.blocking_send(Err(std::io::Error::other("upstream stream error")));
                }
                // The four tap effects are dispatched by `dispatch_tap_effect` above.
                PipeEffect::Debug(_)
                | PipeEffect::Activity
                | PipeEffect::ClearTimer(_)
                | PipeEffect::ArmTimer { .. } => {}
            },
        }
    }
}

fn aborted_responses_bytes() -> Vec<u8> {
    let value =
        nr_xlate_shared::utils_responses_stream_helpers::build_aborted_responses_terminal_bytes();
    byte_values(value.unwrap_or(Value::Null))
}

/// The bytes of a `{"$bytes": [...]}` value.
fn byte_values(value: Value) -> Vec<u8> {
    let bytes = value["$bytes"].as_array();
    let byte = |byte: &Value| byte.as_u64().and_then(|n| u8::try_from(n).ok());
    bytes.into_iter().flatten().filter_map(byte).collect()
}

/// streamingHandler.js:102 uses the effective client format for terminal errors.
fn stream_error_bytes_for_format(message: &str, client_format: &Value) -> Vec<u8> {
    nr_xlate_shared::utils_stream_helpers::build_stream_error_bytes(
        json!(504),
        json!(message),
        client_format.clone(),
    )
    .ok()
    .and_then(|value| {
        value.get("$bytes").and_then(Value::as_array).map(|bytes| {
            bytes
                .iter()
                .filter_map(|byte| byte.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect()
        })
    })
    .unwrap_or_default()
}

/// `NR_RUST_CHAT=1` turns the Rust path on; off by default.
fn rust_chat_enabled() -> bool {
    std::env::var("NR_RUST_CHAT").is_ok_and(|value| value == "1")
}

/// Any proxy environment variable proxyFetch.js would honor.
fn env_proxy_set() -> bool {
    nr_chat_live::env_proxy_set()
}

pub async fn handle(route: &str, params: HashMap<String, String>, req: Request) -> Response {
    // Locality admission before dispatch (closes the hybrid-chat remote-auth bypass): a
    // Rust chat answer — including the OPTIONS preflight — is for verified local callers
    // only. Everything else (remote peer, proxy hop, hostile Origin, no PeerContext) falls
    // back to the original BEFORE any body parse or Rust response, so the original's
    // middleware keeps owning remote auth exactly as in the pure-Node deployment: it
    // re-derives locality from the injected x-real-ip and answers 401 itself.
    // Standalone (ADR-055) has no original middleware: it answers the 401 itself, and its
    // Rust chat path is on without NR_RUST_CHAT.
    let standalone = standalone(&req);
    if !chat_local(&req) {
        if standalone {
            return remote_refusal();
        }
        return fallback(req, "").await;
    }
    let enabled = standalone || rust_chat_enabled();
    let switch = std::env::var("NR_RUST_LOGINS").ok();
    let logins = nr_chat_gate::owns_logins(standalone, switch.as_deref());
    handle_switched(route, params, req, enabled, env_proxy_set(), logins).await
}

async fn handle_switched(
    route: &str,
    _params: HashMap<String, String>,
    req: Request,
    enabled: bool,
    env_proxy: bool,
    logins: bool,
) -> Response {
    if route == "OPTIONS /v1/chat/completions" {
        return Response::builder()
            .status(StatusCode::OK)
            .header("access-control-allow-origin", "*")
            .header("access-control-allow-methods", "GET, POST, OPTIONS")
            .header("access-control-allow-headers", "*")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }
    let (parts, body) = req.into_parts();
    let bytes = match to_bytes(body, MAX_BODY).await {
        Ok(bytes) => bytes,
        Err(_) => {
            let req = Request::from_parts(parts, Body::empty());
            return fallback(req, "request body too large or unreadable").await;
        }
    };
    let request = Request::from_parts(parts.clone(), Body::from(bytes.clone()));
    let headers = headers_value(&request);
    let body_json = match serde_json::from_slice::<Value>(&bytes) {
        Ok(value) => value,
        Err(_) => {
            let value = json!({"status":400,"headers":[["access-control-allow-origin","*"],["content-type","application/json"]],"body":{"error":{"message":"Invalid JSON body","type":"invalid_request_error","code":"bad_request"}}});
            return response_from_handler(value);
        }
    };
    // chat.js:58 reads `body.model`: a JSON `null` body throws there in the original.
    if body_json.is_null() {
        let req = Request::from_parts(parts, Body::from(bytes));
        return fallback(req, "null request body").await;
    }
    // No database (or a failed open): the original holds the ground truth.
    let database = request
        .extensions()
        .get::<Option<Arc<Database>>>()
        .cloned()
        .flatten();
    // `request.url` is absolute in the original (keyAccess.js:59 reads its `?key=`).
    let host = headers["host"].as_str().filter(|host| !host.is_empty());
    let (Some(database), Some(host)) = (database, host) else {
        let req = Request::from_parts(parts, Body::from(bytes));
        return fallback(req, "chat needs a database and a Host header").await;
    };
    let url = format!("http://{host}{}", request.uri());
    let input = Arc::new(json!({"body":body_json,"headers":headers,"url":url}));
    let committed = Arc::new(AtomicBool::new(false));
    let gate_env = GateEnv {
        enabled,
        env_proxy,
        logins,
        alone: standalone(&request),
        handle: tokio::runtime::Handle::current(),
        committed: Arc::clone(&committed),
    };
    let answer = tokio::task::spawn_blocking({
        let (database, url) = (Arc::clone(&database), url.clone());
        let (input, gate_env) = (Arc::clone(&input), gate_env.clone());
        move || run_handler(database, url, &input, gate_env, None)
    })
    .await;
    match answer {
        Ok(RunOutcome::Combo(plan)) => {
            nr_chat_combo::serve(nr_chat_combo::ComboJob {
                database,
                url,
                input,
                gate: gate_env,
                plan: *plan,
            })
            .await
        }
        Ok(RunOutcome::Answer(value)) => response_from_handler(value),
        Ok(RunOutcome::Stream(value, job)) => {
            let logger = StdoutLogger { tag: job.ctx.tag };
            response_from_stream(value, streaming_body(*job, SendLogger(Box::new(logger))))
        }
        Ok(RunOutcome::Original(reason)) => {
            fallback(Request::from_parts(parts, Body::from(bytes)), &reason).await
        }
        // A panic after the commit point must not hand the request to Node a second time.
        Err(_) if committed.load(Ordering::SeqCst) => {
            eprintln!("[RUST-CHAT] internal failure after commit: handler panicked");
            response_from_handler(nr_chat_handler::error_response(500, "Internal error"))
        }
        Err(_) => {
            let req = Request::from_parts(parts, Body::from(bytes));
            fallback(req, "the Rust chat handler failed before the commit point").await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn post(
        database: Option<Database>,
        headers: &[(&str, &str)],
        body: &str,
    ) -> (u16, String) {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let mut request = builder.body(Body::from(body.to_owned())).unwrap();
        request.extensions_mut().insert(database.map(Arc::new));
        request
            .extensions_mut()
            .insert(peer_context("127.0.0.1", false));
        let response = handle("POST /v1/chat/completions", HashMap::new(), request).await;
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn database(temp: &tempfile::TempDir) -> Database {
        Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap()
    }

    /// The PeerContext `peer::normalize_request` derives for a real connection on the
    /// front door's listener. Tests that exercise the production `handle` entry must
    /// present one, exactly as the wired middleware does for every HTTP request.
    fn peer_context(ip: &str, via_proxy: bool) -> crate::peer::PeerContext {
        let tcp_peer: std::net::SocketAddr = if ip.contains(':') {
            format!("[{ip}]:51000").parse().unwrap()
        } else {
            format!("{ip}:51000").parse().unwrap()
        };
        crate::peer::PeerContext {
            tcp_peer,
            effective_client_ip: ip.to_owned(),
            via_proxy,
        }
    }

    // Without an `Original` extension a fallback answers a bare 500 with an empty body: the
    // tests read that as "proxied to Node".
    const PROXIED: (u16, &str) = (500, "");

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn require_api_key_answers_401_before_the_model_check() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        db.call("updateSettings", &[json!({"requireApiKey": true})])
            .unwrap()
            .unwrap();
        let (status, body) = post(Some(db), &[], "{}").await;
        assert_eq!(status, 401);
        assert_eq!(
            body,
            r#"{"error":{"message":"Missing API key","type":"authentication_error","code":"invalid_api_key"}}"#
        );
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unknown_key_is_invalid_when_keys_are_required() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        db.call("updateSettings", &[json!({"requireApiKey": true})])
            .unwrap()
            .unwrap();
        let auth = concat!("Bearer ", "unknown-test-key-only");
        let (status, body) = post(
            Some(db),
            &[("authorization", auth)],
            r#"{"model":"gpt-4o"}"#,
        )
        .await;
        assert_eq!(status, 401);
        assert!(body.contains("Invalid API key"), "{body}");
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn missing_model_is_400_when_keys_are_not_required() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        db.call("updateSettings", &[json!({"requireApiKey": false})])
            .unwrap()
            .unwrap();
        let (status, body) = post(Some(db), &[], "{}").await;
        assert_eq!(status, 400);
        assert!(body.contains("Missing model"), "{body}");
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn valid_requests_combos_and_odd_bodies_go_to_the_original() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(database(&temp));
        db.call("updateSettings", &[json!({"requireApiKey": false})])
            .unwrap()
            .unwrap();
        db.call(
            "createCombo",
            &[json!({"name": "team", "models": ["openai/gpt-4o"]})],
        )
        .unwrap()
        .unwrap();
        for body in [
            r#"{"model":"gpt-4o"}"#,
            r#"{"model":"team"}"#,
            r#"{"model":5}"#,
            "null",
        ] {
            let mut request = Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("host", "127.0.0.1:20440")
                .body(Body::from(body))
                .unwrap();
            request.extensions_mut().insert(Some(Arc::clone(&db)));
            request
                .extensions_mut()
                .insert(peer_context("127.0.0.1", false));
            let response = handle("POST /v1/chat/completions", HashMap::new(), request).await;
            let status = response.status().as_u16();
            let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert_eq!(
                (status, std::str::from_utf8(&bytes).unwrap()),
                PROXIED,
                "{body}"
            );
        }
        nr_db::runtime::reset();
    }

    #[tokio::test]
    async fn no_database_goes_to_the_original() {
        let (status, body) = post(None, &[], "{}").await;
        assert_eq!((status, body.as_str()), PROXIED);
    }

    // ---- Standalone (ADR-055) ----------------------------------------------------

    const REMOTE_401: &str = r#"{"error":"API key required for remote API access"}"#;

    /// One request through the generated router with a standalone `Original`, as `serve`
    /// wires it.
    async fn standalone_send(
        database: Option<Arc<Database>>,
        method: &str,
        uri: &str,
        peer: &str,
        body: &str,
    ) -> (u16, String) {
        use tower::ServiceExt;
        let original = Original::standalone();
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "127.0.0.1:20440")
            .body(Body::from(body.to_owned()))
            .unwrap();
        request.extensions_mut().insert(original.clone());
        request.extensions_mut().insert(database);
        request.extensions_mut().insert(peer_context(peer, false));
        let router = crate::units::router().with_state(original);
        outcome(router.oneshot(request).await.unwrap()).await
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn standalone_provider_overrides_routes() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(database(&temp));
        let path = "/api/providers/claude/overrides";
        let answer = standalone_send(Some(db.clone()), "GET", path, "127.0.0.1", "").await;
        assert_eq!(answer.0, 200, "{}", answer.1);
        let body: Value = serde_json::from_str(&answer.1).unwrap();
        assert!(
            body["builtinHeaders"]
                .as_object()
                .is_some_and(|h| !h.is_empty())
        );
        let alias = standalone_send(
            Some(db.clone()),
            "GET",
            "/api/providers/cc/overrides",
            "127.0.0.1",
            "",
        )
        .await;
        assert_eq!(answer, alias);
        let saved = |db: &Arc<Database>| {
            db.call("getSettings", &[]).unwrap().unwrap()["providerOverrides"]["claude"].clone()
        };
        // (payload, status, the answer's headers, the saved headers)
        for (payload, status, shown, stored) in [
            (r#"{"headers":{"Authorization":"fake"}}"#, 400, None, None),
            (r#"{"headers":{"X-Token":"[REDACTED]"}}"#, 400, None, None),
            (
                r#"{"headers":{"X-Test":"value","X-Token":"fake-secret"}}"#,
                200,
                Some(json!({"X-Test":"value","X-Token":"[REDACTED]"})),
                Some(json!({"X-Test":"value","X-Token":"fake-secret"})),
            ),
            // The form is filled from GET: the placeholder keeps the saved value.
            (
                r#"{"headers":{"X-Test":"new","X-Token":"[REDACTED]"}}"#,
                200,
                Some(json!({"X-Test":"new","X-Token":"[REDACTED]"})),
                Some(json!({"X-Test":"new","X-Token":"fake-secret"})),
            ),
            (r#"{"headers":{}}"#, 200, Some(json!({})), None),
        ] {
            let answer = standalone_send(Some(db.clone()), "PUT", path, "127.0.0.1", payload).await;
            assert_eq!(answer.0, status, "{}", answer.1);
            assert!(!answer.1.contains("fake-secret"));
            if let Some(shown) = shown {
                let body: Value = serde_json::from_str(&answer.1).unwrap();
                assert_eq!(body["headers"], shown);
            }
            assert_eq!(saved(&db).get("headers").cloned(), stored, "{payload}");
        }
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn standalone_providers_client_route() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(database(&temp));
        for (name, active) in [("a", true), ("b", false)] {
            db.call("createProviderConnection", &[json!({"provider":"glm","authType":"apikey","name":name,"isActive":active,"apiKey":"fake-only"})]).unwrap().unwrap();
        }
        let answer = standalone_send(Some(db.clone()), "GET", "/api/providers/client?page=1&pageSize=20&accountStatus=active&sort=priority&provider=glm", "127.0.0.1", "").await;
        assert_eq!(answer.0, 200, "{}", answer.1);
        let result: Value = serde_json::from_str(&answer.1).unwrap();
        assert_eq!(result["pagination"]["total"], 1);
        assert_eq!(result["totals"]["providerFilteredConnections"], 2);
        assert_eq!(result["connections"].as_array().unwrap().len(), 1);
        assert!(!answer.1.contains("fake-only"));
        nr_db::runtime::reset();
    }

    fn assert_gap(answer: &(u16, String), reason: &str) {
        assert_eq!(answer.0, 501, "{}", answer.1);
        let body: Value = serde_json::from_str(&answer.1).unwrap();
        assert_eq!(body["error"]["type"], "not_implemented");
        assert_eq!(body["error"]["code"], "rust_port_gap");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains(reason), "{message}");
    }

    #[tokio::test]
    async fn standalone_answers_a_remote_chat_with_401_before_the_body() {
        for path in ["/v1/chat/completions", "/v1/messages", "/v1/responses"] {
            for method in ["POST", "OPTIONS"] {
                let answer = standalone_send(None, method, path, "203.0.113.7", "not json").await;
                assert_eq!(
                    (answer.0, answer.1.as_str()),
                    (401, REMOTE_401),
                    "{method} {path}"
                );
            }
        }
    }

    #[tokio::test]
    async fn standalone_answers_an_unported_route_with_501_without_the_query() {
        for peer in ["127.0.0.1", "203.0.113.7"] {
            let answer = standalone_send(
                None,
                "GET",
                "/api/translator/load?key=fake-query-value",
                peer,
                "",
            )
            .await;
            // The pages show `error` as it is, so it is text.
            let body: Value = serde_json::from_str(&answer.1).unwrap();
            let told = "Not available in the Rust server yet: GET /api/translator/load";
            assert_eq!((answer.0, &body["error"]), (501, &json!(told)));
            assert!(!answer.1.contains("fake-query-value"), "{}", answer.1);
        }
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn standalone_runs_the_rust_chat_path_and_reports_the_refusal() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(database(&temp));
        db.call("updateSettings", &[json!({"requireApiKey": false})])
            .unwrap()
            .unwrap();
        // No NR_RUST_CHAT: the reason comes from past the switch.
        let send = async |body: &str| {
            let path = "/v1/chat/completions";
            standalone_send(Some(Arc::clone(&db)), "POST", path, "127.0.0.1", body).await
        };
        // A provider that needs no account is served by the original, not yet by Rust.
        let answer = send(r#"{"model":"opencode/big-pickle"}"#).await;
        assert_gap(&answer, "not ported in standalone mode: ");
        assert!(!answer.1.contains("disabled"), "{}", answer.1);
        // One that has no account gets the original's 404.
        let answer = send(r#"{"model":"gpt-4o"}"#).await;
        assert_eq!(answer.0, 404, "{}", answer.1);
        let told = "No active credentials for provider: openai";
        assert!(answer.1.contains(told), "{}", answer.1);
        nr_db::runtime::reset();
    }

    // ---- Locality admission (dashboardGuard parity) -------------------------------
    // The tests below need no database: the guard answers before any body parse or DB
    // read, and the fallback (no `Original` extension) is the bare 500 the suite reads
    // as "the original owns this request".

    fn guard_request(
        headers: &[(&str, &str)],
        peer: Option<crate::peer::PeerContext>,
        body: &'static str,
    ) -> Request {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440");
        for (name, value) in headers {
            builder = builder.header(*name, *value);
        }
        let mut request = builder.body(Body::from(body)).unwrap();
        if let Some(peer) = peer {
            request.extensions_mut().insert(peer);
        }
        request
    }

    /// Status first, then the body: `into_body` consumes the response.
    async fn outcome(response: Response) -> (u16, String) {
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[tokio::test]
    async fn a_request_without_a_peer_context_goes_to_the_original() {
        // In the deployed front door `peer::normalize_request` puts a PeerContext on
        // every real connection; a request without one has no peer proof and must not be
        // answered by Rust.
        let request = guard_request(&[], None, r#"{"model":"gpt-4o"}"#);
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
    }

    #[test]
    fn a_remote_peer_goes_to_the_original_even_with_a_loopback_origin() {
        // A plain test that drives its own runtime: the process-wide database turn is held
        // around `block_on`, never across an await point.
        let _turn = crate::db::take_turn();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let (status, body) = runtime.block_on(async {
            let temp = tempfile::tempdir().unwrap();
            let db = Arc::new(database(&temp));
            // The database extension is present, so a fallback here can only come from the
            // guard: the remote peer is denied despite the loopback Origin it claims.
            let mut request = guard_request(
                &[("origin", "http://127.0.0.1:5173")],
                Some(peer_context("203.0.113.9", false)),
                r#"{"model":"gpt-4o"}"#,
            );
            request.extensions_mut().insert(Some(Arc::clone(&db)));
            let answer = handle("POST /v1/chat/completions", HashMap::new(), request).await;
            let answer = outcome(answer).await;
            nr_db::runtime::reset();
            answer
        });
        assert_eq!((status, body.as_str()), PROXIED);
    }

    #[tokio::test]
    async fn a_loopback_proxy_hop_goes_to_the_original() {
        // Loopback TCP but through a proxy: exactly the shape the Node middleware reads
        // as remote (custom-server.js stamps x-9r-via-proxy=1).
        let request = guard_request(
            &[],
            Some(peer_context("127.0.0.1", true)),
            r#"{"model":"gpt-4o"}"#,
        );
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
        // A loopback peer claiming the proxy's XFF view is remote the same way.
        let forwarded = guard_request(
            &[("x-forwarded-for", "203.0.113.9")],
            Some(peer_context("127.0.0.1", true)),
            r#"{"model":"gpt-4o"}"#,
        );
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), forwarded).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
    }

    #[tokio::test]
    async fn a_loopback_peer_with_a_hostile_origin_goes_to_the_original() {
        for origin in [
            "https://evil.example",
            "http://localhost.evil.example:8443",
            "not-a-url",
        ] {
            let request = guard_request(
                &[("origin", origin)],
                Some(peer_context("127.0.0.1", false)),
                r#"{"model":"gpt-4o"}"#,
            );
            let (status, body) =
                outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
            assert_eq!((status, body.as_str()), PROXIED, "origin={origin}");
        }
    }

    #[tokio::test]
    async fn duplicate_origin_values_are_never_local() {
        // The hostile duplicate rides behind a loopback first value: reading only the
        // first value (or the merged view) must not admit the request. Both orders are
        // the shapes a raw HTTP/1.1 client can send.
        for first in ["http://127.0.0.1:5173", "https://evil.example"] {
            let second = if first == "https://evil.example" {
                "http://127.0.0.1:5173"
            } else {
                "https://evil.example"
            };
            let mut request = Request::builder()
                .method("POST")
                .uri("/v1/chat/completions")
                .header("host", "127.0.0.1:20440")
                .header("origin", first)
                .header("origin", second)
                .body(Body::from(r#"{"model":"gpt-4o"}"#))
                .unwrap();
            request
                .extensions_mut()
                .insert(peer_context("127.0.0.1", false));
            let (status, body) =
                outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
            assert_eq!((status, body.as_str()), PROXIED, "first={first}");
        }
    }

    #[tokio::test]
    async fn an_unreadable_origin_value_is_never_local() {
        // obs-text bytes fail `to_str`: guard_headers would skip the value and the guard
        // would classify the request as having no Origin at all — the admission must fail
        // closed instead, even when the unreadable value looks loopback-shaped.
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440")
            .header(
                "origin",
                axum::http::HeaderValue::from_bytes(&b"http://127.0.0.1:5173/\xff"[..]).unwrap(),
            )
            .body(Body::from(r#"{"model":"gpt-4o"}"#))
            .unwrap();
        request
            .extensions_mut()
            .insert(peer_context("127.0.0.1", false));
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
    }

    #[tokio::test]
    async fn forged_proof_headers_cannot_make_a_remote_request_local() {
        // The guard reads the stamps from the PeerContext, never from the client: the
        // forged loopback proof of a remote peer is overwritten and still denied.
        let forged = guard_request(
            &[
                ("x-9r-real-ip", "127.0.0.1"),
                ("x-9r-peer-token", &"a".repeat(48)),
            ],
            Some(peer_context("203.0.113.9", false)),
            r#"{"model":"gpt-4o"}"#,
        );
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), forged).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
        // A forged proxy marker on a direct local peer can only deny, never admit: the
        // guard conservatively reads the request as remote and hands it to the original.
        let marked = guard_request(
            &[("x-9r-via-proxy", "1")],
            Some(peer_context("127.0.0.1", false)),
            r#"{"model":"gpt-4o"}"#,
        );
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), marked).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
    }

    #[tokio::test]
    async fn options_preflight_is_admitted_only_for_a_local_peer() {
        // Local preflight keeps the permissive CORS answer.
        let local = guard_request(&[], Some(peer_context("127.0.0.1", false)), "");
        let response = handle("OPTIONS /v1/chat/completions", HashMap::new(), local).await;
        assert_eq!(response.status().as_u16(), 200);
        assert_eq!(
            response
                .headers()
                .get("access-control-allow-origin")
                .and_then(|value| value.to_str().ok()),
            Some("*")
        );
        // Remote and proof-less preflights reach the original instead: its middleware
        // answers them (401 for a remote peer), never the Rust CORS branch.
        for peer in [
            None,
            Some(peer_context("203.0.113.9", false)),
            Some(peer_context("127.0.0.1", true)),
        ] {
            let request = guard_request(&[], peer, "");
            let (status, body) =
                outcome(handle("OPTIONS /v1/chat/completions", HashMap::new(), request).await)
                    .await;
            assert_eq!((status, body.as_str()), PROXIED);
        }
    }

    #[tokio::test]
    async fn malformed_json_still_reaches_the_rust_400_only_when_local() {
        // Local: the 400 before any auth logic is unchanged.
        let local = guard_request(&[], Some(peer_context("127.0.0.1", false)), "not json {");
        let response = handle("POST /v1/chat/completions", HashMap::new(), local).await;
        assert_eq!(response.status().as_u16(), 400);
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let body = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(body.contains("Invalid JSON body"), "{body}");
        // Remote: the guard fires before the parse, so the original owns the answer.
        let remote = guard_request(&[], Some(peer_context("203.0.113.9", false)), "not json {");
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), remote).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
    }

    async fn handle_with(
        route: &str,
        params: HashMap<String, String>,
        req: Request,
        enabled: bool,
        env_proxy: bool,
    ) -> Response {
        handle_switched(route, params, req, enabled, env_proxy, false).await
    }

    // ---- Codex login over HTTP, against a fake OpenAI ----

    /// The login server and the Codex backend: only `new-at` is accepted by the backend.
    async fn fake_openai(
        State(seen): State<Seen>,
        headers: axum::http::HeaderMap,
        uri: axum::http::Uri,
        payload: Bytes,
    ) -> Response {
        let token = headers.get("authorization").and_then(|v| v.to_str().ok());
        let body: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
        // Each answer has its own token count: usageRepo.js:259-281 drops a row that equals
        // another one of the same millisecond.
        let input_tokens = {
            let mut seen = seen.lock().unwrap();
            seen.push(json!({
                "path": uri.path(), "authorization": token, "refresh": body["refresh_token"],
            }));
            7 + seen.len()
        };
        let (status, kind, text) = if uri.path() == "/oauth/token" {
            // Long enough for the other request of a pair to arrive.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let fresh =
                json!({"access_token": "new-at", "refresh_token": "new-rt", "expires_in": 864_000});
            (200, "application/json", fresh.to_string())
        } else if uri.path() == QUOTA && token == Some("Bearer new-at") {
            let quota = json!({"plan_type": "plus", "rate_limit": {"primary_window": {"used_percent": 25}}});
            (200, "application/json", quota.to_string())
        } else if matches!(token, Some("Bearer new-at" | "Bearer signed-in-at")) {
            let events = [
                json!({"type": "response.created", "response": {"id": "resp_1"}}),
                json!({"type": "response.output_text.delta", "output_index": 0, "item_id": "m", "delta": "hello codex"}),
                json!({"type": "response.output_item.done", "output_index": 0, "item": {"type": "message", "id": "m", "role": "assistant", "content": [{"type": "output_text", "text": "hello codex"}]}}),
                json!({"type": "response.completed", "response": {"id": "resp_1", "status": "completed", "usage": {"input_tokens": input_tokens, "output_tokens": 3, "total_tokens": input_tokens + 3}}}),
            ];
            let text = events
                .iter()
                .map(|event| {
                    format!(
                        "event: {}\ndata: {event}\n\n",
                        event["type"].as_str().unwrap()
                    )
                })
                .collect();
            (200, "text/event-stream", text)
        } else {
            (
                401,
                "application/json",
                r#"{"detail":"expired"}"#.to_owned(),
            )
        };
        Response::builder()
            .status(status)
            .header("content-type", kind)
            .body(Body::from(text))
            .unwrap()
    }

    async fn codex_setup(
        temp: &tempfile::TempDir,
        token: &str,
        expires_at: &str,
    ) -> (Arc<Database>, String, Seen) {
        let seen: Seen = Arc::default();
        let app = axum::Router::new()
            .fallback(fake_openai)
            .with_state(Arc::clone(&seen));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = Some(format!("http://{address}"));
        let db = Arc::new(database(temp));
        let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
        call("updateSettings", json!({"requireApiKey": false}));
        let row = call(
            "createProviderConnection",
            json!({
                "provider": "codex", "authType": "oauth", "email": "a@example.test",
                "accessToken": "old-at", "refreshToken": token, "isActive": true,
                "expiresAt": expires_at, "lastRefreshAt": iso_now(),
            }),
        );
        let id = row["id"].as_str().unwrap().to_owned();
        (db, id, seen)
    }

    /// Now, in a form the stored timestamps use.
    fn iso_now() -> String {
        nr_db::js::iso_string(now_ms() as i64)
    }

    async fn post_codex(db: &Arc<Database>, stream: bool, logins: bool) -> (u16, String) {
        let body = json!({
            "model": "codex/gpt-6-astra", "stream": stream,
            "messages": [{"role": "user", "content": "hi"}],
        });
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(db)));
        let route = "POST /v1/chat/completions";
        outcome(handle_switched(route, HashMap::new(), request, true, false, logins).await).await
    }

    fn paths(seen: &Seen) -> Vec<String> {
        let seen = seen.lock().unwrap();
        seen.iter()
            .map(|row| row["path"].as_str().unwrap().to_owned())
            .collect()
    }

    const LOGIN: &str = "/oauth/token";
    const BACKEND: &str = "/backend-api/codex/responses";
    const QUOTA: &str = "/backend-api/wham/usage";

    fn assert_saved(db: &Database, id: &str) {
        let row = connection(db, id);
        assert_eq!(row["accessToken"], "new-at");
        assert_eq!(row["refreshToken"], "new-rt");
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn codex_refreshes_an_expired_login_once_for_two_requests() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id, seen) = codex_setup(&temp, "old-rt", "2020-01-01T00:00:00.000Z").await;
        // Not the owner of the login: nothing is sent.
        let refused = post_codex(&db, true, false).await;
        assert_eq!((refused.0, refused.1.as_str()), PROXIED);
        assert!(paths(&seen).is_empty());

        let (first, second) =
            tokio::join!(post_codex(&db, true, true), post_codex(&db, false, true));
        for (status, body) in [&first, &second] {
            assert_eq!(*status, 200, "{body}");
            assert!(body.contains("hello codex"), "{body}");
        }
        assert_eq!(paths(&seen), [LOGIN, BACKEND, BACKEND]);
        assert_eq!(seen.lock().unwrap()[0]["refresh"], "old-rt");
        assert_saved(&db, &id);
        // The saved login serves the next request without another refresh.
        assert_eq!(post_codex(&db, true, true).await.0, 200);
        assert_eq!(paths(&seen).iter().filter(|path| *path == LOGIN).count(), 1);
        assert_eq!(usage_rows(&db), 3);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    /// The quota page and a chat may need a new token at the same moment; the old one is spent once.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn quota_and_chat_renew_an_expired_login_once() {
        use crate::units::nr_quota::tests::get;
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id, seen) = codex_setup(&temp, "quota-rt", "2020-01-01T00:00:00.000Z").await;
        // Not the owner of the login: nothing is sent.
        assert_eq!(get(&db, &id, false).await.0, 500);
        assert!(paths(&seen).is_empty());

        let (first, chat, second) = tokio::join!(
            get(&db, &id, true),
            post_codex(&db, true, true),
            get(&db, &id, true)
        );
        assert_eq!(chat.0, 200, "{}", chat.1);
        for (status, quota) in [&first, &second] {
            assert_eq!(*status, 200, "{quota}");
            assert_eq!(quota["quotas"]["session"]["remaining"], 75);
        }
        let logins = || paths(&seen).iter().filter(|path| *path == LOGIN).count();
        assert_eq!(logins(), 1);
        assert_saved(&db, &id);
        assert_eq!(get(&db, &id, true).await.0, 200);
        assert_eq!(logins(), 1);
        assert_eq!(get(&db, "none", true).await.0, 404);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    /// The saved time says the token is good, the provider says it is not: one renewal, one retry.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn quota_renews_a_login_the_provider_refuses() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id, seen) = codex_setup(&temp, "refused-rt", "2099-01-01T00:00:00.000Z").await;
        let (status, quota) = crate::units::nr_quota::tests::get(&db, &id, true).await;
        assert_eq!((status, &quota["plan"]), (200, &json!("plus")));
        assert_eq!(paths(&seen), [QUOTA, LOGIN, QUOTA]);
        assert_saved(&db, &id);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn claude_quota_live_refresh() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(database(&temp));
        let seen: Seen = Arc::default();
        let log = seen.clone();
        let app = axum::Router::new().fallback(move |req: Request| {
            let log = log.clone();
            async move {
                let path = req.uri().path().to_owned();
                let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
                log.lock().unwrap().push(json!({"path": path, "auth": auth}));
                match path.as_str() {
                    "/v1/oauth/token" => (StatusCode::OK, axum::Json(json!({"access_token":"new-claude-at","refresh_token":"new-claude-rt","expires_in":86400}))),
                    "/api/oauth/usage" if auth == "Bearer new-claude-at" => (StatusCode::OK, axum::Json(json!({"five_hour":{"utilization":25}}))),
                    _ => (StatusCode::UNAUTHORIZED, axum::Json(json!({"error":"expired"}))),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = Some(format!("http://{address}"));
        let row = db.call("createProviderConnection", &[json!({"provider":"claude","authType":"oauth","accessToken":"old-claude-at","refreshToken":"quota-test-claude-rt","expiresAt":"2099-01-01T00:00:00.000Z","isActive":true})]).unwrap().unwrap();
        let id = row["id"].as_str().unwrap();
        let answer = crate::units::nr_quota::tests::get(&db, id, true).await;
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        server.abort();
        let saved = connection(&db, id);
        nr_db::runtime::reset();
        assert_eq!(answer.0, 200, "{}", answer.1);
        assert_eq!(answer.1["quotas"]["session (5h)"]["remaining"], 75);
        assert_eq!(
            paths(&seen),
            ["/api/oauth/usage", "/v1/oauth/token", "/api/oauth/usage"]
        );
        assert_eq!(saved["accessToken"], "new-claude-at");
        assert_eq!(saved["refreshToken"], "new-claude-rt");
    }

    /// The Test button: a login the provider refuses is renewed once, saved and marked as working.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn testing_a_login_renews_it_once() {
        use crate::units::nr_probe::tests::ask;
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id, seen) = codex_setup(&temp, "probe-rt", "2099-01-01T00:00:00.000Z").await;
        let url = format!("/api/providers/{id}/test");
        let good = |refreshed| json!({"valid": true, "error": null, "refreshed": refreshed});
        assert_eq!(ask(&db, "POST", &url).await, (200, good(true)));
        assert_eq!(paths(&seen), [BACKEND, LOGIN, BACKEND]);
        assert_saved(&db, &id);
        assert_eq!(ask(&db, "POST", &url).await, (200, good(false)));
        assert_eq!(paths(&seen).iter().filter(|path| *path == LOGIN).count(), 1);
        let row = db
            .call("getProviderConnectionById", &[json!(id)])
            .unwrap()
            .unwrap();
        assert_eq!(row["testStatus"], "active");
        assert_eq!(ask(&db, "POST", "/api/providers/none/test").await.0, 404);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    /// Browser sign-in, then a chat with the account it saved: no refresh, the new token is used.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn codex_chats_with_an_account_from_the_browser_sign_in() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, old, seen) = codex_setup(&temp, "unused-rt", &iso_now()).await;
        db.call("deleteProviderConnection", &[json!(old)])
            .unwrap()
            .unwrap();
        let id = crate::units::nr_oauth::tests::connect(&db).await;
        assert_eq!(connection(&db, &id)["accessToken"], "signed-in-at");
        let (status, body) = post_codex(&db, true, true).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("hello codex"), "{body}");
        assert_eq!(paths(&seen), [BACKEND]);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    /// What the Codex CLI sends to `/v1/responses`, answered in its own event format.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_codex_cli_is_served_on_v1_responses() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id, seen) = codex_setup(&temp, "old-rt-cli", "2099-01-01T00:00:00.000Z").await;
        let body = json!({
            "model": "codex/gpt-6-astra", "stream": true, "store": false,
            "instructions": "Be short.", "tool_choice": "auto", "parallel_tool_calls": true,
            "reasoning": {"effort": "high", "summary": "auto"},
            "include": ["reasoning.encrypted_content"],
            "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
            "tools": [
                {"type": "function", "name": "shell", "parameters": {"type": "object", "properties": {}}},
                {"type": "web_search"},
            ],
        });
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/responses")
            .header("host", "127.0.0.1:20440")
            .header("user-agent", "codex_cli_rs/0.130.0 (Mac OS 26.0; arm64)")
            .header("originator", "codex_cli_rs")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        let route = "POST /v1/responses";
        let (status, body) =
            outcome(handle_switched(route, HashMap::new(), request, true, false, true).await).await;
        assert_eq!(status, 200, "{body}");
        for part in [
            "event: response.output_text.delta",
            "hello codex",
            "event: response.completed",
        ] {
            assert!(body.contains(part), "{part}: {body}");
        }
        assert!(!body.contains("response.failed"), "{body}");
        assert_eq!(paths(&seen), [BACKEND, LOGIN, BACKEND]);
        assert_saved(&db, &id);
        assert_eq!(usage_rows(&db), 1);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn codex_refreshes_after_a_401_and_saves_the_new_login() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, id, seen) = codex_setup(&temp, "old-rt-401", "2099-01-01T00:00:00.000Z").await;
        let (status, body) = post_codex(&db, true, true).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("hello codex"), "{body}");
        assert_eq!(paths(&seen), [BACKEND, LOGIN, BACKEND]);
        assert_saved(&db, &id);
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        nr_db::runtime::reset();
    }

    // ---- Combos ----

    const COMBO: [&str; 2] = ["openai-compatible-one", "openai-compatible-two"];

    /// A combo `team` over two fake providers, `one/gpt-test` then `two/gpt-test`.
    fn combo_database(temp: &tempfile::TempDir, bases: [&str; 2], strategy: &str) -> Arc<Database> {
        let db = Arc::new(database(temp));
        let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
        call(
            "updateSettings",
            json!({"requireApiKey": false, "comboStrategy": strategy}),
        );
        for (id, base) in COMBO.into_iter().zip(bases) {
            let url = format!("{base}/v1");
            call(
                "createProviderConnection",
                json!({
                    "provider": id, "authType": "apikey", "name": id, "apiKey": FAKE_KEY,
                    "isActive": true, "providerSpecificData": {"baseUrl": url},
                }),
            );
            call(
                "createProviderNode",
                json!({
                    "id": id, "type": "openai-compatible", "name": id, "apiType": "chat",
                    "prefix": id.trim_start_matches("openai-compatible-"), "baseUrl": url,
                }),
            );
        }
        let models = json!(["one/gpt-test", "two/gpt-test"]);
        call("createCombo", json!({"name": "team", "models": models}));
        db
    }

    fn combo_body(stream: bool) -> Value {
        json!({"model": "team", "stream": stream, "messages": [{"role": "user", "content": "hi"}]})
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_combo_goes_to_the_next_model_when_one_fails() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let refusal = r#"{"error":{"message":"no such key"}}"#;
        let (bad, bad_seen) = fake_upstream(401, refusal).await;
        let (good, good_seen) = fake_upstream(200, &completion()).await;
        let db = combo_database(&temp, [&bad, &good], "fallback");
        // Switched off, everything stays with Node and nothing is sent.
        let off = post_live(&db, false, combo_body(false)).await;
        assert_eq!((off.0, off.1.as_str()), PROXIED);
        assert!(bad_seen.lock().unwrap().is_empty());

        let (status, body) = post_live(&db, true, combo_body(false)).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("hello from upstream"), "{body}");
        assert_eq!(bad_seen.lock().unwrap().len(), 1);
        assert_eq!(good_seen.lock().unwrap().len(), 1);
        assert_eq!(usage_rows(&db), 1);
        nr_db::runtime::reset();
    }

    /// An empty stream is not an answer; the served stream arrives whole, from its first byte.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_combo_goes_past_an_empty_stream() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let chunk = |delta: Value, finish: Value| {
            let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
            let value = json!({"id": "c", "object": "chat.completion.chunk", "choices": [choice]});
            format!("data: {value}\n\n")
        };
        let end = || chunk(json!({}), json!("stop")) + "data: [DONE]\n\n";
        let role = chunk(json!({"role": "assistant"}), Value::Null);
        let empty = sse_upstream(role.clone(), end(), 20).await;
        let words = role + &chunk(json!({"content": "first "}), Value::Null);
        let rest = chunk(json!({"content": "second"}), Value::Null) + &end();
        let good = sse_upstream(words, rest, 50).await;
        let db = combo_database(&temp, [&empty, &good], "fallback");
        let (status, body) = post_live(&db, true, combo_body(true)).await;
        assert_eq!(status, 200, "{body}");
        let first = body.find("first ").expect("the first words");
        let second = body.find("second").expect("the last words");
        assert!(first < second, "{body}");
        assert_eq!(body.matches("first ").count(), 1, "{body}");
        assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_round_robin_combo_takes_turns() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (one, one_seen) = fake_upstream(200, &completion()).await;
        let (two, two_seen) = fake_upstream(200, &completion()).await;
        let db = combo_database(&temp, [&one, &two], "round-robin");
        for turn in 1..=4 {
            assert_eq!(post_live(&db, true, combo_body(false)).await.0, 200);
            let counts = [&one_seen, &two_seen].map(|seen| seen.lock().unwrap().len());
            assert_eq!(counts.iter().sum::<usize>(), turn);
            assert!(counts[0].abs_diff(counts[1]) <= 1, "{counts:?}");
        }
        nr_db::runtime::reset();
    }

    /// One member Rust cannot serve: Node gets the whole combo, and no member was called.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_combo_with_a_member_or_strategy_rust_cannot_serve_sends_nothing() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (one, seen) = fake_upstream(200, &completion()).await;
        let db = combo_database(&temp, [&one, &one], "fallback");
        let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
        let models = json!(["one/gpt-test", "claude/claude-sonnet-4-5"]);
        call("createCombo", json!({"name": "mixed", "models": models}));
        let mut mixed = combo_body(false);
        mixed["model"] = json!("mixed");
        let answer = post_live(&db, true, mixed).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        // A judge Rust cannot serve is refused before the panel is paid for.
        let own = json!({"team": {"judgeModel": "claude/claude-sonnet-4-5"}});
        let settings = json!({"comboStrategy": "fusion", "comboStrategies": own});
        call("updateSettings", settings);
        let answer = post_live(&db, true, combo_body(false)).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        assert!(seen.lock().unwrap().is_empty());
        nr_db::runtime::reset();
    }

    type Arrivals = Arc<Mutex<Vec<(std::time::Instant, Value)>>>;

    /// A provider that answers with `words` after `ms`, and remembers when it was asked what.
    async fn slow_upstream(words: &str, ms: u64) -> (String, Arrivals) {
        let answer = completion().replace("hello from upstream", words);
        let seen = Arrivals::default();
        let kept = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |body: Bytes| {
            let (kept, answer) = (Arc::clone(&kept), answer.clone());
            async move {
                let asked = serde_json::from_slice(&body).unwrap();
                kept.lock()
                    .unwrap()
                    .push((std::time::Instant::now(), asked));
                tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
                ([("content-type", "application/json")], answer)
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (format!("http://{address}"), seen)
    }

    /// The panel is asked at the same time and without tools; the judge gets both answers, the
    /// client's tools and the last word.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_fusion_combo_asks_everyone_and_then_the_judge() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (one, one_seen) = slow_upstream("words of one", 700).await;
        let (two, two_seen) = slow_upstream("words of two", 700).await;
        let db = combo_database(&temp, [&one, &two], "fusion");
        let mut body = combo_body(false);
        let tool = json!({"type": "function", "function": {"name": "look", "parameters": {}}});
        body["tools"] = json!([tool]);
        let (status, answer) = post_live(&db, true, body).await;
        assert_eq!(status, 200, "{answer}");
        assert!(answer.contains("words of one"), "{answer}");
        let (one, two) = (
            one_seen.lock().unwrap().clone(),
            two_seen.lock().unwrap().clone(),
        );
        assert_eq!((one.len(), two.len()), (2, 1));
        // Each was asked before the other had answered.
        let apart = two[0].0.max(one[0].0) - two[0].0.min(one[0].0);
        assert!(apart.as_millis() < 700, "asked {apart:?} apart");
        let (one, two) = (
            one.into_iter().map(|(_, body)| body).collect::<Vec<_>>(),
            two.into_iter().map(|(_, body)| body).collect::<Vec<_>>(),
        );
        eprintln!("panel asked {apart:?} apart");
        for sent in [&one[0], &two[0]] {
            assert!(sent.get("tools").is_none(), "{sent}");
            assert_eq!(sent["messages"].as_array().map(Vec::len), Some(1));
        }
        assert_eq!(one[1]["tools"][0]["function"]["name"], "look");
        let asked = one[1]["messages"][1]["content"].as_str().unwrap();
        for words in ["You are the JUDGE", "words of one", "words of two"] {
            assert!(asked.contains(words), "{asked}");
        }
        assert_eq!(usage_rows(&db), 3);

        // One member is late: its answer is left out, and still paid for.
        let own = json!({"team": {"judgeModel": "two/gpt-test", "fusionTuning":
            {"panelHardTimeoutMs": 100}}});
        let settings = json!({"comboStrategies": own});
        db.call("updateSettings", &[settings]).unwrap().unwrap();
        let (status, answer) = post_live(&db, true, combo_body(false)).await;
        assert_eq!(status, 503, "{answer}");
        assert!(
            answer.contains("All fusion panel models failed"),
            "{answer}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
        assert_eq!(usage_rows(&db), 5);
        nr_db::runtime::reset();
    }

    /// The router picks the member, a conversation keeps it, and without a router the normal order
    /// serves.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_smart_combo_follows_its_router() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (one, one_seen) = slow_upstream("words of one", 1).await;
        let (two, two_seen) = slow_upstream("words of two", 1).await;
        let route = json!({"answers": {"route": {"choice": "two/gpt-test", "confidence": 0.9}}});
        let (router, router_seen) = fake_upstream(200, &route.to_string()).await;
        let db = combo_database(&temp, [&one, &two], "smart");
        let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
        let ways = |extra: Value| {
            let mut own = json!({"routerModel": "nace/drex"});
            for (name, value) in extra.as_object().unwrap() {
                own[name] = value.clone();
            }
            call("updateSettings", json!({"comboStrategies": {"team": own}}));
        };
        let count = |seen: &Arrivals| seen.lock().unwrap().len();
        let mut body = combo_body(false);
        body["metadata"] = json!({"user_id": "smart-test-conversation"});

        // No account for the router yet: the normal order.
        ways(json!({"smartPolicy": "strict"}));
        let (status, answer) = post_live(&db, true, body.clone()).await;
        assert_eq!(status, 200, "{answer}");
        assert!(answer.contains("words of one"), "{answer}");

        call(
            "createProviderConnection",
            json!({"provider": "nace", "authType": "apikey", "name": "router",
                "apiKey": FAKE_KEY, "isActive": true, "providerSpecificData": {"baseUrl": router}}),
        );
        for _ in 0..2 {
            let (status, answer) = post_live(&db, true, body.clone()).await;
            assert_eq!(status, 200, "{answer}");
            assert!(answer.contains("words of two"), "{answer}");
        }
        // Strict: the second request of the conversation did not ask again.
        assert_eq!(router_seen.lock().unwrap().len(), 1);
        assert_eq!((count(&one_seen), count(&two_seen)), (1, 2));

        // Without a conversation to tell apart, every request asks.
        for _ in 0..2 {
            post_live(&db, true, combo_body(false)).await;
        }
        assert_eq!(router_seen.lock().unwrap().len(), 3);
        // Not sure enough: the normal order.
        ways(json!({"smartPolicy": "custom", "confidenceThreshold": 0.95}));
        let (_, answer) = post_live(&db, true, combo_body(false)).await;
        assert!(answer.contains("words of one"), "{answer}");
        nr_db::runtime::reset();
    }

    /// The judge's answer streams to the client as it is written.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_judge_of_a_fusion_combo_can_stream() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (one, _) = slow_upstream("words of one", 1).await;
        let (two, _) = slow_upstream("words of two", 1).await;
        let db = combo_database(&temp, [&one, &two], "fusion");
        let chunk = |delta: Value, finish: Value| {
            let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
            let value = json!({"id": "c", "object": "chat.completion.chunk", "choices": [choice]});
            format!("data: {value}\n\n")
        };
        let end = chunk(json!({"content": "end"}), json!("stop")) + "data: [DONE]\n\n";
        let judge = sse_upstream(chunk(json!({"content": "start "}), Value::Null), end, 50).await;
        let id = "openai-compatible-judge";
        let base = format!("{judge}/v1");
        let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
        call(
            "createProviderConnection",
            json!({"provider": id, "authType": "apikey", "name": id, "apiKey": FAKE_KEY,
                "isActive": true, "providerSpecificData": {"baseUrl": base}}),
        );
        call(
            "createProviderNode",
            json!({"id": id, "type": "openai-compatible", "name": id, "apiType": "chat",
                "prefix": "judge", "baseUrl": base}),
        );
        let own = json!({"team": {"judgeModel": "judge/gpt-test"}});
        call("updateSettings", json!({"comboStrategies": own}));
        let (status, body) = post_live(&db, true, combo_body(true)).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("start ") && body.contains("end"), "{body}");
        assert!(!body.contains("words of"), "{body}");
        assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
        nr_db::runtime::reset();
    }

    /// Without Node, a combo is served by the members Rust can serve, and an Anthropic API key
    /// serves a Claude model.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_standalone_combo_leaves_out_what_rust_cannot_serve() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (one, seen) = fake_upstream(200, &completion()).await;
        let db = combo_database(&temp, [&one, &one], "fallback");
        let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
        for (provider, kind, field) in [
            ("claude", "oauth", "accessToken"),
            ("anthropic", "apikey", "apiKey"),
        ] {
            let mut row =
                json!({"provider": provider, "authType": kind, "name": provider, "isActive": true});
            row[field] = json!(FAKE_KEY);
            call("createProviderConnection", row);
        }
        let claude = "cc/claude-opus-5-5";
        for (name, models) in [
            ("mixed", json!([claude, "one/gpt-test"])),
            ("only", json!([claude])),
        ] {
            call("createCombo", json!({"name": name, "models": models}));
        }
        let send = async |model: &str| {
            let mut body = combo_body(false);
            body["model"] = json!(model);
            let (db, body) = (Some(Arc::clone(&db)), body.to_string());
            standalone_send(db, "POST", "/v1/chat/completions", "127.0.0.1", &body).await
        };
        let answer = send("mixed").await;
        assert_eq!(answer.0, 200, "{}", answer.1);
        assert_eq!(paths(&seen), ["/v1/chat/completions"]);
        assert_gap(&send("only").await, "combo member cc/claude-opus-5-5");
        assert_eq!(seen.lock().unwrap().len(), 1);

        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = Some(one);
        send("anthropic/claude-opus-5-5").await;
        *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
        assert_eq!(paths(&seen)[1], "/v1/messages");
        let sent = seen.lock().unwrap()[1]["body"].as_str().unwrap().to_owned();
        assert!(sent.contains("\"model\":\"claude-opus-5-5\""), "{sent}");
        nr_db::runtime::reset();
    }

    // ---- Live path (NR_RUST_CHAT) ----

    use axum::body::Bytes;
    use axum::extract::State;
    use futures_util::StreamExt;
    use std::sync::Mutex;
    use std::time::Duration;

    type Seen = Arc<Mutex<Vec<Value>>>;
    const PROVIDER: &str = "openai-compatible-live";
    const FAKE_KEY: &str = "sk-fake-live-test";
    const NODE_PREFIX: &str = "live";

    async fn upstream_answer(
        State((seen, status, body)): State<(Seen, u16, String)>,
        headers: axum::http::HeaderMap,
        uri: axum::http::Uri,
        payload: axum::body::Bytes,
    ) -> Response {
        seen.lock().unwrap().push(json!({
            "path": uri.path(),
            "authorization": headers.get("authorization").and_then(|v| v.to_str().ok()),
            "x-test": headers.get("x-test").and_then(|v| v.to_str().ok()),
            "body": String::from_utf8_lossy(&payload),
        }));
        Response::builder()
            .status(status)
            .header("content-type", "application/json")
            .body(Body::from(body))
            .unwrap()
    }

    /// A fake provider on 127.0.0.1 answering every request with `status` and `body`.
    async fn fake_upstream(status: u16, body: &str) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let app = axum::Router::new().fallback(upstream_answer).with_state((
            Arc::clone(&seen),
            status,
            body.to_owned(),
        ));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        (format!("http://{address}"), seen)
    }

    /// Claude is asked for compressed answers and sends them; `fetch` of the original unpacks them.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_compressed_answer_is_unpacked() {
        use base64::Engine as _;
        let _turn = crate::db::take_turn();
        for (encoding, packed) in [
            (
                "gzip",
                "H4sIAAAAAAAAEz2OUQrCMBBEryLzHUVQEHIVkRKTtY1td0N3i0LJ3aVC+zkP5s0syAkeEQ7yfFO0NXTBTlHGMpBlYTiMkmiAR1vsaKQGh9hJjqTw9wWZE33hzw4jqYaW4BdMMhA8gmpWC/zvCBvxOjFzCbGndPjIlBTV4ZU5a9dMFFQYHmpSUB8O8yYsk4zFGpOeWOEvq2/7uNOrg4mFYQe3Wn+OjXVl5AAAAA==",
            ),
            (
                "deflate",
                "eJw9jlEKwjAQRK8i8x1FUBByFZESk7WNbXdDd4tCyd2lQvs5D+bNLMgJHhEO8nxTtDV0wU5RxjKQZWE4jJJogEdb7GikBofYSY6k8PcFmRN94c8OI6mGluAXTDIQPIJqVgv87wgb8Toxcwmxp3T4yJQU1eGVOWvXTBRUGB5qUlAfDvMmLJOMxRqTnljhL6tv+7jTq4OJhWEHt1p/b3tPAQ==",
            ),
            (
                "br",
                "G+MAYIzDdKM9f4RybDYZD7+8aX/zKUXZBklCGHC5b7rUYel7ehooFyQB1Vpbi/pON7ngBb7bIS8WkizM39C5VdeGVaAxtnOJixBMhD84cjSxl5A9HYwV0qSNcFKZFPDfpWbjfx6rIthyMqYye/pGiTd7Sn7FNX/vnWPu/KHQBZLT0JNDnNHhAQ==",
            ),
            (
                "zstd",
                "KLUv/SDk9QQAYoshHWBJ2wZAWr+bSaRr2m+z7GQ2RVEAs+pOTCYRAMDxrRGk0tu/AQE8ax7bRC+1bCE/g/a1zcfrcklGGIwUIfza+bBVMJw8TFmKaLau+b21NCPmcnymZU/wWRTmVL8A/EIeRU8K8JwGrWF+b84+9CqOT3lW/a6LOtNSawC6GG0y4WB/N8cf9CQHADQL55Q4PQFThEUqqHhmiBiCuQQ=",
            ),
        ] {
            let packed = base64::engine::general_purpose::STANDARD
                .decode(packed)
                .unwrap();
            let app = axum::Router::new().fallback(move || async move {
                let headers = [
                    ("content-type", "application/json"),
                    ("content-encoding", encoding),
                ];
                (headers, packed)
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let temp = tempfile::tempdir().unwrap();
            let db = combo_database(&temp, [&base, &base], "fallback");
            let (status, body) = post_live(&db, true, combo_body(false)).await;
            assert_eq!(status, 200, "{encoding}: {body}");
            assert!(body.contains("unpacked words"), "{encoding}: {body}");
            nr_db::runtime::reset();
        }
    }

    /// A listener that drops every connection without answering.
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

    fn completion() -> String {
        json!({
            "id": "chatcmpl-live",
            "object": "chat.completion",
            "model": "gpt-test",
            "choices": [{
                "index": 0,
                "message": {"role": "assistant", "content": "hello from upstream"},
                "finish_reason": "stop",
            }],
            "usage": {"prompt_tokens": 3, "completion_tokens": 4, "total_tokens": 7},
        })
        .to_string()
    }

    /// A temp database with `requireApiKey` off and one API-key connection for `provider`.
    fn live_database(
        temp: &tempfile::TempDir,
        provider: &str,
        base: &str,
        extra_specific: Value,
    ) -> (Arc<Database>, String) {
        let db = Arc::new(database(temp));
        // settingsRepo.js:52 leaves rtkEnabled at its default (true): the gate admits a body
        // without tool results, where RTK is a no-op.
        db.call("updateSettings", &[json!({"requireApiKey": false})])
            .unwrap()
            .unwrap();
        let mut specific = json!({"baseUrl": format!("{base}/v1")});
        if let (Some(target), Some(extra)) = (specific.as_object_mut(), extra_specific.as_object())
        {
            for (key, value) in extra {
                target.insert(key.clone(), value.clone());
            }
        }
        let created = db
            .call(
                "createProviderConnection",
                &[json!({
                    "provider": provider,
                    "authType": "apikey",
                    "name": "live-test",
                    "apiKey": FAKE_KEY,
                    "isActive": true,
                    "providerSpecificData": specific,
                })],
            )
            .unwrap()
            .unwrap();
        let id = created["id"].as_str().unwrap().to_owned();
        // model.js:45-48: an openai-compatible node maps the client prefix to the provider id.
        if provider.starts_with("openai-compatible-") {
            db.call(
                "createProviderNode",
                &[json!({
                    "id": provider,
                    "type": "openai-compatible",
                    "name": "live",
                    "prefix": NODE_PREFIX,
                    "apiType": "chat",
                    "baseUrl": format!("{base}/v1"),
                })],
            )
            .unwrap()
            .unwrap();
        }
        (db, id)
    }

    fn connection(db: &Database, id: &str) -> Value {
        db.call("getProviderConnectionById", &[json!(id)])
            .unwrap()
            .unwrap()
    }

    fn usage_rows(db: &Database) -> usize {
        db.call("getUsageHistory", &[json!({})])
            .unwrap()
            .unwrap()
            .as_array()
            .map_or(0, Vec::len)
    }

    fn usage_history(db: &Database) -> Vec<Value> {
        db.call("getUsageHistory", &[json!({})])
            .unwrap()
            .unwrap()
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    async fn post_live(db: &Arc<Database>, enabled: bool, body: Value) -> (u16, String) {
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(db)));
        let response = handle_with(
            "POST /v1/chat/completions",
            HashMap::new(),
            request,
            enabled,
            false,
        )
        .await;
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    /// The client model: the node prefix for an openai-compatible provider (model.js:45-48),
    /// else `provider/model`.
    fn chat_body(provider: &str) -> Value {
        let prefix = if provider.starts_with("openai-compatible-") {
            NODE_PREFIX
        } else {
            provider
        };
        json!({
            "model": format!("{prefix}/gpt-test"),
            "messages": [{"role": "user", "content": "hi"}],
            "stream": false,
        })
    }

    /// The fields the round-robin selection writes (auth.js:150-175).
    fn selection_state(row: &Value) -> Value {
        json!([row["lastUsedAt"], row["consecutiveUseCount"]])
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_switch_off_leaves_everything_to_node() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(200, &completion()).await;
        let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
        let before = selection_state(&connection(&db, &id));
        let answer = post_live(&db, false, chat_body(PROVIDER)).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        assert_eq!(seen.lock().unwrap().len(), 0);
        assert_eq!(selection_state(&connection(&db, &id)), before);
        assert_eq!(usage_rows(&db), 0);
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_eligible_request_is_answered_by_rust() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(200, &completion()).await;
        let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
        // auth.js:174-200: round-robin is the strategy that writes on selection.
        db.call(
            "updateSettings",
            &[json!({"fallbackStrategy": "round-robin"})],
        )
        .unwrap()
        .unwrap();
        let before = selection_state(&connection(&db, &id));
        let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("hello from upstream"), "{body}");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0]["path"], "/v1/chat/completions");
        assert_eq!(seen[0]["authorization"], format!("Bearer {FAKE_KEY}"));
        let sent: Value = serde_json::from_str(seen[0]["body"].as_str().unwrap()).unwrap();
        assert_eq!(sent["model"], "gpt-test", "{sent}");
        assert_eq!(usage_rows(&db), 1);
        let after = connection(&db, &id);
        assert_ne!(selection_state(&after), before);
        assert_eq!(after["consecutiveUseCount"], 1, "{after}");
        nr_db::runtime::reset();
    }

    /// base.js:133: a header saved through the dashboard reaches the provider until it is cleared.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_provider_override_header_reaches_the_upstream() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(200, &completion()).await;
        let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
        let path = format!("/api/providers/{PROVIDER}/overrides");
        for (payload, expected) in [
            (r#"{"headers":{"X-Test":"mine"}}"#, json!("mine")),
            (r#"{"headers":{}}"#, Value::Null),
        ] {
            let saved = standalone_send(Some(db.clone()), "PUT", &path, "127.0.0.1", payload).await;
            assert_eq!(saved.0, 200, "{}", saved.1);
            let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
            assert_eq!(status, 200, "{body}");
            let last = seen.lock().unwrap().last().cloned().unwrap();
            assert_eq!(last["x-test"], expected);
            assert_eq!(last["authorization"], format!("Bearer {FAKE_KEY}"));
        }
        assert_eq!(seen.lock().unwrap().len(), 2);
        nr_db::runtime::reset();
    }

    /// ADR-049: RTK is on by default (settingsRepo.js:52); a tool result now stays in Rust and
    /// reaches the upstream compressed (chatCore.js:289), a read tool's result untouched.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_tool_results_are_compressed_by_rust() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(200, &completion()).await;
        let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
        let log = "INFO worker heartbeat ok id=7\n".repeat(30);
        let mut body = chat_body(PROVIDER);
        body["messages"] = json!([
            {"role": "user", "content": "run"},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "bash", "arguments": "{}"}},
                {"id": "c2", "type": "function", "function": {"name": "read_file", "arguments": "{}"}},
            ]},
            {"role": "tool", "tool_call_id": "c1", "content": log},
            {"role": "tool", "tool_call_id": "c2", "content": log},
        ]);
        let (status, answer) = post_live(&db, true, body).await;
        assert_eq!(status, 200, "{answer}");
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        let sent: Value = serde_json::from_str(seen[0]["body"].as_str().unwrap()).unwrap();
        let bash = sent["messages"][2]["content"].as_str().unwrap();
        assert!(bash.contains("duplicate lines"), "{bash}");
        assert!(bash.len() < log.len());
        assert_eq!(sent["messages"][3]["content"], log.as_str());
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_refused_requests_reach_node_untouched() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(200, &completion()).await;
        let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
        let before = selection_state(&connection(&db, &id));
        // The one switch of the Token Saver page the Rust core refuses.
        db.call("updateSettings", &[json!({"reaAllowEnabled": true})])
            .unwrap()
            .unwrap();
        let answer = post_live(&db, true, chat_body(PROVIDER)).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        assert_eq!(seen.lock().unwrap().len(), 0);
        assert_eq!(selection_state(&connection(&db, &id)), before);
        assert_eq!(usage_rows(&db), 0);
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_proxy_connection_and_other_providers_reach_node() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(200, &completion()).await;
        let (db, id) = live_database(
            &temp,
            PROVIDER,
            &base,
            json!({"connectionProxyEnabled": true, "connectionProxyUrl": "http://127.0.0.1:9"}),
        );
        let before = selection_state(&connection(&db, &id));
        let answer = post_live(&db, true, chat_body(PROVIDER)).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        assert_eq!(selection_state(&connection(&db, &id)), before);
        db.call(
            "createProviderConnection",
            &[json!({"provider": "claude", "authType": "apikey", "name": "plain", "apiKey": FAKE_KEY, "isActive": true})],
        )
        .unwrap()
        .unwrap();
        let answer = post_live(&db, true, chat_body("claude")).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        assert_eq!(seen.lock().unwrap().len(), 0);
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_upstream_429_is_answered_by_rust_and_marks_the_account() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (base, seen) = fake_upstream(429, r#"{"error":{"message":"slow down"}}"#).await;
        let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
        let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
        // chat.js:284-289, 387-395: the 429 locks the only account for this model, the retry
        // finds every account locked and answers 503 with the last error.
        assert_eq!(status, 503, "{body}");
        // `parseError` of base.js:96 keeps the raw body, as the original answers.
        assert!(
            body.contains(r#"[429]: {\"error\":{\"message\":\"slow down\"}}"#),
            "{body}"
        );
        assert_eq!(seen.lock().unwrap().len(), 1);
        let row = connection(&db, &id);
        assert!(
            nr_jsw::truthy(&row["lastError"]) || nr_jsw::truthy(&row["rateLimitedUntil"]),
            "{row}"
        );
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_dropped_connection_is_answered_by_rust() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let base = closing_upstream().await;
        let (db, _) = live_database(&temp, PROVIDER, &base, json!({}));
        let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
        assert_ne!((status, body.as_str()), PROXIED);
        // The 502 locks the only account (auth.js markAccountUnavailable); the retry answers
        // 503 with the transport error, as chat.js:284-289 does.
        assert_eq!(status, 503, "{body}");
        assert!(body.contains("fetch failed"), "{body}");
        nr_db::runtime::reset();
    }

    /// A fake SSE upstream: `first` bytes at once, `second` after `gap_ms` more. The
    /// nr_chat_live.rs test helper, copied because that module is `pub(super)` and its tests
    /// are private.
    async fn sse_upstream(first: String, second: String, gap_ms: u64) -> String {
        let app = axum::Router::new()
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

    /// F7 response glue: a committed streaming request answers 200 text/event-stream through
    /// a passthrough body forwarding the upstream bytes in order, the first chunk before the
    /// upstream's 200 ms gap. The commit that prints `[RUST-CHAT] answered by Rust` is the
    /// round-robin selection write the row carries afterwards, the same proof
    /// `live_eligible_request_is_answered_by_rust` reads.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_streaming_request_streams_upstream_bytes_in_order() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let first = "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n".to_owned();
        let second = "data: {\"choices\":[{\"delta\":{\"content\":\"two\"}}]}\n\n".to_owned();
        let base = sse_upstream(first.clone(), second.clone(), 600).await;
        let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
        // auth.js:174-200: round-robin is the strategy that writes on selection.
        db.call(
            "updateSettings",
            &[json!({"fallbackStrategy": "round-robin"})],
        )
        .unwrap()
        .unwrap();
        let before = selection_state(&connection(&db, &id));
        let mut body = chat_body(PROVIDER);
        body["stream"] = json!(true);
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        let started = std::time::Instant::now();
        let response = handle_with(
            "POST /v1/chat/completions",
            HashMap::new(),
            request,
            true,
            false,
        )
        .await;
        assert_eq!(response.status().as_u16(), 200);
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        assert!(content_type.contains("text/event-stream"), "{content_type}");
        let mut body = response.into_body().into_data_stream();
        let frame = tokio::time::timeout(Duration::from_millis(500), body.next())
            .await
            .expect("first chunk timed out")
            .expect("stream ended early")
            .expect("first frame errored");
        assert!(
            started.elapsed() < Duration::from_millis(450),
            "first chunk must arrive before the 600 ms upstream gap (the pre-answer gate and \
             database work take well under that), took {:?}",
            started.elapsed()
        );
        let mut received = frame.to_vec();
        loop {
            match tokio::time::timeout(Duration::from_millis(1_000), body.next()).await {
                Ok(Some(frame)) => received.extend_from_slice(&frame.expect("frame errored")),
                Ok(None) => break,
                Err(_) => panic!("stream did not end within 1 s"),
            }
        }
        // The F5 passthrough (stream.js:186-303) is not byte-identical to its input: it parses
        // every `data:` line, normalizes it (`fix_invalid_id`, injects `object`/
        // `chat.completion.chunk` and a `created` timestamp) and re-serializes it. Assert the
        // emitted frames structurally: the delta contents must arrive in upstream order, one
        // `data:` line each, ending with `[DONE]`.
        let text = String::from_utf8_lossy(&received).into_owned();
        let frames: Vec<&str> = text
            .split("\n\n")
            .filter(|frame| !frame.is_empty())
            .collect();
        assert!(frames.len() >= 3, "one, two and [DONE]: {text}");
        let mut contents = Vec::new();
        for frame in &frames[..frames.len() - 1] {
            let payload = frame.strip_prefix("data: ").unwrap_or_else(|| {
                panic!("frame must be a `data: ` line: {frame}");
            });
            let parsed: Value = serde_json::from_str(payload)
                .unwrap_or_else(|error| panic!("frame JSON: {error}: {payload}"));
            contents.push(
                parsed["choices"][0]["delta"]["content"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            );
        }
        assert_eq!(contents, ["one", "two"], "{text}");
        assert_eq!(
            frames.last(),
            Some(&"data: [DONE]"),
            "stream must end with [DONE]: {text}"
        );
        let after = connection(&db, &id);
        assert_ne!(selection_state(&after), before);
        assert_eq!(after["consecutiveUseCount"], 1, "{after}");
        nr_db::runtime::reset();
    }

    /// The pumped streaming path (`pipeWithDisconnect`, streamHandler.js:195-259): the client
    /// still receives the upstream frames in order ending with `[DONE]`, and the flush's
    /// completion callback (`buildOnStreamComplete`, chatCore/streamingHandler.js:132-157)
    /// persists exactly one usage row for the request.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_pumped_stream_keeps_frames_done_line_and_usage_row() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let first =
            "data: {\"id\":\"x\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_owned();
        let second = "data: [DONE]\n\n".to_owned();
        let base = sse_upstream(first.clone(), second.clone(), 300).await;
        let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
        let mut body = chat_body(PROVIDER);
        body["stream"] = json!(true);
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20441")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        let response = handle_with(
            "POST /v1/chat/completions",
            HashMap::new(),
            request,
            true,
            false,
        )
        .await;
        assert_eq!(response.status().as_u16(), 200);
        let mut body = response.into_body().into_data_stream();
        let mut frames: Vec<Bytes> = Vec::new();
        let frame = tokio::time::timeout(Duration::from_millis(500), body.next())
            .await
            .expect("first chunk timed out")
            .expect("stream ended early")
            .expect("first frame errored");
        frames.push(frame);
        loop {
            match tokio::time::timeout(Duration::from_millis(1_000), body.next()).await {
                Ok(Some(frame)) => frames.push(frame.expect("frame errored")),
                Ok(None) => break,
                Err(_) => panic!("stream did not end within 1 s"),
            }
        }
        assert!(frames.len() >= 2, "expected at least 2 frames: {frames:?}");
        let received = frames
            .iter()
            .map(|frame| String::from_utf8_lossy(frame).into_owned())
            .collect::<Vec<_>>()
            .join("");
        let done_at = received
            .find("data: [DONE]")
            .expect("stream must end with [DONE]");
        let content_at = received
            .find("\"content\":\"hi\"")
            .expect("the delta content must reach the client");
        assert!(content_at < done_at, "frames out of order: {received}");
        assert!(
            received.ends_with("data: [DONE]\n\n"),
            "stream must end with [DONE]: {received}"
        );
        let history = usage_history(&db);
        assert_eq!(
            history.len(),
            1,
            "the flushed usage must land as exactly one row: {history:?} (received: {received})"
        );
        assert_eq!(history[0]["model"], "gpt-test", "{history:?}");
        nr_db::runtime::reset();
    }

    /// One pumped streaming request against a connection holding `FAKE_KEY`; returns the
    /// single usage row it persisted. chat.js:89 attributes usage to the CLIENT's gateway
    /// key, never to the selected connection's upstream credential.
    async fn pumped_usage_row(authorization: Option<&str>) -> Value {
        let temp = tempfile::tempdir().unwrap();
        let first = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_owned();
        let base = sse_upstream(first, "data: [DONE]\n\n".to_owned(), 10).await;
        let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
        let mut body = chat_body(PROVIDER);
        body["stream"] = json!(true);
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20442")
            .header("content-type", "application/json");
        if let Some(value) = authorization {
            request = request.header("authorization", value);
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        let response = handle_with(
            "POST /v1/chat/completions",
            HashMap::new(),
            request,
            true,
            false,
        )
        .await;
        assert_eq!(response.status().as_u16(), 200);
        tokio::time::timeout(
            Duration::from_secs(2),
            to_bytes(response.into_body(), usize::MAX),
        )
        .await
        .expect("stream did not end")
        .unwrap();
        let mut history = usage_history(&db);
        assert_eq!(history.len(), 1, "{history:?}");
        nr_db::runtime::reset();
        history.remove(0)
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_pumped_stream_usage_is_attributed_to_the_client_key() {
        let _turn = crate::db::take_turn();
        let row = pumped_usage_row(Some("Bearer client-gateway-key")).await;
        // getUsageHistory exposes the masked key only (usageRepo.js:6-12).
        assert_eq!(row["apiKeyMasked"], "client-g***-key", "{row}");
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_pumped_stream_keyless_usage_has_no_api_key() {
        let _turn = crate::db::take_turn();
        let row = pumped_usage_row(None).await;
        assert_eq!(row.get("apiKeyMasked"), Some(&Value::Null), "{row}");
    }

    /// A test logger: machine and tap-sink handles record into one shared log, so a test
    /// can assert the real dispatch order of the effects.
    struct RecordingLogger {
        log: Arc<Mutex<Vec<String>>>,
    }

    impl PumpLogger for RecordingLogger {
        fn debug(&mut self, tag: &str, message: &str) {
            self.log
                .lock()
                .expect("test log")
                .push(format!("dbg {tag} {message}"));
        }
        fn line(&mut self, req_tag: &str, icon: &str, text: &str) {
            self.log
                .lock()
                .expect("test log")
                .push(format!("line {req_tag} {icon} {text}"));
        }
        fn error_line(&mut self, req_tag: &str, icon: &str, text: &str) {
            self.log
                .lock()
                .expect("test log")
                .push(format!("error {req_tag} {icon} {text}"));
        }
        fn fmt_think(&self, _thinking: &Value) -> String {
            String::new()
        }
        fn tag_for_session(&self, seed: &str) -> String {
            seed.to_owned()
        }
    }

    /// Pump-level ordering: the chunk tap's dbg row and the EOF tap's dbg/clear rows go
    /// through the synchronous sink in the JS order (streamHandler.js:238-254 chunk before
    /// the transform, :253 EOF before the flush, :229 complete before the controller's
    /// onFinish). Both logger handles record into one shared log, so the assertions are the
    /// real dispatch order, and the armed ids reported back cancel every pump timer through
    /// the sink's own table handle.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pump_dispatches_tap_effects_through_the_sink_in_js_order() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let database = Arc::new(database(&temp));
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let log_for_assert = Arc::clone(&log);
        let (sink_tx, mut sink_rx) =
            tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(64);
        tokio::task::spawn_blocking(move || {
            let (pump_tx, _pump_rx) = tokio::sync::mpsc::unbounded_channel::<PumpMsg>();
            let table = Arc::new(Mutex::new(TimerTable {
                next: 1,
                tasks: HashMap::new(),
            }));
            let table_left = Arc::clone(&table);
            let mut hooks = PumpHooks {
                table: Arc::clone(&table),
                fire: pump_tx.clone(),
                handle: tokio::runtime::Handle::current(),
            };
            let io_hooks = PumpHooks {
                table,
                fire: pump_tx,
                handle: tokio::runtime::Handle::current(),
            };
            let options = SseStreamOptions::passthrough(
                json!("openai"),
                json!("gpt-test"),
                json!("conn-1"),
                json!({"model": "gpt-test"}),
                json!("sk-test"),
                json!({"$map": []}),
                false,
            );
            let mut live =
                LiveStream::new(options, "openai", "gpt-test", 10_000.0, &mut hooks).unwrap();
            let finish_log = Arc::clone(&log);
            live.controller.set_callbacks(
                Some(Box::new(move || {
                    finish_log
                        .lock()
                        .expect("test log")
                        .push("controller_on_finish".to_owned());
                })),
                None,
            );
            let mut run = PumpRun {
                live,
                hooks,
                io_hooks,
                usage: DbUsage::new(Arc::clone(&database)),
                complete_usage: DbUsage::new(Arc::clone(&database)),
                done: DoneCtx {
                    provider: json!("openai"),
                    model: json!("gpt-test"),
                    connection_id: json!("conn-1"),
                    api_key: json!("sk-test"),
                    endpoint: json!("/v1/chat/completions"),
                    started_at_ms: 1_000.0,
                    detail_id: None,
                    pending_handle: None,
                    translated_body: json!({}),
                },
                done_line: None,
                logger: SendLogger(Box::new(RecordingLogger {
                    log: Arc::clone(&log),
                })),
                sink_logger: SendLogger(Box::new(RecordingLogger {
                    log: Arc::clone(&log),
                })),
                debug_enabled: false,
                tx: sink_tx,
                request_abort: nr_executors::AbortController::default(),
            };
            // streamHandler.js:230-231: armStall before piping, then the pipe-start debug.
            let start = run.live.start(&mut run.hooks, &mut run.logger);
            run_effects(start, &mut run);
            let chunk = b"data: {\"choices\":[{\"delta\":{\"content\":\"he\"}}]}\n\n".to_vec();
            assert!(run.process(PumpMsg::Chunk(chunk)));
            assert!(!run.process(PumpMsg::Eof));
            // The armed ids were reported back: both timers (the pipe-start stall deadline
            // and the chunk's) were cancelled through the sink's own table handle.
            assert!(
                table_left
                    .lock()
                    .expect("pump timer table")
                    .tasks
                    .is_empty(),
                "armed timers must be cancelled through the sink"
            );
        })
        .await
        .unwrap();
        let rows = log_for_assert.lock().expect("test log").clone();
        let find = |needle: &str| {
            rows.iter()
                .position(|row| row.starts_with(needle))
                .unwrap_or_else(|| panic!("no row {needle} in {rows:?}"))
        };
        let pipe_start = find("dbg STREAM pipe start");
        let chunk_dbg = find("dbg STREAM chunk #1");
        let eof_dbg = find("dbg STREAM upstream EOF");
        let complete_dbg = find("dbg STREAM complete");
        let on_finish = find("controller_on_finish");
        let done_at = rows
            .iter()
            .position(|row| row.contains("📊"))
            .unwrap_or_else(|| panic!("no done line in {rows:?}"));
        // The tap dispatch precedes the flush's completion: the chunk debug precedes the
        // EOF debug, the EOF debug precedes the complete debug, the complete debug precedes
        // the controller's onFinish, and onFinish precedes the 📊 line the done callback's
        // slot produced.
        assert!(pipe_start < chunk_dbg, "{rows:?}");
        assert!(chunk_dbg < eof_dbg, "{rows:?}");
        assert!(eof_dbg < complete_dbg, "{rows:?}");
        assert!(complete_dbg < on_finish, "{rows:?}");
        assert!(on_finish < done_at, "{rows:?}");
        // The transform's own output reached the client sink: the delta content, then
        // [DONE] from the flush.
        let mut received = Vec::new();
        while let Ok(item) = sink_rx.try_recv() {
            received.push(String::from_utf8_lossy(&item.unwrap()).into_owned());
        }
        let received = received.join("");
        let content_at = received
            .find("\"content\":\"he\"")
            .expect("the delta content must reach the client");
        let done_sentinel = received
            .find("data: [DONE]")
            .expect("the flush must end the stream with [DONE]");
        assert!(content_at < done_sentinel, "{received}");
        nr_db::runtime::reset();
    }

    /// F7b(a) (`streamingHandler.js:140-152`): the pump's completion callback must update row
    /// (1) in place — the same `streamDetailId`, the streamed content instead of the
    /// `[Streaming in progress...]` placeholder — so the request holds exactly one
    /// `requestDetails` row when it ends.
    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn live_pumped_stream_writes_both_detail_rows() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let first =
            "data: {\"id\":\"x\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_owned();
        let second = "data: [DONE]\n\n".to_owned();
        let base = sse_upstream(first.clone(), second.clone(), 300).await;
        let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
        // settingsRepo.js:42 defaults `enableObservability` to false: the requestDetails
        // saves are dropped until the dashboard switch is on (updateSettings merges).
        db.call("updateSettings", &[json!({"enableObservability": true})])
            .unwrap()
            .unwrap();
        // requestDetailsRepo.js:84-141 buffers saves (flush at batch size 20, on the 5 s
        // timer, at exit). Probe saves push the shared write buffer over the batch size so
        // rows reach this sandbox DB deterministically; every `Database::call` drains the
        // flush microtasks (`Driver::call`).
        fn probe_save(db: &Database) {
            db.call(
                "saveRequestDetail",
                &[json!({
                    "provider": "probe-flush",
                    "model": "probe-flush",
                })],
            )
            .unwrap()
            .unwrap();
        }
        fn rows_of(db: &Database) -> Vec<Value> {
            db.call("getRequestDetails", &[json!({"pageSize": 500})])
                .unwrap()
                .unwrap()["details"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        }
        // The observability config is cached process-wide for 5 s
        // (requestDetailsRepo.js:31-43) and sibling tests cache `enabled: false` from their
        // own settings — a save right after `updateSettings` can still be dropped. Probe
        // until one lands: the expiry miss re-reads THESE settings (enabled), so the request
        // below runs against a fresh enabled cache.
        let has_probe = |rows: &[Value]| rows.iter().any(|row| row["provider"] == "probe-flush");
        let mut rows = rows_of(&db);
        for _ in 0..80 {
            if has_probe(&rows) {
                break;
            }
            probe_save(&db);
            tokio::time::sleep(Duration::from_millis(250)).await;
            rows = rows_of(&db);
        }
        assert!(
            has_probe(&rows),
            "observability never took effect for this db: {rows:?}"
        );
        let mut body = chat_body(PROVIDER);
        body["stream"] = json!(true);
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20441")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        let response = handle_with(
            "POST /v1/chat/completions",
            HashMap::new(),
            request,
            true,
            false,
        )
        .await;
        assert_eq!(response.status().as_u16(), 200);
        let mut body = response.into_body().into_data_stream();
        loop {
            match tokio::time::timeout(Duration::from_millis(1_000), body.next()).await {
                Ok(Some(frame)) => {
                    let _ = frame.expect("frame errored");
                }
                Ok(None) => break,
                Err(_) => panic!("stream did not end within 1 s"),
            }
        }
        let mine = |rows: &[Value]| -> Vec<Value> {
            rows.iter()
                .filter(|row| row["connectionId"] == json!(id))
                .cloned()
                .collect()
        };
        let mut rows = rows_of(&db);
        let mut mine_rows = mine(&rows);
        for _ in 0..60 {
            if !mine_rows.is_empty() {
                break;
            }
            probe_save(&db);
            rows = rows_of(&db);
            mine_rows = mine(&rows);
        }
        // Rows (1) and (2) share one streamDetailId, so the request holds exactly one row.
        assert_eq!(
            mine_rows.len(),
            1,
            "exactly one requestDetails row for the request: {rows:?}"
        );
        let row = &mine_rows[0];
        assert_eq!(row["provider"], PROVIDER, "{row}");
        assert_eq!(row["model"], "gpt-test", "{row}");
        assert_eq!(row["status"], "success", "{row}");
        assert_eq!(row["response"]["type"], "streaming", "{row}");
        // RED before the change: row (1) still holds the placeholder instead of the content.
        assert_eq!(row["response"]["content"], "hi", "{row}");
        assert!(row["response"]["thinking"].is_null(), "{row}");
        assert!(
            row["latency"]["total"].as_f64().is_some_and(|ms| ms >= 0.0),
            "{row}"
        );
        assert!(
            row["latency"]["ttft"].as_f64().is_some_and(|ms| ms >= 0.0),
            "{row}"
        );
        assert_eq!(row["request"]["stream"], true, "{row}");
        assert_eq!(row["request"]["messages"][0]["content"], "hi", "{row}");
        assert_eq!(
            row["providerRequest"]["messages"][0]["content"], "hi",
            "{row}"
        );
        nr_db::runtime::reset();
    }

    /// `buildOnStreamComplete`'s observable behavior, deterministically: the `📊 DONE` line
    /// (streamingHandler.js:156, `formatDoneLine` of requestDetail.js:102-117) carries the
    /// prompt/completion tokens, and the silent usage save
    /// (streamingHandler.js:155 → requestDetail.js:119-147) lands exactly one row.
    #[tokio::test]
    async fn streaming_complete_logs_done_line_and_saves_usage_once() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let (db, _id) = live_database(&temp, PROVIDER, "http://127.0.0.1:9/v1", json!({}));
        let mut complete_usage = DbUsage::new(Arc::clone(&db));
        let done = DoneCtx {
            provider: json!(PROVIDER),
            model: json!("gpt-test"),
            connection_id: Value::Null,
            api_key: Value::Null,
            endpoint: Value::Null,
            started_at_ms: 1_000.0,
            detail_id: None,
            pending_handle: None,
            translated_body: Value::Null,
        };
        let mut slot: Option<String> = None;
        {
            let mut complete = done_callback(&done, &mut complete_usage, &mut slot);
            complete(
                Value::Null,
                json!({
                    "prompt_tokens": 5,
                    "completion_tokens": 7,
                    "total_tokens": 12,
                }),
                Value::Null,
            );
        }
        let line = slot.expect("the completion callback must produce the DONE line");
        assert!(
            line.starts_with("DONE ") && line.ends_with(" · IN 5 · OUT 7"),
            "DONE line pattern: {line}"
        );
        assert!(line.contains("· IN 5"), "{line}");
        let history = usage_history(&db);
        assert_eq!(history.len(), 1, "one silent save, one row: {history:?}");
        assert_eq!(history[0]["model"], "gpt-test", "{history:?}");
        // streamingHandler.js:132-140: latency.ttft defaults to the total when no first-token
        // timestamp arrived (`ttftAt ? ttftAt - start : Date.now() - start`), and
        // formatDoneLine (requestDetail.js:110-112) prints it whenever truthy — so the
        // streaming DONE line always carries a TTFT segment.
        assert!(
            line.contains(" · TTFT "),
            "ttft falls back to the total latency and is printed: {line}"
        );
        nr_db::runtime::reset();
    }
}
