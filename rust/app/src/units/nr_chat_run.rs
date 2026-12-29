//! Runs the handler for one request, or for one member of a combo, and says who answers.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use serde_json::Value;

use super::nr_chat_adapters::{
    Auth, Bypass, Clock, KeyAccess, Logger, Models, Refresh, Router, Savers, Settings,
};
use super::nr_chat_core_call::Core;
use super::nr_chat_state::{GateEnv, Live, Phase, PumpCtx, PumpJob, Shared, now_ms};
use super::{READ_FAILED, nr_chat_combo};
use crate::db::Database;

/// How one handler run ended.
pub(super) enum RunOutcome {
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
pub(super) struct Member {
    pub(super) body: Value,
    pub(super) model: String,
    /// One of a fusion panel: the logged request has no tools either (chat.js:151-156).
    pub(super) panel: bool,
    pub(super) api_key: Option<String>,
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
pub(super) fn run_handler(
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
