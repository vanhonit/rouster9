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
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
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
        let mut executor = match LiveExecutor::new(provider, handle.clone()) {
            Ok(executor) => executor,
            Err(error) => return self.fail(error),
        };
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
        let result = nr_chat_core::handle_chat_core_logged(
            args,
            &mut LiveCoreHooks::new(handle),
            &mut DbUsage::new(database),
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
            Ok(value) => value,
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
}

/// The handler's answer. Before the commit point any failure proxies to Node; after it the
/// request is Rust's and every failure is a Rust 500.
fn run_handler(
    database: Arc<Database>,
    url: String,
    input: &Value,
    gate_env: GateEnv,
) -> RunOutcome {
    let shared: Shared = Rc::new(RefCell::new(Live {
        database,
        url,
        key_access: None,
        failed: false,
        gate: gate_env,
        body: input["body"].clone(),
        phase: Phase::Pending,
        fatal: None,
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
    let live = shared.borrow();
    match live.phase {
        Phase::Committed => {
            if let Some(reason) = &live.fatal {
                return committed_failure(reason);
            }
            match outcome {
                Ok(nr_chat_handler::HandlerOutcome::Response(value)) => RunOutcome::Answer(value),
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

    use axum::extract::State;
    use std::sync::Mutex;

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
        // chatCore.js:148: an absent `stream` means streaming.
        let mut streaming = chat_body(PROVIDER);
        streaming.as_object_mut().unwrap().remove("stream");
        let answer = post_live(&db, true, streaming).await;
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
}
