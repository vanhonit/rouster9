//! F7: the pump-agnostic live-stream state machine (ADR-050). `LiveStream` owns the F5
//! transform ([`SseStream`]), the F6 raw-byte watchdog ([`RawByteWatchdog`]) and the F6 stream
//! controller ([`StreamController`]) and drives them synchronously, in the effect order
//! `pipeWithDisconnect` observes (`open-sse/utils/streamHandler.js:195-228`), without any async
//! runtime: each method takes one event (raw chunk, timer fire, upstream EOF, client
//! disconnect, read error), mutates the state machines, and returns the [`PipeEffect`] list
//! the async adapter must execute. Effects are never executed here — no tokio, no I/O.
//!
//! Adapter contract:
//! - `Debug` lines are emitted under [`LiveStream::DEBUG_TAG`] (`"STREAM"`,
//!   streamHandler.js:202).
//! - Executing `PipeEffect::ArmTimer` calls `Hooks::set_timer` and reports the id back with
//!   `watchdog.timer_armed(id)` so a later clear can emit `PipeEffect::ClearTimer`.
//! - `PipeEffect::Activity` is the raw-chunk tap's `streamController.onActivity?.()`
//!   (streamHandler.js:240; chatCore.js:368 wires `pending?.touch`) — the adapter maps it to
//!   `StreamController::fire_activity`.
//! - `on_timer(timer_id, generation, ..)` first lets the F5 stream answer (it is a no-op
//!   unless `timer_id` is its completion-flush timer) and otherwise lets the watchdog decide
//!   on `generation`. Pass the generation of the `ArmTimer` effect the timer came from; pass
//!   `0` for stream-owned timers — after `start` the watchdog generation is `>= 1`, so a
//!   completion-flush timer can never trip a stall.
//! - On `PipeEffect::EmitTerminal` the adapter takes the terminal writer with
//!   [`LiveStream::take_terminal`] and runs it once with the terminal reason.
use crate::seams::{Hooks, Logger};
use crate::sse_stream::{SseIo, SseStream, SseStreamOptions};
use crate::stream_controller::{PipeEffect, RawByteWatchdog, StreamController, StreamError};

/// The dbg tag of `pipeWithDisconnect` (`streamHandler.js:202`).
pub const DEBUG_TAG: &str = "STREAM";

/// The `onAbortTerminal` writer (`streamHandler.js:195`): called with the terminal reason,
/// answering the final bytes for the client sink.
pub type TerminalWriter = Box<dyn FnOnce(&str) -> Vec<u8>>;

/// One live SSE pipe: the F5 transform driven through the F6 controller and watchdog.
pub struct LiveStream {
    /// The F5 SSE transform.
    pub stream: SseStream,
    /// The F6 raw-byte stall watchdog.
    pub watchdog: RawByteWatchdog,
    /// The F6 stream controller (abort signal, disconnect/error bookkeeping).
    pub controller: StreamController,
    provider: String,
    model: String,
    /// The req tag of the controller's status lines.
    req_tag: String,
    terminal: Option<TerminalWriter>,
    /// A terminal event (stall, stream error, read error, disconnect) ended the pipe.
    closed: bool,
    /// `on_upstream_eof` completed the F5 stream.
    finished: bool,
}

impl LiveStream {
    /// `pipeWithDisconnect(providerResponse, transformStream, streamController, ..)` with the
    /// pieces already built: `SseStream::new` for the transform, `RawByteWatchdog::new` and
    /// `StreamController::new` (which read the clock once each) for the F6 halves.
    pub fn new(
        options: SseStreamOptions,
        provider: &str,
        model: &str,
        stall_timeout_ms: f64,
        hooks: &mut dyn Hooks,
    ) -> Result<Self, String> {
        let stream = SseStream::new(options)?;
        let watchdog = RawByteWatchdog::new(stall_timeout_ms, hooks.now_ms());
        let controller = StreamController::new(hooks);
        Ok(Self {
            stream,
            watchdog,
            controller,
            provider: provider.to_owned(),
            model: model.to_owned(),
            req_tag: DEBUG_TAG.to_owned(),
            terminal: None,
            closed: false,
            finished: false,
        })
    }

