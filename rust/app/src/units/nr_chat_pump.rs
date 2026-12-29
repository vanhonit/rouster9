//! The stream pump: reads the upstream answer, runs the stream machine and writes to the client.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::{Body, Bytes};
use futures_util::StreamExt;
use nr_chat_core::live_stream::{DEBUG_TAG, LiveStream};
use nr_chat_core::seams::{Hooks as CoreHooks, Logger as PumpLogger, UsageStore as PumpUsageStore};
use nr_chat_core::sse_stream::{SseIo, SseStreamOptions};
use nr_chat_core::stream_controller::{PipeEffect, StreamError};
use serde_json::{Value, json};

use super::super::nr_console_log as console;
use super::nr_chat_live::{self, DbUsage, StdoutLogger};
use super::nr_chat_state::{PumpJob, STREAM_DEBUG_ENABLED, now_ms};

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
pub(super) fn streaming_body(job: PumpJob, logger: SendLogger) -> Body {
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
pub(super) struct SendLogger(pub(super) Box<dyn PumpLogger + Send>);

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

#[cfg(test)]
#[path = "nr_chat_tests_pump.rs"]
mod tests;
