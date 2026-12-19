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
use nr_chat_core::request_detail::{build_request_detail, extract_request_config};
use nr_chat_core::seams::{Hooks as CoreHooks, Logger as PumpLogger, UsageStore as PumpUsageStore};
use nr_chat_core::sse_stream::{SseIo, SseStreamOptions};
use nr_chat_core::stream_controller::{PipeEffect, StreamError};
use nr_executors::transport::BodyStream;
use serde_json::{Map, Value, json};

use self::nr_chat_live::{
    DbUsage, LiveCoreHooks, LiveExecutor, LiveTrace, NoBypass, NoRefresh, NoSavers, NoSink,
    StdoutLogger,
};
use crate::db::Database;
use crate::original::{self, Original};

// Declared here, not in the generated units/mod.rs (rewritten by `rust-anything app wire`).
#[path = "nr_chat_gate.rs"]
mod nr_chat_gate;
#[path = "nr_chat_live.rs"]
pub(super) mod nr_chat_live;

const VARY_BODY: &str = "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding";
const MAX_BODY: usize = 64 * 1024 * 1024;

async fn fallback(req: Request) -> Response {
    match req.extensions().get::<Original>().cloned() {
        Some(original) => original::proxy(axum::extract::State(original), req).await,
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `Object.fromEntries(request.headers)` / `Headers.get`: lowercase names, repeated values
/// joined with ", ".
fn headers_value(req: &Request) -> Value {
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

fn response_from_handler(value: Value) -> Response {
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
    // Error responses carry a JSON value; bypass responses already carry exact raw JSON/SSE text.
    let body = value["body"].as_str().map_or_else(
        || serde_json::to_string(&value["body"]).unwrap_or_else(|_| "{}".to_owned()),
        str::to_owned,
    );
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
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
    /// `chatCore.js:358` `pending`: the handle the pre-pump core started; the pump's
    /// `onTerminal: trackDone` (chatCore.js:563) finishes it at the stream's terminal.
    pending_handle: Option<nr_db::repos::usage_repo::PendingHandle>,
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
}

/// What the gate reads from the process, captured once by `handle`.
#[derive(Clone)]
struct GateEnv {
    enabled: bool,
    env_proxy: bool,
    handle: tokio::runtime::Handle,
    committed: Arc<AtomicBool>,
}

type Shared = Rc<RefCell<Live>>;

struct DbCall<'a>(&'a Database);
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
        eprintln!("{line}");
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
            let decision = with_db(&self.0, None, |db, live| {
                gate(db, live, provider, model).map(Some)
            });
            let mut live = self.0.borrow_mut();
            match decision {
                Some(Ok(())) => {
                    eprintln!("[RUST-CHAT] answered by Rust: {provider}/{model}");
                    live.phase = Phase::Committed;
                    live.gate.committed.store(true, Ordering::SeqCst);
                }
                Some(Err(reason)) => {
                    eprintln!("[RUST-CHAT] deferred to Node: {reason}");
                    live.phase = Phase::Deferred;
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

/// OAuth refresh transports are not ported; the gate admits API-key connections only, whose
/// `shouldRefreshCredentials` is false, so these are never reached on an admitted request.
struct NoRefreshClients;
impl nr_chat_seams::RefreshClients for NoRefreshClients {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        _credentials: &Value,
    ) -> Result<Option<Value>, String> {
        Err(format!("token refresh for {provider} is not ported"))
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
        with_db(&self.0, fallback, |db, _| {
            nr_chat_seams::check_and_refresh_token(
                db,
                &mut NoRefreshClients,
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
            live.key_access =
                nr_chat_seams::get_key_access_context(db, &request["headers"], &live.url)?;
            Ok(Value::Null)
        })
    }
    fn enforce_key_access(&mut self, _context: &Value, model: &str) -> Option<Value> {
        with_db(&self.0, None, |db, live| {
            let requested = Value::String(model.to_owned());
            let denied =
                nr_chat_seams::enforce_key_access(db, live.key_access.as_mut(), &requested)?;
            Ok(
                denied
                    .map(|denied| nr_chat_handler::error_response(denied.status, &denied.message)),
            )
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
    fn debug(&mut self, _source: &str, _args: &[Value]) {}
    fn warn(&mut self, _source: &str, _args: &[Value]) {}
    fn info(&mut self, _source: &str, _args: &[Value]) {}
    fn error_line(&mut self, source: &str, args: &[Value]) {
        eprintln!("[{source}] {}", Value::Array(args.to_vec()));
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
            api_key: args
                .get("credentials")
                .and_then(|credentials| credentials.get("apiKey"))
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
            pending_handle: None,
        };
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
        let result = nr_chat_core::handle_chat_core_logged(
            args,
            &mut LiveCoreHooks::new(handle),
            &mut usage,
            &mut LiveTrace,
            &mut NoSink,
            &mut NoRefresh,
            &mut NoSavers,
            &NoBypass,
            &mut executor,
            &mut callbacks,
            &mut StdoutLogger,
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
                    // chatCore.js:563 `onTerminal: trackDone`: the pump finishes the handle
                    // the core started; the seam captured it during the start.
                    ctx.pending_handle = usage.last_pending_handle.take();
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
    Original,
    /// Rust answers with this handler response.
    Answer(Value),
    /// Rust answers with this handler response streamed through the F5/F6 pump over the
    /// retained upstream body (`pipeWithDisconnect`, streamHandler.js:195-259).
    Stream(Value, Box<PumpJob>),
}

/// The handler's answer. Before the commit point any failure proxies to Node; after it the
/// request is Rust's and every failure is a Rust 500.
fn run_handler(
    database: Arc<Database>,
    url: String,
    input: &Value,
    gate_env: GateEnv,
) -> RunOutcome {
    let started_at_ms = now_ms();
    let shared: Shared = Rc::new(RefCell::new(Live {
        database,
        url,
        key_access: None,
        failed: false,
        gate: gate_env,
        body: input["body"].clone(),
        phase: Phase::Pending,
        fatal: None,
        started_at_ms,
        live_stream: None,
        live_abort: None,
        live_response: None,
        live_ctx: None,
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
    let outcome = nr_chat_handler::handle_chat_with_seams(input, None, &mut seams);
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
                                    pending_handle: None,
                                }),
                            }),
                        );
                    }
                    RunOutcome::Answer(value)
                }
                Err(error) => committed_failure(&format!("{error:?}")),
            }
        }
        Phase::Deferred => RunOutcome::Original,
        Phase::Pending if live.failed => RunOutcome::Original,
        Phase::Pending => match outcome {
            Ok(nr_chat_handler::HandlerOutcome::Response(value)) => RunOutcome::Answer(value),
            Err(_) => RunOutcome::Original,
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
        let options = SseStreamOptions::passthrough(
            ctx.provider.clone(),
            ctx.model.clone(),
            ctx.connection_id.clone(),
            ctx.request_body.clone(),
            ctx.api_key.clone(),
            json!({"$map": []}),
            STREAM_DEBUG_ENABLED,
        );
        let live = match LiveStream::new(
            options,
            &provider,
            &model,
            nr_chat_live::live_stall_timeout_ms(&provider),
            &mut hooks,
        ) {
            Ok(mut live) => {
                // streamingHandler.js:100-104: the abort terminal of a non-Responses
                // passthrough is `buildStreamErrorBytes(504, message, "openai")`.
                live.set_terminal(Box::new(stream_error_bytes));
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
            complete_usage: DbUsage::new(Arc::clone(&database)),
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
                debug_enabled,
                ..
            } = self;
            let mut complete = done_callback(done, complete_usage, done_line);
            let mut dbg = |tag: &str, text: &str| {
                if *debug_enabled {
                    println!("[{tag}] {text}");
                }
            };
            let mut time = || time_string();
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
            match message {
                PumpMsg::Chunk(chunk) => {
                    live.on_raw_chunk(&chunk, &mut io, &mut out, hooks, logger)
                }
                PumpMsg::Timer { id, generation } => {
                    live.on_timer(id, generation, &mut io, &mut out, hooks, logger)
                }
                PumpMsg::Eof => live.on_upstream_eof(&mut io, &mut out, hooks, logger),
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
        run_effects(effects, self);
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
/// save, the `📊 DONE` line.
fn done_callback<'a>(
    done: &'a DoneCtx,
    complete_usage: &'a mut DbUsage,
    slot: &'a mut Option<String>,
) -> impl FnMut(Value, Value, Value) + 'a {
    move |content: Value, tokens: Value, ttft: Value| {
        let now = now_ms();
        let total = now - done.started_at_ms;
        let ttft_ms = if nr_jsw::truthy(&ttft) {
            ttft.as_f64().unwrap_or(0.0) - done.started_at_ms
        } else {
            total
        };
        // streamingHandler.js:141 `safeContent = contentObj?.content || "[Empty streaming
        // response]"` and `safeThinking = contentObj?.thinking || null`.
        let raw_content = content.get("content").cloned().unwrap_or(Value::Null);
        let safe_content = if nr_jsw::truthy(&raw_content) {
            raw_content
        } else {
            json!("[Empty streaming response]")
        };
        let raw_thinking = content.get("thinking").cloned().unwrap_or(Value::Null);
        let safe_thinking = if nr_jsw::truthy(&raw_thinking) {
            raw_thinking
        } else {
            Value::Null
        };
        if let Some(id) = &done.detail_id {
            // streamingHandler.js:140-152: the completion row update — `buildRequestDetail`
            // re-saved under the SAME `streamDetailId` row (1) was saved under
            // (streaming.rs:112-134), so the placeholder is replaced, not duplicated.
            // streamingHandler.js:142 `usage || {prompt_tokens: 0, completion_tokens: 0}`.
            let detail_tokens = if nr_jsw::truthy(&tokens) {
                tokens.clone()
            } else {
                json!({"prompt_tokens": 0, "completion_tokens": 0})
            };
            let detail = build_request_detail(
                json!({
                    "provider": done.provider,
                    "model": done.model,
                    "connectionId": done.connection_id,
                    "latency": {"ttft": js_number(ttft_ms), "total": js_number(total)},
                    "tokens": detail_tokens,
                    "request": extract_request_config(
                        &done.translated_body,
                        &done.model,
                        &done.provider,
                        // chatCore.js:146-148: a pumped body is always classed streaming.
                        true,
                    ),
                    "providerRequest": done.translated_body.clone(),
                    "providerResponse": safe_content.clone(),
                    "response": {
                        "content": safe_content,
                        "thinking": safe_thinking,
                        "type": "streaming"
                    },
                    "pxpipe": nr_jsw::undefined(),
                    "status": "success"
                }),
                iso_timestamp(now),
                nr_jsw::undefined(),
                json!(id),
            );
            complete_usage.save_request_detail(json!([detail]));
        }
        let in_tokens = usage_option(&tokens, &["prompt_tokens", "input_tokens"]).unwrap_or(0.0);
        let out_tokens =
            usage_option(&tokens, &["completion_tokens", "output_tokens"]).unwrap_or(0.0);
        // streamingHandler.js:155 `saveUsageStats(..., silent)` → requestDetail.js:119-147
        // `saveRequestUsage`; the zero-token skip is requestDetail.js:120-125.
        if in_tokens != 0.0 || out_tokens != 0.0 {
            let cached = usage_option(&tokens, &["cached_tokens", "cache_read_input_tokens"])
                .or_else(|| {
                    tokens
                        .get("prompt_tokens_details")
                        .and_then(|details| details.get("cached_tokens"))
                        .filter(|value| !value.is_null())
                        .and_then(Value::as_f64)
                })
                .unwrap_or(0.0);
            let cache_creation =
                usage_option(&tokens, &["cache_creation_input_tokens"]).unwrap_or(0.0);
            let mut saved = json!({
                "prompt_tokens": js_number(in_tokens),
                "completion_tokens": js_number(out_tokens),
                "total_tokens": js_number(in_tokens + out_tokens),
                "cached_tokens": js_number(cached),
                "cache_creation_input_tokens": js_number(cache_creation),
            });
            if let Some(reasoning) = tokens
                .get("reasoning_tokens")
                .filter(|value| !value.is_null())
            {
                saved["reasoning_tokens"] = reasoning.clone();
            }
            complete_usage.save_request_usage(json!([json!({
                "provider": done.provider,
                "model": done.model,
                "tokens": saved,
                "timestamp": iso_timestamp(now),
                "connectionId": done.connection_id,
                "apiKey": done.api_key,
                "endpoint": done.endpoint,
            })]));
        }
        // streamingHandler.js:156 `log.line(reqTag, "📊", formatDoneLine({usage, latency}))`
        // (requestDetail.js:102-117).
        *slot = Some(format_done_line(&tokens, total, ttft_ms));
    }
}

/// Executes the machine's effects against the real world (streamHandler.js:249-259 wiring).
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
        match effect {
            PipeEffect::Debug(message) => logger.debug(DEBUG_TAG, &message),
            PipeEffect::ArmTimer {
                generation,
                delay_ms,
            } => {
                let id = hooks.arm(delay_ms as f64, generation);
                live.watchdog.timer_armed(id);
            }
            PipeEffect::ClearTimer(id) => hooks.cancel(id),
            // streamHandler.js:225-227: the wrapped handleError already ran inside the machine
            // (its status line and its own signal); `AbortWriter` is the upstream writable.
            // `streamHandler.js:240` `streamController.onActivity?.()`: chatCore passes no
            // `onActivity` on the live path, so the effect is observational only here.
            PipeEffect::Activity | PipeEffect::HandleError | PipeEffect::AbortWriter => {}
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
        }
    }
}

/// streamingHandler.js:100-104 terminal for a non-Responses passthrough:
/// `buildStreamErrorBytes(504, message, "openai")` (streamHelpers.js:184, `SSE_DONE` of
/// sseConstants.js:2); errorConfig.js:13 maps 504 to server_error/gateway_timeout.
fn stream_error_bytes(message: &str) -> Vec<u8> {
    let escaped = serde_json::to_string(message).unwrap_or_else(|_| "\"stream error\"".to_owned());
    format!(
        "data: {{\"error\":{{\"message\":{escaped},\"type\":\"server_error\",\"code\":\"gateway_timeout\"}}}}\n\ndata: [DONE]\n\n"
    )
    .into_bytes()
}

/// requestDetail.js:102-117 `formatDoneLine`:
/// `DONE {total}ms[ · TTFT {ttft}ms] · IN {in}[ (CACHE ↻{read} +{create})] · OUT {out}`.
fn format_done_line(tokens: &Value, total_ms: f64, ttft_ms: f64) -> String {
    let in_tokens = usage_option(tokens, &["prompt_tokens", "input_tokens"]).unwrap_or(0.0);
    let out_tokens = usage_option(tokens, &["completion_tokens", "output_tokens"]).unwrap_or(0.0);
    let cache_read = usage_option(tokens, &["cached_tokens", "cache_read_input_tokens"])
        .or_else(|| {
            tokens
                .get("prompt_tokens_details")
                .and_then(|details| details.get("cached_tokens"))
                .filter(|value| !value.is_null())
                .and_then(Value::as_f64)
        })
        .unwrap_or(0.0);
    let cache_creation = usage_option(tokens, &["cache_creation_input_tokens"]).unwrap_or(0.0);
    let mut in_str = format!("IN {}", js_number_text(in_tokens));
    if cache_read != 0.0 || cache_creation != 0.0 {
        let mut parts = Vec::new();
        if cache_read != 0.0 {
            parts.push(format!("↻{}", js_number_text(cache_read)));
        }
        if cache_creation != 0.0 {
            parts.push(format!("+{}", js_number_text(cache_creation)));
        }
        in_str.push_str(&format!(" (CACHE {})", parts.join(" ")));
    }
    let ttft_str = if ttft_ms > 0.0 {
        format!(" · TTFT {}ms", js_number_text(ttft_ms))
    } else {
        String::new()
    };
    format!(
        "DONE {}ms{ttft_str} · {in_str} · OUT {}",
        js_number_text(total_ms),
        js_number_text(out_tokens)
    )
}

/// The first present, non-null numeric field of `keys` (JS `??`, null coalescing only).
fn usage_option(usage: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| {
        usage
            .get(*key)
            .filter(|value| !value.is_null())
            .and_then(Value::as_f64)
    })
}

/// JS number formatting for saved tokens and log lines (integral values stay integral).
fn js_number(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        json!(value as i64)
    } else {
        serde_json::Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or(Value::Null)
    }
}

