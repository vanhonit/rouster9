//! Serves a combo: `handleComboChat` (open-sse/services/combo.js) over the live chat path. The
//! decisions are `nr_chat_handler::combo`; this file sends the requests, reads the streams and
//! waits.
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::{Body, Bytes};
use axum::response::Response;
use futures_util::StreamExt;
use nr_chat_handler::ComboPlan;
use nr_chat_handler::combo::{ComboRun, Observed, PeekState, Step, peek_deadline, supports};
use serde_json::{Map, Value};

use super::super::nr_console_log as console;
use super::nr_chat_gate::NO_CONNECTIONS;
use super::{
    Database, GateEnv, Member, READ_FAILED, RunOutcome, SendLogger, Shared, StdoutLogger,
    body_text, gate, now_ms, response_from_handler, response_from_stream, run_handler,
    streaming_body, with_db,
};

/// One request a combo serves.
pub(super) struct ComboJob {
    pub database: Arc<Database>,
    pub url: String,
    pub input: Arc<Value>,
    pub gate: GateEnv,
    pub plan: ComboPlan,
}

/// Rust serves a combo only when it can serve every member: Node cannot take over once a request
/// has been sent. A member without an account is fine, the loop goes past it as Node does.
/// Without a Node behind it (`alone`), Rust leaves out the members it cannot serve and refuses only
/// when none is left.
pub(super) fn admit(
    shared: &Shared,
    mut plan: ComboPlan,
    alone: bool,
) -> Result<ComboPlan, String> {
    if !supports(&plan.strategy) {
        return Err(format!("combo strategy {} is not ported", plan.strategy));
    }
    with_db(shared, Err(READ_FAILED.to_owned()), |db, live| {
        let mut served = Vec::new();
        let mut refused = None;
        for model in &plan.models {
            let info = nr_chat_seams::get_model_info(db, model)?;
            let Some(provider) = info["provider"].as_str() else {
                return Ok(Err(format!("combo member {model} has no provider")));
            };
            let name = info["model"].as_str().unwrap_or(model);
            if let Err(reason) = gate(db, live, provider, name)?
                && reason != NO_CONNECTIONS
            {
                let reason = format!("combo member {model}: {reason}");
                if !alone {
                    return Ok(Err(reason));
                }
                console::warn("COMBO", &format!("Left out: {reason}"));
                refused.get_or_insert(reason);
                continue;
            }
            served.push(model.clone());
        }
        if let Some(reason) = refused.filter(|_| served.is_empty()) {
            return Ok(Err(reason));
        }
        plan.models = served;
        Ok(Ok(plan))
    })
}

/// A member's answer, kept until the combo has chosen one.
enum Kept {
    Whole(Value),
    Stream(Response),
    Failed,
}

pub(super) async fn serve(job: ComboJob) -> Response {
    match drive(job).await {
        Ok(response) => response,
        Err(reason) => {
            eprintln!("[RUST-CHAT] combo failed: {reason}");
            response_from_handler(nr_chat_handler::error_response(500, "Internal error"))
        }
    }
}

async fn drive(job: ComboJob) -> Result<Response, String> {
    let plan = &job.plan;
    let mut run = ComboRun::new(
        &job.input["body"],
        plan.models.clone(),
        &plan.name,
        &plan.strategy,
        &plan.sticky_limit,
        nr_chat_seams::js_date_get_time,
    )?;
    job.gate.committed.store(true, Ordering::SeqCst);
    std::eprintln!("[RUST-CHAT] answered by Rust: combo {}", plan.name);
    console::info(
        "CHAT",
        &format!(
            "Combo \"{}\" with {} models (strategy: {}, sticky: {})",
            plan.name,
            plan.models.len(),
            plan.strategy,
            nr_jsw::js_to_string(&plan.sticky_limit),
        ),
    );
    let mut answers = Vec::new();
    loop {
        match run.next_step(now_ms()) {
            Step::Wait(ms) => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
            Step::Call(model) => {
                let (turn, all) = (answers.len() + 1, plan.models.len());
                console::info("COMBO", &format!("Trying model {turn}/{all}: {model}"));
                let outcome = call_member(&job, model).await;
                answers.push(observe(&mut run, outcome).await?);
            }
            Step::Answer(answer) => return Ok(response_from_handler(answer)),
            Step::Member(index) => {
                return match answers.swap_remove(index) {
                    Kept::Whole(answer) => Ok(response_from_handler(answer)),
                    Kept::Stream(response) => Ok(response),
                    Kept::Failed => Err("the chosen member has no answer".to_owned()),
                };
            }
        }
    }
}

