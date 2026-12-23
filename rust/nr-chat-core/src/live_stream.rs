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
//! - The synchronous sink returns the `Hooks::set_timer` id for `PipeEffect::ArmTimer`
//!   (`None` for every other effect); the machine records it with `watchdog.timer_armed`
//!   BEFORE the transform runs, so a transform error clears the right deadline. The
//!   buffered wrappers ([`LiveStream::on_raw_chunk`], [`LiveStream::on_upstream_eof`])
//!   keep the legacy flow: their sink returns `None` and the caller reports the armed
//!   ids after executing the returned effects.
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
        let controller_start_time = hooks.now_ms();
        Self::new_with_start_time(
            options,
            provider,
            model,
            stall_timeout_ms,
            hooks,
            controller_start_time,
        )
    }

    /// `pipeWithDisconnect` with the controller's `startTime` taken from its caller's
    /// `chatCore.js:365` read (the core hands it out with the deferred placeholder): only
    /// `lastChunkAt` (:204) and `t0` (:206) are read here, in JS order.
    pub fn new_with_start_time(
        options: SseStreamOptions,
        provider: &str,
        model: &str,
        stall_timeout_ms: f64,
        hooks: &mut dyn Hooks,
        controller_start_time: f64,
    ) -> Result<Self, String> {
        let stream = SseStream::new(options)?;
        let watchdog = RawByteWatchdog::new(stall_timeout_ms, hooks.now_ms());
        let controller = StreamController::with_start_time(controller_start_time);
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
    /// The effects are returned AFTER the transform ran; `on_raw_chunk_with` fires the
    /// watchdog's effects through a sink BEFORE the transform (the upstream tap's order).
    /// The legacy buffered flow: the sink returns `None`, so the armed id is NOT recorded
    /// inside the call — the caller arms the returned `ArmTimer` and reports the id with
    /// `watchdog.timer_armed` after the call, exactly as before.
    pub fn on_raw_chunk(
        &mut self,
        bytes: &[u8],
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        let mut buffered = Vec::new();
        self.on_raw_chunk_with(bytes, io, out, hooks, logger, &mut |effect| {
            buffered.push(effect);
            None
        });
        buffered
    }

    /// `pipeWithDisconnect`'s upstream tap (streamHandler.js:238-254) is its own stage
    /// BEFORE the transform: `onActivity`, the chunk debug, `clearTimeout`/`setTimeout` all
    /// run, and only then does the chunk enter `transformStream`. `sink` receives exactly
    /// those tap effects first — it returns the timer id it armed for `ArmTimer` (`None`
    /// for every other effect) and the machine records it BEFORE the transform, so a
    /// transform error's `stream_error` clears the newly armed deadline instead of the
    /// stale one (the delayed acknowledgement leaked the new timer). What the
    /// transform/flush itself produced comes back to the caller.
    #[allow(clippy::too_many_arguments)]
    pub fn on_raw_chunk_with(
        &mut self,
        bytes: &[u8],
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
        sink: &mut dyn FnMut(PipeEffect) -> Option<u64>,
    ) -> Vec<PipeEffect> {
        if self.finished || self.closed {
            return Vec::new();
        }
        self.controller.fire_activity();
        let tap_effects = self.watchdog.raw_chunk_effects(bytes.len(), hooks.now_ms());
        for effect in tap_effects {
            if let Some(id) = sink(effect) {
                self.watchdog.timer_armed(id);
            }
        }
        let mut effects = Vec::new();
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
        let duration = hooks.now_ms() - self.watchdog.t0();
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

    /// Upstream EOF, the buffered wrapper of [`Self::on_upstream_eof_with`]: every effect
    /// is buffered and returned after the flush ran (the original public API; the F5
    /// parity tests assert its list). The sink returns `None` (the legacy flow: the
    /// caller arms any `ArmTimer` and reports the id after the call).
    pub fn on_upstream_eof(
        &mut self,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) -> Vec<PipeEffect> {
        let mut buffered = Vec::new();
        self.on_upstream_eof_with(io, out, hooks, logger, &mut |effect| {
            buffered.push(effect);
            None
        });
        buffered
    }

    /// `on_upstream_eof` with a synchronous sink, in the order one upstream close is
    /// observed (streamHandler.js:253 then :229): the tap's EOF debug and stall clear go
    /// through `sink` BEFORE the F5 flush (the upstream stage's `flush` runs before the
    /// transform's own, which finalizes usage and fires `onStreamComplete`), and the
    /// complete debug and clear go through `sink` BEFORE `controller.handle_complete`
    /// fires its `onFinish` (the wrapped `handleComplete` debugs, then clears, then calls
    /// the controller). The sink carries the [`Self::on_raw_chunk_with`] signature for
    /// consistency, but the EOF/complete taps never arm (`eof_effects` and
    /// `complete_effects` emit debug and clear rows only), so its `Some` arm is unused.
    /// What the flush itself produced is returned to the caller. A second EOF is a no-op.
    pub fn on_upstream_eof_with(
        &mut self,
        io: &mut SseIo<'_>,
        out: &mut Vec<String>,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
        sink: &mut dyn FnMut(PipeEffect) -> Option<u64>,
    ) -> Vec<PipeEffect> {
        if self.finished || self.closed {
            return Vec::new();
        }
        // The F5 flush reports through `SseIo`'s own dbg/usage seams; the logger stays
        // reserved for the F3 glue.
        let _ = logger;
        for effect in self
            .watchdog
            .eof_effects(hooks.now_ms() - self.watchdog.t0())
        {
            let _ = sink(effect);
        }
        self.stream.flush(io, out);
        let duration = hooks.now_ms() - self.watchdog.t0();
        for effect in self.watchdog.complete_effects(duration) {
            let _ = sink(effect);
        }
        self.controller.handle_complete(hooks);
        self.finished = true;
        Vec::new()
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
        let duration = hooks.now_ms() - self.watchdog.t0();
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
    use crate::seams::{RequestTrace, UsageStore};
    use serde_json::{Value, json};
    use std::cell::RefCell;
    use std::rc::Rc;

    /// The interleaved real-callback order the sink tests assert: sink dispatches, the
    /// transform's `appendConvertedChunk` rows, the flush's dbg and the F5 completion
    /// callbacks and the controller's onFinish all append here as they run.
    type EventLog = Shared<Vec<String>>;

    /// Records `RequestTrace` rows (the transform's `appendConvertedChunk`) into the
    /// shared event log.
    struct LogTrace {
        log: EventLog,
    }

    impl RequestTrace for LogTrace {
        fn record(&mut self, level: &str, args: Value) {
            self.log.borrow_mut().push(format!("io {level} {args}"));
        }
    }

    type Shared<T> = Rc<RefCell<T>>;

    fn shared<T>(value: T) -> Shared<T> {
        Rc::new(RefCell::new(value))
    }

    /// The id counter, armed ids and clears in one table shared through `Rc`, so the tap
    /// sink's `TestHooks` clone arms into the same table the machine's hooks read — the
    /// assertions survive the `&mut dyn` borrows.
    #[derive(Default)]
    struct TimerTable {
        next: u64,
        armed: Vec<(u64, f64)>,
        cleared: Vec<u64>,
    }

    /// Clock, timer and randomness seams shared through `Rc` so assertions survive the
    /// `&mut dyn` borrows.
    #[derive(Clone)]
    struct TestHooks {
        clock: Shared<f64>,
        table: Shared<TimerTable>,
    }

    impl TestHooks {
        fn new(clock: &Shared<f64>) -> Self {
            Self {
                clock: Rc::clone(clock),
                // Ids start at 1 (0 stays "no timer yet" in the watchdog).
                table: shared(TimerTable {
                    next: 1,
                    armed: Vec::new(),
                    cleared: Vec::new(),
                }),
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
            let mut table = self.table.borrow_mut();
            let id = table.next;
            table.next += 1;
            table.armed.push((id, delay_ms));
            id
        }
        fn clear_timer(&mut self, id: u64) {
            self.table.borrow_mut().cleared.push(id);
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

    /// (5) `on_raw_chunk_with` fires the tap effects through the sink BEFORE the transform:
    /// the sink rows land while the stream has emitted nothing yet, then the transform's
    /// `appendConvertedChunk` row follows, and the second chunk clears the armed deadline
    /// before re-arming it. The sink hands the armed id back for `ArmTimer` (the adapter's
    /// `set_timer` id), and the machine records it itself — no acknowledgement after the
    /// call. The buffered `on_raw_chunk` returns the same list as before.
    #[test]
    fn chunk_tap_sink_fires_before_the_transform() {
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
        let log: EventLog = shared(Vec::new());
        let chunk = br#"data: {"choices":[{"delta":{"content":"he"}}]}"#.to_vec();
        let mut out: Vec<String> = Vec::new();
        {
            let mut usage = TestUsage::new();
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let mut req_logger = LogTrace {
                log: Rc::clone(&log),
            };
            let sink_log = Rc::clone(&log);
            let mut sink = move |effect: PipeEffect| {
                sink_log.borrow_mut().push(format!("sink {effect:?}"));
                // The adapter's armed id handed back for ArmTimer; the machine records it
                // itself, before the transform.
                matches!(effect, PipeEffect::ArmTimer { .. }).then_some(11)
            };
            let mut io = SseIo {
                hooks: &mut io_hooks,
                usage: &mut usage,
                req_logger: Some(&mut req_logger),
                dbg: &mut dbg,
                on_stream_complete: None,
                on_terminal: None,
                time_string: &mut time,
            };
            // The first chunk: the whole complete SSE event transforms inside this call,
            // yet every sink row must land before the transform's own row, and the armed
            // id is recorded inside the call.
            let machine = live.on_raw_chunk_with(
                &chunk,
                &mut io,
                &mut out,
                &mut event_hooks,
                &mut logger,
                &mut sink,
            );
            assert!(machine.is_empty());
            // The second chunk: the recorded id is cleared before the re-arm.
            let machine = live.on_raw_chunk_with(
                &chunk,
                &mut io,
                &mut out,
                &mut event_hooks,
                &mut logger,
                &mut sink,
            );
            assert!(machine.is_empty());
        }
        let rows = log.borrow();
        let find = |needle: &str| {
            rows.iter()
                .position(|row| row.starts_with(needle))
                .unwrap_or_else(|| panic!("no row {needle} in {rows:?}"))
        };
        let activity = find("sink Activity");
        let chunk1 = find("sink Debug(\"chunk #1");
        // Generation arithmetic: start arms gen 1, the chunk's silent clear bumps to 2 and
        // its arm is gen 3; the second chunk's clear (ClearTimer(11)) bumps to 4 and its
        // arm is gen 5.
        let arm_chunk1 = find("sink ArmTimer { generation: 3");
        let clear11 = find("sink ClearTimer(11)");
        let chunk2 = find("sink Debug(\"chunk #2");
        let arm_chunk2 = find("sink ArmTimer { generation: 5");
        // Tap effects precede the transform's own row, and the second chunk's clear sits
        // between its debug and its re-arm.
        assert!(activity < chunk1 && chunk1 < arm_chunk1);
        assert!(arm_chunk1 < chunk2 && chunk2 < clear11 && clear11 < arm_chunk2);
        // Each chunk's tap round precedes that chunk's own `appendProviderChunk` row.
        let emitted_first = rows
            .iter()
            .position(|row| row.starts_with("io "))
            .expect("the transform emitted rows");
        let emitted_last = rows
            .iter()
            .rposition(|row| row.starts_with("io "))
            .expect("the transform emitted rows");
        assert!(emitted_first > arm_chunk1, "{rows:?}");
        assert!(emitted_last > arm_chunk2, "{rows:?}");
        // The sink ran while the transform had emitted nothing: both sink rounds precede
        // the only `appendProviderChunk` rows.
        assert_eq!(rows.iter().filter(|row| row.starts_with("io ")).count(), 2);
        // The buffered wrapper keeps its list (the F5-parity shape).
        let mut buffered_hooks = TestHooks::new(&clock);
        let mut buffered_logger = TestLogger::new();
        let mut buffered = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut buffered_hooks,
        )
        .unwrap();
        buffered.start(&mut buffered_hooks, &mut buffered_logger);
        let mut buffered_out: Vec<String> = Vec::new();
        {
            let mut usage = TestUsage::new();
            let mut buffered_io_hooks = TestHooks::new(&clock);
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let mut io = SseIo {
                hooks: &mut buffered_io_hooks,
                usage: &mut usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: None,
                on_terminal: None,
                time_string: &mut time,
            };
            let effects = buffered.on_raw_chunk(
                &chunk,
                &mut io,
                &mut buffered_out,
                &mut buffered_hooks,
                &mut buffered_logger,
            );
            assert_eq!(effects.len(), 3);
            assert_eq!(effects[0], PipeEffect::Activity);
            assert!(matches!(effects[1], PipeEffect::Debug(ref m) if m.starts_with("chunk #1")));
            assert_eq!(
                effects[2],
                PipeEffect::ArmTimer {
                    generation: 3,
                    delay_ms: 10_000
                }
            );
        }
    }

    /// (6) The EOF sink in real callback order, recorded in one shared log: the EOF debug
    /// and stall clear fire through the sink BEFORE the F5 flush's dbg/terminal rows and
    /// its `onStreamComplete`, and the complete debug fires through the sink BEFORE the
    /// controller's `onFinish`. The buffered wrapper returns the same list as before.
    #[test]
    fn eof_sink_fires_before_flush_and_complete_before_onfinish() {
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
        let log: EventLog = shared(Vec::new());
        {
            let finish_log = Rc::clone(&log);
            live.controller.set_callbacks(
                Some(Box::new(move || {
                    finish_log.borrow_mut().push("on_finish".to_owned());
                })),
                None,
            );
        }
        let chunk = br#"data: {"choices":[{"delta":{"content":"he"}}]}"#.to_vec();
        let mut out: Vec<String> = Vec::new();
        {
            let mut usage = TestUsage::new();
            let dbg_log = Rc::clone(&log);
            let mut dbg = move |tag: &str, msg: &str| {
                dbg_log.borrow_mut().push(format!("io dbg {tag} {msg}"));
            };
            let complete_log = Rc::clone(&log);
            let mut on_complete = move |_: Value, _: Value, _: Value| {
                complete_log
                    .borrow_mut()
                    .push("on_stream_complete".to_owned());
            };
            let terminal_log = Rc::clone(&log);
            let mut on_terminal = move || {
                terminal_log.borrow_mut().push("on_terminal".to_owned());
            };
            let mut time = || "00:00:00".to_owned();
            let mut req_logger = LogTrace {
                log: Rc::clone(&log),
            };
            // One chunk through a recording sink whose ArmTimer hands the armed id back
            // (the machine records it), then the EOF through the same sink.
            {
                let sink_log = Rc::clone(&log);
                let mut sink = move |effect: PipeEffect| {
                    sink_log.borrow_mut().push(format!("sink {effect:?}"));
                    matches!(effect, PipeEffect::ArmTimer { .. }).then_some(11)
                };
                let mut io = SseIo {
                    hooks: &mut io_hooks,
                    usage: &mut usage,
                    req_logger: Some(&mut req_logger),
                    dbg: &mut dbg,
                    on_stream_complete: Some(&mut on_complete),
                    on_terminal: Some(&mut on_terminal),
                    time_string: &mut time,
                };
                let machine = live.on_raw_chunk_with(
                    &chunk,
                    &mut io,
                    &mut out,
                    &mut event_hooks,
                    &mut logger,
                    &mut sink,
                );
                assert!(machine.is_empty());
            }
            let machine;
            {
                let sink_log = Rc::clone(&log);
                let mut sink = move |effect: PipeEffect| {
                    sink_log.borrow_mut().push(format!("sink {effect:?}"));
                    None
                };
                let mut io = SseIo {
                    hooks: &mut io_hooks,
                    usage: &mut usage,
                    req_logger: Some(&mut req_logger),
                    dbg: &mut dbg,
                    on_stream_complete: Some(&mut on_complete),
                    on_terminal: Some(&mut on_terminal),
                    time_string: &mut time,
                };
                machine = live.on_upstream_eof_with(
                    &mut io,
                    &mut out,
                    &mut event_hooks,
                    &mut logger,
                    &mut sink,
                );
            }
            assert!(machine.is_empty());
        }
        let rows = log.borrow();
        let find = |needle: &str| {
            rows.iter()
                .position(|row| row.starts_with(needle))
                .unwrap_or_else(|| panic!("no row {needle} in {rows:?}"))
        };
        let eof_dbg = find("sink Debug(\"upstream EOF");
        let clear = find("sink ClearTimer(11)");
        let flush_dbg = find("io dbg SSE flush");
        let done_row = find("io appendConvertedChunk");
        let terminal = find("on_terminal");
        let complete_cb = find("on_stream_complete");
        let complete_dbg = find("sink Debug(\"complete");
        let finish = find("on_finish");
        // streamHandler.js:253 (tap flush debug + clearStall) runs before the transform's
        // own flush (:474-589 dbg, converted tail, finalize's terminal and
        // onStreamComplete), and the wrapped handleComplete's debug (:229) runs before
        // the controller's onFinish (:62) — the real callback order, not a trace.
        assert!(eof_dbg < clear);
        assert!(clear < flush_dbg);
        assert!(flush_dbg < done_row);
        assert!(done_row < terminal);
        assert!(terminal < complete_cb);
        assert!(complete_cb < complete_dbg);
        assert!(complete_dbg < finish);
        // The buffered wrapper keeps its list: EOF debug, the armed deadline's clear, the
        // complete debug (the complete clear finds no timer left and emits nothing).
        let mut event_hooks2 = TestHooks::new(&clock);
        let mut io_hooks2 = TestHooks::new(&clock);
        let mut logger2 = TestLogger::new();
        let mut live2 = LiveStream::new(
            openai_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut event_hooks2,
        )
        .unwrap();
        live2.start(&mut event_hooks2, &mut logger2);
        let chunk = chunk.clone();
        let mut out2: Vec<String> = Vec::new();
        let mut usage2 = TestUsage::new();
        let mut dbg2 = |_: &str, _: &str| {};
        let mut time2 = || "00:00:00".to_owned();
        let mut io2 = SseIo {
            hooks: &mut io_hooks2,
            usage: &mut usage2,
            req_logger: None,
            dbg: &mut dbg2,
            on_stream_complete: None,
            on_terminal: None,
            time_string: &mut time2,
        };
        live2.on_raw_chunk(&chunk, &mut io2, &mut out2, &mut event_hooks2, &mut logger2);
        // The buffered flow keeps the legacy acknowledgement: the caller executes the
        // returned effects and reports the armed id after the call.
        live2.watchdog.timer_armed(11);
        let effects = live2.on_upstream_eof(&mut io2, &mut out2, &mut event_hooks2, &mut logger2);
        assert_eq!(effects.len(), 3);
        assert!(matches!(effects[0], PipeEffect::Debug(ref m) if m.starts_with("upstream EOF")));
        assert_eq!(effects[1], PipeEffect::ClearTimer(11));
        assert!(matches!(effects[2], PipeEffect::Debug(ref m) if m.starts_with("complete")));
    }

    /// A translate-mode OpenAI→OpenAI stream: the `translate_line` path, where a malformed
    /// JSON value can produce a genuine transform error (unlike the passthrough path,
    /// whose per-line throw is swallowed).
    fn translate_options() -> SseStreamOptions {
        SseStreamOptions::translate(
            json!("openai"),
            json!("openai"),
            json!("openai"),
            json!({"$map": []}),
            json!("gpt-test"),
            json!("conn-1"),
            json!({"model": "gpt-test", "messages": []}),
            json!("sk-test"),
            // `customToolNames` is a plain array here; `SseStream::new` stores it as `$set`.
            json!([]),
            json!(null),
            false,
        )
    }

    /// (7) The transform error after the sink armed the chunk's deadline: the machine
    /// records the sink's id BEFORE the transform, so `stream_error`'s clear carries the
    /// NEWLY armed id and no watchdog timer survives. The legacy delayed acknowledgement
    /// leaked the new timer — the error's clear named the stale id, leaving the fresh
    /// deadline active on a stream that already ended in an error.
    #[test]
    fn transform_error_clears_the_newly_armed_timer() {
        let clock = shared(1_000.0);
        let mut event_hooks = TestHooks::new(&clock);
        // The tap sink's clone shares the timer table: its `set_timer` ids are real.
        let mut sink_hooks = event_hooks.clone();
        let mut io_hooks = TestHooks::new(&clock);
        let mut logger = TestLogger::new();
        let mut live = LiveStream::new(
            translate_options(),
            "openai",
            "gpt-test",
            10_000.0,
            &mut event_hooks,
        )
        .unwrap();
        // The adapter executes the start effects: the pipe-start stall deadline (id 1).
        let start_effects = live.start(&mut event_hooks, &mut logger);
        assert!(matches!(
            start_effects[0],
            PipeEffect::ArmTimer { generation: 1, .. }
        ));
        sink_hooks.set_timer(10_000.0);
        live.watchdog.timer_armed(1);
        let log: EventLog = shared(Vec::new());
        let armed: Shared<Vec<u64>> = shared(Vec::new());
        // A genuine transform error: `parts` is not iterable (`iterate` in sse_stream.rs).
        let mut chunk = br#"data: {"candidates":[{"content":{"parts":42}}]}"#.to_vec();
        chunk.extend_from_slice(b"\n\n");
        let mut out: Vec<String> = Vec::new();
        let effects;
        {
            let mut usage = TestUsage::new();
            let mut dbg = |_: &str, _: &str| {};
            let mut time = || "00:00:00".to_owned();
            let sink_log = Rc::clone(&log);
            let armed_log = Rc::clone(&armed);
            let mut sink_hooks = sink_hooks.clone();
            let mut sink = move |effect: PipeEffect| {
                sink_log.borrow_mut().push(format!("sink {effect:?}"));
                match effect {
                    // The sink arms like the adapter and hands the id back; the machine
                    // records it before the transform runs.
                    PipeEffect::ArmTimer { delay_ms, .. } => {
                        let id = sink_hooks.set_timer(delay_ms as f64);
                        armed_log.borrow_mut().push(id);
                        Some(id)
                    }
                    PipeEffect::ClearTimer(id) => {
                        sink_hooks.clear_timer(id);
                        None
                    }
                    _ => None,
                }
            };
            let mut io = SseIo {
                hooks: &mut io_hooks,
                usage: &mut usage,
                req_logger: None,
                dbg: &mut dbg,
                on_stream_complete: None,
                on_terminal: None,
                time_string: &mut time,
            };
            effects = live.on_raw_chunk_with(
                &chunk,
                &mut io,
                &mut out,
                &mut event_hooks,
                &mut logger,
                &mut sink,
            );
        }
        // The sink armed exactly one chunk timer (id 2, after the pipe-start id 1) and
        // the machine recorded it inside the call: the error's clear names the NEW id.
        assert_eq!(armed.borrow().as_slice(), &[2]);
        assert_eq!(effects.len(), 2);
        assert!(
            matches!(&effects[0], PipeEffect::Debug(m)
                if m.contains("error: TypeError: object is not iterable")),
            "{effects:?}"
        );
        assert_eq!(effects[1], PipeEffect::ClearTimer(2));
        // Executing the machine's effects like the adapter: every armed deadline
        // (pipe-start 1 and the chunk's 2) is cleared, none left active.
        for effect in &effects {
            if let PipeEffect::ClearTimer(id) = effect {
                sink_hooks.clear_timer(*id);
            }
        }
        {
            let table = sink_hooks.table.borrow();
            assert_eq!(
                table.armed.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
                vec![1, 2]
            );
            assert_eq!(table.cleared, vec![1, 2]);
        }
        // The watchdog is spent: the armed timer firing (right generation) stays quiet,
        // and the controller heard the error.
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
                live.on_timer(2, 3, &mut io, &mut out, &mut event_hooks, &mut logger)
                    .is_empty()
            );
        }
        assert!(!live.controller.is_connected());
        // The error status line went through the logger, and the tap rows all preceded
        // the machine-returned error debug (which the sink never saw).
        {
            let rows = log.borrow();
            assert_eq!(rows[0], "sink Activity");
            assert!(rows.iter().any(|row| row.contains("ClearTimer(1)")));
            assert!(rows.iter().any(|row| row.contains("sink ArmTimer")));
            assert!(!rows.iter().any(|row| row.contains("error:")));
            assert!(
                logger
                    .rows
                    .borrow()
                    .iter()
                    .any(|row| row.contains("TypeError: object is not iterable")),
                "{:?}",
                logger.rows.borrow()
            );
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
