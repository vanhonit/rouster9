//! Glue from the front door to `nr-chat-handler`.
//!
//! The pre-core seams (settings, API key, key access, model and combo resolution) run on the
//! front door's database through `nr-chat-seams` (ADR-046). Every later seam (credentials,
//! token refresh, the chat core) still ends in a typed `Unsupported`, so a valid request is
//! proxied to the Node original. Any database error in a seam also defers to the original:
//! the Rust side answers only from a complete, error-free read.

//!
//! This file takes the request in and sends the answer out. `nr_chat_run` runs the handler over
//! `nr_chat_adapters` and `nr_chat_core_call`; `nr_chat_pump` streams; `nr_chat_state` is shared.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};

use self::nr_chat_adapters::gate;
use self::nr_chat_live::StdoutLogger;
use self::nr_chat_pump::{SendLogger, streaming_body};
use self::nr_chat_run::{Member, RunOutcome, run_handler};
use self::nr_chat_state::{GateEnv, PumpJob, Shared, now_ms, with_db};
use super::nr_console_log as console;
use crate::db::Database;
use crate::original::{self, Original};
use crate::standalone::{chat_local, remote_refusal};

// Declared here, not in the generated units/mod.rs (rewritten by `rust-anything app wire`).
#[path = "nr_chat_adapters.rs"]
mod nr_chat_adapters;
#[path = "nr_chat_combo.rs"]
mod nr_chat_combo;
#[path = "nr_chat_core_call.rs"]
mod nr_chat_core_call;
#[path = "nr_chat_gate.rs"]
mod nr_chat_gate;
#[path = "nr_chat_pump.rs"]
mod nr_chat_pump;
#[path = "nr_chat_run.rs"]
mod nr_chat_run;
#[path = "nr_chat_state.rs"]
mod nr_chat_state;
pub(super) use nr_chat_adapters::LiveRefreshClients;
pub(crate) use nr_chat_gate::{has_own_proxy, owns_logins, takes_api_key};
pub(super) use nr_chat_live::{ReqwestTransport as DirectTransport, uuid_v4};
pub(super) use nr_chat_state::DbCall;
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
#[path = "nr_chat_tests.rs"]
mod tests;