    /// Stores the `onAbortTerminal` writer; the adapter takes it on `EmitTerminal`.
    pub fn set_terminal(&mut self, terminal: TerminalWriter) {
        self.terminal = Some(terminal);
    }

    /// Takes the terminal writer exactly once; `None` afterwards.
    pub fn take_terminal(&mut self) -> Option<TerminalWriter> {
        self.terminal.take()
    }

    /// The pipe opens: announce on the `"STREAM"` tag, then the watchdog's start effects
    /// (arm the first stall deadline, debug the pipe start).
    pub fn start(&mut self, hooks: &mut dyn Hooks, logger: &mut dyn Logger) -> Vec<PipeEffect> {
        logger.debug(
            DEBUG_TAG,
            &format!(
                "live pipe | provider={} | model={}",
                self.provider, self.model
            ),
        );
        self.watchdog.start_effects(hooks.now_ms())
    }

    /// One upstream byte chunk (streamHandler.js:229-246 read loop): watchdog raw-chunk
    /// effects first (debug, clear the old deadline, arm the next one), then the F5
    /// transform. A transform error is a stream error.
    pub fn on_raw_chunk(
        &mut self,
        bytes: &[u8],
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        if self.finished || self.closed {
            return Vec::new();
        }
        let mut effects = self.watchdog.raw_chunk_effects(bytes.len(), hooks.now_ms());
        if let Err(error) = self.stream.transform(bytes, io, out) {
            let stream_error = StreamError {
                name: "Error".to_owned(),
                message: error,
                stack: None,
            };
            effects.extend(self.stream_error(&stream_error, hooks, logger));
        }
        effects
    }

    /// The wrapped `handleError` of streamHandler.js:225: the watchdog's error debug (which
    /// also clears the stall deadline), then the controller's status line. The chatCore
    /// `onError` callback (usage rows) is the F3 glue's job, not the pump's.
    fn stream_error(
        &mut self,
        error: &StreamError,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        let duration = hooks.now_ms() - self.controller.start_time();
        let effects = self.watchdog.error_effects(&error.message, duration);
        self.controller.handle_error(
            error,
            &self.provider,
            &self.model,
            &self.req_tag,
            hooks,
            logger,
            &mut |_| {},
        );
        self.closed = true;
        effects
    }

    /// A timer fired. The stream answers only when `timer_id` is its completion-flush timer
    /// (a no-op otherwise, so stall timers fall through); the watchdog then decides on
    /// `generation`: stale or inactive is a no-op, a live deadline runs
    /// `controller.handle_error(Error "stream stall timeout")` and aborts the pipe
    /// (streamHandler.js:208-214).
    pub fn on_timer(
        &mut self,
        timer_id: u64,
        generation: u64,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        self.stream.on_timer(timer_id, io, out);
        let effects = self.watchdog.timeout_effects(generation, hooks.now_ms());
        if effects.is_empty() {
            return effects;
        }
        let error = StreamError {
            name: "Error".to_owned(),
            message: self.watchdog.abort_message().to_owned(),
            stack: None,
        };
        self.controller.handle_error(
            &error,
            &self.provider,
            &self.model,
            &self.req_tag,
            hooks,
            logger,
            &mut |_| {},
        );
        self.controller.abort();
        self.closed = true;
        effects
    }

    /// Upstream EOF: watchdog eof effects, the F5 flush (which finalizes usage and fires
    /// `onStreamComplete` once), watchdog complete effects, then `controller.handle_complete`.
    /// A second EOF is a no-op.
    pub fn on_upstream_eof(
        &mut self,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        if self.finished || self.closed {
            return Vec::new();
        }
        // The F5 flush reports through `SseIo`'s own dbg/usage seams; the logger stays
        // reserved for the F3 glue.
        let _ = logger;
        let mut effects = self
            .watchdog
            .eof_effects(hooks.now_ms() - self.controller.start_time());
        self.stream.flush(io, out);
        let duration = hooks.now_ms() - self.controller.start_time();
        effects.extend(self.watchdog.complete_effects(duration));
        self.controller.handle_complete(hooks);
        self.finished = true;
        effects
    }