fn js_number_text(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 9_007_199_254_740_992.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// `new Date().toISOString()` for the usage row's timestamp: the same civil-time conversion
/// as nr-chat-core core.rs:107 `iso_ms` (crate-private there).
fn iso_timestamp(ms: f64) -> String {
    let seconds = (ms / 1000.0).floor() as i64;
    let millis = (ms - (seconds as f64 * 1000.0)).round() as i64;
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let mut year = 1970;
    let mut day = days;
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let len = if leap { 366 } else { 365 };
        if day < len {
            break;
        }
        day -= len;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    let mut month_day = day + 1;
    for len in months {
        if month_day <= len {
            break;
        }
        month_day -= len;
        month += 1;
    }
    format!(
        "{year:04}-{month:02}-{month_day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

/// streamHandler.js:6-8 `getTimeString` (HH:MM:SS); the launcher logs in UTC.
fn time_string() -> String {
    let seconds = (now_ms() as i64 / 1000).rem_euclid(86_400);
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        (seconds % 3600) / 60,
        seconds % 60
    )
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
    handle_with(route, params, req, rust_chat_enabled(), env_proxy_set()).await
}

async fn handle_with(
    route: &str,
    _params: HashMap<String, String>,
    req: Request,
    enabled: bool,
    env_proxy: bool,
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
        Err(_) => return fallback(Request::from_parts(parts, Body::empty())).await,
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
        return fallback(Request::from_parts(parts, Body::from(bytes))).await;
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
        return fallback(Request::from_parts(parts, Body::from(bytes))).await;
    };
    let url = format!("http://{host}{}", request.uri());
    let input = json!({"body":body_json,"headers":headers,"url":url});
    let committed = Arc::new(AtomicBool::new(false));
    let gate_env = GateEnv {
        enabled,
        env_proxy,
        handle: tokio::runtime::Handle::current(),
        committed: Arc::clone(&committed),
    };
    let answer =
        tokio::task::spawn_blocking(move || run_handler(database, url, &input, gate_env)).await;
    match answer {
        Ok(RunOutcome::Answer(value)) => response_from_handler(value),
        Ok(RunOutcome::Stream(value, job)) => response_from_stream(
            value,
            streaming_body(*job, SendLogger(Box::new(StdoutLogger))),
        ),
        Ok(RunOutcome::Original) => fallback(Request::from_parts(parts, Body::from(bytes))).await,
        // A panic after the commit point must not hand the request to Node a second time.
        Err(_) if committed.load(Ordering::SeqCst) => {
            eprintln!("[RUST-CHAT] internal failure after commit: handler panicked");
            response_from_handler(nr_chat_handler::error_response(500, "Internal error"))
        }
        Err(_) => fallback(Request::from_parts(parts, Body::from(bytes))).await,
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
        let response = handle("POST /v1/chat/completions", HashMap::new(), request).await;
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    fn database(temp: &tempfile::TempDir) -> Database {
        Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap()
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
        // chatCore.js:148: an absent `stream` means streaming, and the gate admits streaming
        // only when every connection is loopback — this one is not, so Node answers untouched.
        let mut streaming = chat_body(PROVIDER);
        streaming.as_object_mut().unwrap().remove("stream");
        let outside = "http://example.invalid/v1/chat/completions";
        let (outside_db, _outside_id) = live_database(&temp, PROVIDER, outside, json!({}));
        let answer = post_live(&outside_db, true, streaming).await;
        assert_eq!((answer.0, answer.1.as_str()), PROXIED);
        // A token saver the Rust core does not run.
        db.call("updateSettings", &[json!({"headroomEnabled": true})])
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
            &[json!({"provider": "openai", "authType": "apikey", "name": "plain", "apiKey": FAKE_KEY, "isActive": true})],
        )
        .unwrap()
        .unwrap();
        let answer = post_live(&db, true, chat_body("openai")).await;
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
        assert!(body.contains("[429]: slow down"), "{body}");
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