async fn call_member(job: &ComboJob, model: String) -> Result<RunOutcome, String> {
    let member = Member {
        body: job.plan.member_body(&job.input["body"], &model)?,
        model,
        api_key: job.plan.api_key.clone(),
    };
    let (database, url) = (Arc::clone(&job.database), job.url.clone());
    let (input, gate) = (Arc::clone(&job.input), job.gate.clone());
    tokio::task::spawn_blocking(move || run_handler(database, url, &input, gate, Some(member)))
        .await
        .map_err(|_| "Internal error".to_owned())
}

async fn observe(run: &mut ComboRun, outcome: Result<RunOutcome, String>) -> Result<Kept, String> {
    match outcome {
        Ok(RunOutcome::Stream(value, job)) => {
            let logger = StdoutLogger { tag: job.ctx.tag };
            let body = streaming_body(*job, SendLogger(Box::new(logger)));
            let (peek, has_content, body) = peek_body(body).await;
            observe_stream(run, &peek, has_content)?;
            Ok(Kept::Stream(response_from_stream(value, body)))
        }
        Ok(RunOutcome::Answer(value)) => {
            observe_whole(run, &value)?;
            Ok(Kept::Whole(value))
        }
        Ok(RunOutcome::Original(reason)) => failed(run, &reason),
        Ok(RunOutcome::Combo(_)) => failed(run, "a combo inside a combo"),
        Err(reason) => failed(run, &reason),
    }
}

fn failed(run: &mut ComboRun, reason: &str) -> Result<Kept, String> {
    run.observe(&Observed::Thrown(reason), now_ms())?;
    Ok(Kept::Failed)
}

pub(in crate::units) fn observe_stream(
    run: &mut ComboRun,
    peek: &PeekState,
    has_content: bool,
) -> Result<(), String> {
    let finish_reason = &peek.finish_reason();
    run.observe(
        &Observed::Stream {
            has_content,
            finish_reason,
        },
        now_ms(),
    )
}

fn observe_whole(run: &mut ComboRun, value: &Value) -> Result<(), String> {
    let status = value["status"].as_i64().unwrap_or(500);
    let mut headers = Map::new();
    for pair in value["headers"].as_array().into_iter().flatten() {
        if let Some(name) = pair[0].as_str() {
            headers.insert(name.to_ascii_lowercase(), pair[1].clone());
        }
    }
    let headers = Value::Object(headers);
    let body = &body_text(value);
    let event_stream = headers["content-type"]
        .as_str()
        .is_some_and(|kind| kind.to_ascii_lowercase().contains("text/event-stream"));
    if event_stream && (200..300).contains(&status) {
        let mut peek = PeekState::default();
        if !peek.push(body.as_bytes())? {
            peek.finish()?;
        }
        return observe_stream(run, &peek, peek.has_content());
    }
    run.observe(
        &Observed::Answer {
            status,
            status_text: "",
            headers: &headers,
            body,
        },
        now_ms(),
    )
}

/// `peekStreamForContent` and `reconstructStream` (emptyFailover.js:152-228): reads until the
/// first content, the end or the deadline, and gives back a body that starts from the beginning.
/// After the deadline the stream counts as content: a slow answer is never thrown away.
pub(in crate::units) async fn peek_body(body: Body) -> (PeekState, bool, Body) {
    let mut stream = body.into_data_stream().fuse();
    let mut head: Vec<Result<Bytes, axum::Error>> = Vec::new();
    let mut peek = PeekState::default();
    let deadline = tokio::time::Instant::now() + peek_deadline();
    let mut late = false;
    loop {
        match tokio::time::timeout_at(deadline, stream.next()).await {
            Err(_) => {
                late = true;
                break;
            }
            Ok(None) => {
                late = peek.finish().is_err();
                break;
            }
            Ok(Some(Err(error))) => {
                head.push(Err(error));
                break;
            }
            Ok(Some(Ok(chunk))) => {
                // An event the scanner cannot read is passed on, not dropped.
                let seen = peek.push(&chunk);
                head.push(Ok(chunk));
                late = seen.is_err();
                if seen.unwrap_or(true) {
                    break;
                }
            }
        }
    }
    let has_content = late || peek.has_content();
    let body = Body::from_stream(futures_util::stream::iter(head).chain(stream));
    (peek, has_content, body)
}