    /// The client went away: watchdog disconnect effects, `controller.handle_disconnect`, then
    /// the close (the terminal once when configured, then `CloseOutput`).
    pub fn on_disconnect(
        &mut self,
        reason: &str,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        if self.closed || self.finished {
            return Vec::new();
        }
        let duration = hooks.now_ms() - self.controller.start_time();
        let mut effects = self.watchdog.disconnect_effects(reason, duration);
        // The chatCore disconnect callback (usage rows) is the F3 glue's job, not the pump's.
        self.controller.handle_disconnect(
            reason,
            &self.provider,
            &self.model,
            hooks,
            logger,
            &mut |_, _| {},
        );
        effects.extend(
            self.watchdog
                .disconnected_terminal_effects(self.terminal.is_some()),
        );
        self.closed = true;
        effects
    }

    /// The upstream read failed: the watchdog's read-error decision drives the effect list,
    /// the controller hears the error when it was not the controller itself that closed, and
    /// `EmitTerminal` is emitted once when a terminal is configured.
    pub fn on_read_error(
        &mut self,
        err: &StreamError,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        let connected = self.controller.is_connected();
        let (decision, effects) = self.watchdog.read_error_decision(
            connected,
            &err.name,
            &err.message,
            "",
            self.terminal.is_some(),
        );
        if decision.handle_controller_error {
            // The chatCore onError callback (usage rows) is the F3 glue's job, not the pump's.
            self.controller.handle_error(
                err,
                &self.provider,
                &self.model,
                &self.req_tag,
                hooks,
                logger,
                &mut |_| {},
            );
        }
        self.closed = true;
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seams::UsageStore;
    use serde_json::{Value, json};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    type Shared<T> = Rc<RefCell<T>>;

    fn shared<T>(value: T) -> Shared<T> {
        Rc::new(RefCell::new(value))
    }

    /// Clock, timer and randomness seams shared through `Rc` so assertions survive the
    /// `&mut dyn` borrows.
    struct TestHooks {
        clock: Shared<f64>,
        timers: Shared<Vec<(u64, f64)>>,
        cleared: Shared<Vec<u64>>,
        next_timer: Cell<u64>,
    }

    impl TestHooks {
        fn new(clock: &Shared<f64>) -> Self {
            Self {
                clock: Rc::clone(clock),
                timers: shared(Vec::new()),
                cleared: shared(Vec::new()),
                next_timer: Cell::new(1),
            }
        }
    }

    impl Hooks for TestHooks {
        fn now_ms(&mut self) -> f64 {
            *self.clock.borrow()
        }
        fn random(&mut self) -> f64 {
            0.5
        }
        fn uuid(&mut self) -> String {
            "test-uuid".to_owned()
        }
        fn set_timer(&mut self, delay_ms: f64) -> u64 {
            let id = self.next_timer.get();
            self.next_timer.set(id + 1);
            self.timers.borrow_mut().push((id, delay_ms));
            id
        }
        fn clear_timer(&mut self, id: u64) {
            self.cleared.borrow_mut().push(id);
        }
    }

    #[derive(Clone)]
    struct TestLogger {
        rows: Shared<Vec<String>>,
    }

    impl TestLogger {
        fn new() -> Self {
            Self {
                rows: shared(Vec::new()),
            }
        }
    }

    impl Logger for TestLogger {
        fn debug(&mut self, tag: &str, message: &str) {
            self.rows
                .borrow_mut()
                .push(format!("debug {tag} {message}"));
        }
        fn line(&mut self, req_tag: &str, icon: &str, text: &str) {
            self.rows
                .borrow_mut()
                .push(format!("line {req_tag} {icon} {text}"));
        }
        fn error_line(&mut self, req_tag: &str, icon: &str, text: &str) {
            self.rows
                .borrow_mut()
                .push(format!("error {req_tag} {icon} {text}"));
        }
        fn fmt_think(&self, _thinking: &Value) -> String {
            String::new()
        }
        fn tag_for_session(&self, seed: &str) -> String {
            seed.to_owned()
        }
    }

    struct TestUsage {
        calls: Shared<Vec<String>>,
    }

    impl TestUsage {
        fn new() -> Self {
            Self {
                calls: shared(Vec::new()),
            }
        }
    }

    impl UsageStore for TestUsage {
        fn track_pending(&mut self, _args: Value) -> Option<crate::seams::PendingHandle> {
            self.calls.borrow_mut().push("track_pending".to_owned());
            Some(crate::seams::PendingHandle { id: 1 })
        }
        fn pending_finish(&mut self, id: u64, failed: bool) {
            self.calls
                .borrow_mut()
                .push(format!("pending_finish {id} {failed}"));
        }
        fn pending_touch(&mut self, id: u64) {
            self.calls.borrow_mut().push(format!("pending_touch {id}"));
        }
        fn append_request_log(&mut self, _args: Value) {
            self.calls
                .borrow_mut()
                .push("append_request_log".to_owned());
        }
        fn save_request_detail(&mut self, _args: Value) {
            self.calls
                .borrow_mut()
                .push("save_request_detail".to_owned());
        }
        fn save_request_usage(&mut self, _args: Value) {
            self.calls
                .borrow_mut()
                .push("save_request_usage".to_owned());
        }
        fn save_usage_stats(&mut self, _args: Value) {
            self.calls.borrow_mut().push("save_usage_stats".to_owned());
        }
    }

    /// A passthrough OpenAI stream: no translator, no registry quirks, pure line plumbing.
    fn openai_options() -> SseStreamOptions {
        SseStreamOptions::passthrough(
            json!("openai"),
            json!("gpt-test"),
            json!("conn-1"),
            json!({"model": "gpt-test", "messages": []}),
            json!("sk-test"),
            json!({"$map": []}),
            false,
        )
    }

    fn passthrough_chunks() -> Vec<Vec<u8>> {
        vec![
            br#"data: {"choices":[{"delta":{"content":"he"}}]}"#.to_vec(),
            b"\n\n".to_vec(),
            br#"data: {"choices":[{"delta":{"content":"llo"}}]}"#.to_vec(),
            b"\n\n".to_vec(),
            b"data: [DONE]\n\n".to_vec(),
        ]
    }

    /// (1) Pump parity with F5: the same chunks through `on_raw_chunk` produce the same
    /// client bytes as calling `SseStream::transform` directly.
    #[test]
    fn passthrough_chunks_match_the_stream_called_directly() {
        let clock = shared(1_000.0);
        let chunks = passthrough_chunks();
        // The direct F5 run.
        let mut direct_hooks = TestHooks::new(&clock);
        let mut direct = SseStream::new(openai_options()).unwrap();
        let mut direct_out: Vec<String> = Vec::new();
        {
            let mut usage = TestUsage::new();
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let mut io = SseIo {
                hooks: &mut direct_hooks,
                usage: &mut usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: None,
                on_terminal: None,
                time_string: &mut time,
            };
            for chunk in &chunks {
                direct.transform(chunk, &mut io, &mut direct_out).unwrap();
            }
        }
        assert!(!direct_out.is_empty());
        // The pump run, with the same clock.
        let mut event_hooks = TestHooks::new(&clock);
        let mut io_hooks = TestHooks::new(&clock);
        let mut logger = TestLogger::new();
        let mut live = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut event_hooks,
        )
        .unwrap();
        let start_effects = live.start(&mut event_hooks, &mut logger);
        assert_eq!(
            start_effects[0],
            PipeEffect::ArmTimer {
                generation: 1,
                delay_ms: 10_000
            }
        );
        let mut pump_out: Vec<String> = Vec::new();
        {
            let mut usage = TestUsage::new();
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let mut io = SseIo {
                hooks: &mut io_hooks,
                usage: &mut usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: None,
                on_terminal: None,
                time_string: &mut time,
            };
            for chunk in &chunks {
                let effects =
                    live.on_raw_chunk(chunk, &mut io, &mut pump_out, &mut event_hooks, &mut logger);
                assert!(matches!(effects.first(), Some(PipeEffect::Activity)));
                assert!(matches!(effects.last(), Some(PipeEffect::ArmTimer { .. })));
            }
        }
        assert_eq!(pump_out, direct_out);
        // The watchdog saw every raw byte the pump was handed.
        let (chunk_count, bytes, _) = live.watchdog.stats();
        assert_eq!(chunk_count, chunks.len() as u64);
        assert_eq!(
            bytes,
            chunks.iter().map(|chunk| chunk.len() as u64).sum::<u64>()
        );
    }

