//! Serves a combo: `handleComboChat` (open-sse/services/combo.js) over the live chat path. The
//! decisions are `nr_chat_handler::combo`; this file sends the requests, reads the streams and
//! waits.
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::{Body, Bytes, to_bytes};
use axum::response::Response;
use futures_util::StreamExt;
use nr_chat_handler::ComboPlan;
use nr_chat_handler::combo::{ComboRun, Observed, PeekState, Step, peek_deadline, supports};
use nr_chat_handler::fusion::{
    Fusion, Next, Quorum, Settled, chosen_judge, panel_body, panel_text,
};
use nr_chat_handler::smart::{Ordered, Smart};
use serde_json::{Map, Value};

use super::super::nr_console_log as console;
use super::super::nr_media::router;
use super::nr_chat_gate::NO_CONNECTIONS;
use super::{
    Database, GateEnv, Member, PumpJob, READ_FAILED, RunOutcome, SendLogger, Shared, StdoutLogger,
    body_text, gate, now_ms, response_from_handler, response_from_stream, run_handler,
    streaming_body, with_db,
};

const FUSION: &str = "fusion";
const SMART: &str = "smart";
/// The largest answer of a panel member that is read.
const MAX_ANSWER: usize = 64 * 1024 * 1024;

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
    let fusion = plan.strategy == FUSION;
    if !fusion && plan.strategy != SMART && !supports(&plan.strategy) {
        return Err(format!("combo strategy {} is not ported", plan.strategy));
    }
    with_db(shared, Err(READ_FAILED.to_owned()), |db, live| {
        let mut check = |model: &str| {
            let info = nr_chat_seams::get_model_info(db, model)?;
            let Some(provider) = info["provider"].as_str() else {
                return Ok(Err(None));
            };
            let name = info["model"].as_str().unwrap_or(model);
            Ok::<_, String>(match gate(db, live, provider, name)? {
                Err(reason) if reason != NO_CONNECTIONS => Err(Some(reason)),
                _ => Ok(()),
            })
        };
        let mut served = Vec::new();
        let mut refused = None;
        for model in &plan.models {
            if let Err(reason) = check(model)? {
                let Some(reason) = reason else {
                    return Ok(Err(format!("combo member {model} has no provider")));
                };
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
        // The judge comes last: found out then, the whole panel would have been paid for nothing.
        let judge = chosen_judge(&plan.own["judgeModel"]).filter(|_| fusion && served.len() > 1);
        if let Some(judge) = judge
            && let Err(reason) = check(&judge)?
        {
            let reason = reason.unwrap_or_else(|| "it has no provider".to_owned());
            return Ok(Err(format!("fusion judge {judge}: {reason}")));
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
    let answer = if job.plan.strategy == FUSION {
        fuse(Arc::new(job)).await
    } else {
        drive(job).await
    };
    match answer {
        Ok(response) => response,
        Err(reason) => {
            eprintln!("[RUST-CHAT] combo failed: {reason}");
            response_from_handler(nr_chat_handler::error_response(500, "Internal error"))
        }
    }
}

async fn drive(job: ComboJob) -> Result<Response, String> {
    let plan = &job.plan;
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
    let (body, date) = (&job.input["body"], nr_chat_seams::js_date_get_time);
    let mut run = if plan.strategy == SMART {
        ComboRun::in_order(body, route(&job).await?, date)?
    } else {
        let (strategy, sticky) = (&plan.strategy, &plan.sticky_limit);
        ComboRun::new(
            body,
            plan.models.clone(),
            &plan.name,
            strategy,
            sticky,
            date,
        )?
    };
    let mut answers = Vec::new();
    loop {
        match run.next_step(now_ms()) {
            Step::Wait(ms) => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
            Step::Call(model) => {
                let (turn, all) = (answers.len() + 1, plan.models.len());
                console::info("COMBO", &format!("Trying model {turn}/{all}: {model}"));
                let body = job.plan.member_body(&job.input["body"], &model)?;
                let outcome = call_member(&job, model, body, false).await;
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

/// combo.js:373-450: the order the router model gives, or the one the conversation already has.
async fn route(job: &ComboJob) -> Result<Ordered, String> {
    let plan = &job.plan;
    let (models, session) = (plan.models.clone(), plan.session.as_deref());
    let smart = Smart::new(&plan.name, models, session, &plan.own, now_ms());
    let choice = if smart.asks_router() {
        let router = &plan.own["routerModel"];
        router::choose(&job.database, &job.input["body"], &plan.models, router).await
    } else {
        Value::Null
    };
    let ordered = smart.order(&choice, now_ms())?;
    console::info("COMBO", &format!("smart-router: {}", ordered.why));
    Ok(ordered)
}

/// `handleFusionChat`: everyone at once, then the judge.
async fn fuse(job: Arc<ComboJob>) -> Result<Response, String> {
    let plan = &job.plan;
    let body = &job.input["body"];
    let count = plan.models.len();
    job.gate.committed.store(true, Ordering::SeqCst);
    std::eprintln!("[RUST-CHAT] answered by Rust: combo {}", plan.name);
    let line = format!(
        "Combo \"{}\" with {count} models (strategy: fusion)",
        plan.name
    );
    console::info("CHAT", &line);
    let next = match Fusion::new(&plan.models, &plan.own) {
        Ok(fusion) => {
            let line = format!(
                "Combo \"{}\" | panel={count} [{}] | judge={} | quorum={}",
                plan.name,
                fusion.panel.join(", "),
                fusion.judge,
                nr_jsw::number_to_string(fusion.quorum),
            );
            console::info("FUSION", &line);
            let answers = ask_panel(&job, &fusion).await?;
            fusion.conclude(body, &answers)
        }
        Err(next) => next,
    };
    let (model, body) = match next {
        Next::Answer(answer) => return Ok(response_from_handler(answer)),
        Next::Direct(model) => (model, body.clone()),
        Next::Judge { model, body } => {
            console::info("FUSION", &format!("Judging the answers with {model}"));
            (model, body)
        }
    };
    match call_member(&job, model, body, false).await? {
        RunOutcome::Answer(value) => Ok(response_from_handler(value)),
        RunOutcome::Stream(value, pump) => Ok(response_from_stream(value, pumped(*pump))),
        RunOutcome::Original(reason) => Err(reason),
        RunOutcome::Combo(_) => Err("a combo inside a combo".to_owned()),
    }
}

/// The answers that came in time, in the order of the panel. A member that is late goes on by
/// itself, so its usage is still recorded; nobody reads its answer.
async fn ask_panel(job: &Arc<ComboJob>, fusion: &Fusion) -> Result<Vec<(String, String)>, String> {
    let body = panel_body(&job.input["body"])?;
    let (send, mut arrived) = tokio::sync::mpsc::unbounded_channel();
    for (index, model) in fusion.panel.iter().enumerate() {
        let (job, model, body) = (Arc::clone(job), model.clone(), body.clone());
        let send = send.clone();
        tokio::spawn(async move {
            let answer = whole(call_member(&job, model, body, true).await).await;
            // Nobody listens any more: the panel has closed.
            let _ = send.send((index, answer));
        });
    }
    drop(send);
    let started = tokio::time::Instant::now();
    let after = |ms| tokio::time::Instant::now() + std::time::Duration::from_millis(ms);
    let mut deadline = after(fusion.hard_timeout_ms);
    let mut quorum = Quorum::new(fusion);
    let mut answers = vec![None; fusion.panel.len()];
    while let Ok(Some((index, answer))) = tokio::time::timeout_at(deadline, arrived.recv()).await {
        let settled = quorum.settle(answer.is_ok());
        answers[index] = Some(answer);
        match settled {
            Settled::Wait => {}
            Settled::StartGrace => deadline = deadline.min(after(fusion.grace_ms)),
            Settled::All => break,
        }
    }
    let took = started.elapsed().as_millis();
    console::info("FUSION", &format!("fan-out collected in {took}ms"));
    let mut texts = Vec::new();
    for (model, answer) in fusion.panel.iter().zip(answers) {
        let refused = |why: &str| console::warn("FUSION", &format!("Panel {model} {why}"));
        match answer {
            None => refused("dropped (straggler/timeout)"),
            Some(Err(reason)) => refused(&reason),
            Some(Ok(body)) => match nr_jsw::parse(&body) {
                None => refused("unparseable"),
                Some(answer) => {
                    let text = panel_text(&answer)?;
                    if text.is_empty() {
                        refused("returned empty content");
                    } else {
                        console::info("FUSION", &format!("Panel {model} ok"));
                        texts.push((model.clone(), text));
                    }
                }
            },
        }
    }
    Ok(texts)
}

/// The body of a 2xx answer, or why there is none.
async fn whole(outcome: Result<RunOutcome, String>) -> Result<String, String> {
    let (value, body) = match outcome? {
        RunOutcome::Answer(value) => {
            let body = body_text(&value);
            (value, body)
        }
        // Read to its end, so that its usage is recorded.
        RunOutcome::Stream(value, pump) => {
            let bytes = to_bytes(pumped(*pump), MAX_ANSWER).await;
            let bytes = bytes.map_err(|error| error.to_string())?;
            (value, String::from_utf8_lossy(&bytes).into_owned())
        }
        RunOutcome::Original(reason) => return Err(reason),
        RunOutcome::Combo(_) => return Err("a combo inside a combo".to_owned()),
    };
    let status = value["status"].as_i64().unwrap_or(500);
    let good = (200..300).contains(&status);
    if good {
        Ok(body)
    } else {
        Err(format!("failed ({status})"))
    }
}

fn pumped(pump: PumpJob) -> Body {
    let logger = StdoutLogger { tag: pump.ctx.tag };
    streaming_body(pump, SendLogger(Box::new(logger)))
}

async fn call_member(
    job: &ComboJob,
    model: String,
    body: Value,
    panel: bool,
) -> Result<RunOutcome, String> {
    let member = Member {
        body,
        model,
        panel,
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
            let (peek, has_content, body) = peek_body(pumped(*job)).await;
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

fn observe_stream(run: &mut ComboRun, peek: &PeekState, has_content: bool) -> Result<(), String> {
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
async fn peek_body(body: Body) -> (PeekState, bool, Body) {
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