    /// (2) A stall timer with a stale generation is a no-op; the current generation runs
    /// `handle_error("stream stall timeout")` and the abort marker, exactly once.
    #[test]
    fn stall_timer_stale_generation_is_a_noop_and_current_generation_errors_and_aborts() {
        let clock = shared(1_000.0);
        let mut event_hooks = TestHooks::new(&clock);
        let mut io_hooks = TestHooks::new(&clock);
        let logger = TestLogger::new();
        let log_rows = Rc::clone(&logger.rows);
        let mut logger = logger;
        let mut live = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10.0,
            &mut event_hooks,
        )
        .unwrap();
        live.start(&mut event_hooks, &mut logger);
        let mut out: Vec<String> = Vec::new();
        // Stale generation (0 predates `start`): nothing at all happens.
        {
            let mut usage = TestUsage::new();
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let mut io = SseIo {
                hooks: &mut io_hooks,
                usage: &mut usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: None,
                on_terminal: None,
                time_string: &mut time,
            };
            assert!(
                live.on_timer(7, 0, &mut io, &mut out, &mut event_hooks, &mut logger)
                    .is_empty()
            );
        }
        // Only the `start` announcement is on the log so far; no stall status line.
        assert!(
            !log_rows
                .borrow()
                .iter()
                .any(|row| row.contains("stream stall timeout"))
        );
        assert!(live.controller.is_connected());
        // The current generation fires: status line, then the HandleError/Abort markers.
        let mut usage = TestUsage::new();
        let mut dbg = |_: &str, _: &str| {};
        let mut time = || "00:00:00".to_owned();
        let mut io = SseIo {
            hooks: &mut io_hooks,
            usage: &mut usage,
            req_logger: None,
            dbg: &mut dbg,
            on_stream_complete: None,
            on_terminal: None,
            time_string: &mut time,
        };
        let effects = live.on_timer(7, 1, &mut io, &mut out, &mut event_hooks, &mut logger);
        assert_eq!(effects.len(), 3);
        assert!(matches!(effects[0], PipeEffect::Debug(_)));
        assert_eq!(effects[1], PipeEffect::HandleError);
        assert_eq!(effects[2], PipeEffect::Abort);
        assert!(!live.controller.is_connected());
        assert!(
            log_rows
                .borrow()
                .iter()
                .any(|row| row.contains("stream stall timeout"))
        );
        // The watchdog is spent: the same timer again stays quiet.
        assert!(
            live.on_timer(7, 1, &mut io, &mut out, &mut event_hooks, &mut logger)
                .is_empty()
        );
        // The log holds only the `start` announcement plus the one stall status line.
        assert_eq!(log_rows.borrow().len(), 2);
    }

    /// (3) `on_upstream_eof` flushes the F5 stream and completes exactly once; a second EOF
    /// is a no-op.
    #[test]
    fn upstream_eof_flushes_and_completes_exactly_once() {
        let clock = shared(1_000.0);
        let mut event_hooks = TestHooks::new(&clock);
        let mut io_hooks = TestHooks::new(&clock);
        let mut logger = TestLogger::new();
        let mut live = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut event_hooks,
        )
        .unwrap();
        live.start(&mut event_hooks, &mut logger);
        let completes = shared(0u32);
        let mut usage = TestUsage::new();
        let usage_calls = Rc::clone(&usage.calls);
        let mut out: Vec<String> = Vec::new();
        {
            let complete_sink = Rc::clone(&completes);
            let mut on_complete = move |_: Value, _: Value, _: Value| {
                *complete_sink.borrow_mut() += 1;
            };
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let mut io = SseIo {
                hooks: &mut io_hooks,
                usage: &mut usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: Some(&mut on_complete),
                on_terminal: None,
                time_string: &mut time,
            };
            live.on_raw_chunk(
                br#"data: {"choices":[{"delta":{"content":"bye"}}]}"#,
                &mut io,
                &mut out,
                &mut event_hooks,
                &mut logger,
            );
            let effects = live.on_upstream_eof(&mut io, &mut out, &mut event_hooks, &mut logger);
            assert!(effects.iter().any(
                |effect| matches!(effect, PipeEffect::Debug(m) if m.contains("upstream EOF"))
            ));
            assert!(
                effects
                    .iter()
                    .any(|effect| matches!(effect, PipeEffect::Debug(m) if m.contains("complete")))
            );
            assert!(!out.is_empty());
            let bytes_after_first_eof = out.len();
            let usage_rows_after_first_eof = usage_calls.borrow().len();
            assert_eq!(*completes.borrow(), 1);
            // stream.js:474-589 `flush` writes no pending row: the pending flag is cleared by
            // chatCore's own `pending.finish()`, never inside the stream (usageRepo contract
            // of upstream 0856cacc). The one row is `appendRequestLog` of `finalizeStream`.
            assert_eq!(*usage_calls.borrow(), vec!["append_request_log".to_owned()]);
            // The second EOF: no effects, no new bytes, no second completion, no second row.
            assert!(
                live.on_upstream_eof(&mut io, &mut out, &mut event_hooks, &mut logger)
                    .is_empty()
            );
            assert_eq!(out.len(), bytes_after_first_eof);
            assert_eq!(usage_calls.borrow().len(), usage_rows_after_first_eof);
            assert_eq!(*completes.borrow(), 1);
            // Late raw chunks after the flush are dropped too.
            assert!(
                live.on_raw_chunk(
                    b"data: x\n\n",
                    &mut io,
                    &mut out,
                    &mut event_hooks,
                    &mut logger
                )
                .is_empty()
            );
            assert_eq!(out.len(), bytes_after_first_eof);
        }
    }

    /// (4) The terminal is emitted and taken at most once.
    #[test]
    fn terminal_is_emitted_and_taken_at_most_once() {
        let clock = shared(1_000.0);
        let mut event_hooks = TestHooks::new(&clock);
        let mut logger = TestLogger::new();
        let mut live = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut event_hooks,
        )
        .unwrap();
        live.start(&mut event_hooks, &mut logger);
        live.set_terminal(Box::new(|reason| {
            format!("data: {{\"terminal\":\"{reason}\"}}\n\n").into_bytes()
        }));
        let error = StreamError {
            name: "AbortError".to_owned(),
            message: "socket hang up".to_owned(),
            stack: None,
        };
        let effects = live.on_read_error(&error, &mut event_hooks, &mut logger);
        assert_eq!(
            effects
                .iter()
                .filter(|effect| matches!(effect, PipeEffect::EmitTerminal))
                .count(),
            1
        );
        let terminal = live.take_terminal().expect("terminal configured");
        assert_eq!(
            String::from_utf8(terminal("socket hang up")).unwrap(),
            "data: {\"terminal\":\"socket hang up\"}\n\n"
        );
        assert!(live.take_terminal().is_none());
        // A second read error: no terminal, and the watchdog's once-guard holds even if one
        // were still configured.
        let effects = live.on_read_error(&error, &mut event_hooks, &mut logger);
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, PipeEffect::EmitTerminal))
        );
    }

    /// The disconnect path: watchdog debug, controller status line, then the close, and a
    /// second disconnect is a no-op.
    #[test]
    fn disconnect_closes_once_and_later_events_are_noops() {
        let clock = shared(1_000.0);
        let mut event_hooks = TestHooks::new(&clock);
        let mut logger = TestLogger::new();
        let log_rows = Rc::clone(&logger.rows);
        let mut live = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut event_hooks,
        )
        .unwrap();
        live.start(&mut event_hooks, &mut logger);
        live.set_terminal(Box::new(|reason| reason.as_bytes().to_vec()));
        let effects = live.on_disconnect("client closed", &mut event_hooks, &mut logger);
        assert!(effects
            .iter()
            .any(|effect| matches!(effect, PipeEffect::Debug(m) if m.contains("disconnect: client closed"))));
        assert!(effects.contains(&PipeEffect::EmitTerminal));
        assert!(effects.contains(&PipeEffect::CloseOutput));
        assert!(!live.controller.is_connected());
        assert!(
            log_rows
                .borrow()
                .iter()
                .any(|row| row.contains("disconnect=client closed"))
        );
        let terminal = live.take_terminal().expect("terminal still takeable");
        assert_eq!(terminal("client closed"), b"client closed".to_vec());
        // Everything after the close is a no-op.
        assert!(
            live.on_disconnect("again", &mut event_hooks, &mut logger)
                .is_empty()
        );
        assert!(live.take_terminal().is_none());
    }
}
