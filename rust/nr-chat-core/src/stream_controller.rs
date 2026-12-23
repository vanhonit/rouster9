//! Source-faithful controller and raw-byte stall watchdog from
//! `open-sse/utils/streamHandler.js:18-88,195-248`.
use crate::seams::{Hooks, Logger};
use nr_executors::AbortController;

const DISCONNECT_ABORT_DELAY_MS: f64 = 500.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamError {
    pub name: String,
    pub message: String,
    pub stack: Option<String>,
}

/// Callback effects are explicit so callers can preserve JS effect ordering.
pub struct StreamController {
    abort: AbortController,
    start_time: f64,
    disconnected: bool,
    abort_timer: Option<u64>,
    /// `onFinish` of `createStreamController` (`streamHandler.js:34`): chatCore passes
    /// `trackDone` (`chatCore.js:367`). Fired by `handleDisconnect` (:44), `handleComplete`
    /// (:62) and `handleError` (:74), each right after the `disconnected` flag is set.
    on_finish: Option<Box<dyn FnMut()>>,
    /// `onActivity` of the controller (`streamHandler.js:35`): chatCore passes
    /// `pending?.touch` (`chatCore.js:368`). The pipe's raw-byte tap fires it through
    /// [`PipeEffect::Activity`], which the adapter maps to [`StreamController::fire_activity`].
    on_activity: Option<Box<dyn FnMut()>>,
}

impl StreamController {
    pub fn new(hooks: &mut dyn Hooks) -> Self {
        Self::with_start_time(hooks.now_ms())
    }

    /// `createStreamController` from a `startTime` its caller already read at the JS
    /// position (`chatCore.js:365`, before the executor and `pending?.touch()`): a live
    /// pump built after the core call must not start its `dur=` clock late.
    pub fn with_start_time(start_time: f64) -> Self {
        Self {
            abort: AbortController::new(),
            start_time,
            disconnected: false,
            abort_timer: None,
            on_finish: None,
            on_activity: None,
        }
    }

    /// Sets the `onFinish`/`onActivity` pair (`chatCore.js:367-368` passes them at creation).
    pub fn set_callbacks(
        &mut self,
        on_finish: Option<Box<dyn FnMut()>>,
        on_activity: Option<Box<dyn FnMut()>>,
    ) {
        self.on_finish = on_finish;
        self.on_activity = on_activity;
    }

    /// Runs `onActivity` once set (`streamHandler.js:240` calls it on every raw chunk).
    pub fn fire_activity(&mut self) {
        if let Some(on_activity) = self.on_activity.as_mut() {
            on_activity();
        }
    }

    /// Runs `onFinish` once set.
    fn fire_finish(&mut self) {
        if let Some(on_finish) = self.on_finish.as_mut() {
            on_finish();
        }
    }

    pub fn signal(&self) -> nr_executors::AbortSignal {
        self.abort.signal()
    }

    pub fn start_time(&self) -> f64 {
        self.start_time
    }

    pub fn is_connected(&self) -> bool {
        !self.disconnected
    }

    pub fn abort(&self) {
        self.abort.abort_default();
    }

    pub fn handle_disconnect(
        &mut self,
        reason: &str,
        provider: &str,
        model: &str,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
        on_disconnect: &mut dyn FnMut(&str, f64),
    ) {
        if self.disconnected {
            return;
        }
        self.disconnected = true;
        // streamHandler.js:44.
        self.fire_finish();
        let debug_duration = hooks.now_ms() - self.start_time;
        logger.debug(
            "CTRL",
            &format!("{provider}/{model} | disconnect={reason} | dur={debug_duration}ms"),
        );
        let timer = hooks.set_timer(DISCONNECT_ABORT_DELAY_MS);
        self.abort_timer = Some(timer);
        let duration = hooks.now_ms() - self.start_time;
        on_disconnect(reason, duration);
    }

    pub fn fire_disconnect_abort(&mut self) {
        self.abort.abort_default();
    }

    pub fn handle_complete(&mut self, hooks: &mut dyn Hooks) {
        if self.disconnected {
            return;
        }
        self.disconnected = true;
        // streamHandler.js:62.
        self.fire_finish();
        if let Some(timer) = self.abort_timer.take() {
            hooks.clear_timer(timer);
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Explicit injected controller effects and request identity"
    )]
    pub fn handle_error(
        &mut self,
        error: &StreamError,
        provider: &str,
        model: &str,
        req_tag: &str,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
        on_error: &mut dyn FnMut(&StreamError),
    ) {
        if self.disconnected {
            return;
        }
        self.disconnected = true;
        // streamHandler.js:74.
        self.fire_finish();
        if let Some(timer) = self.abort_timer.take() {
            hooks.clear_timer(timer);
        }
        if error.name == "AbortError" {
            self.log_stream(
                "⚡", "ABORTED", false, provider, model, req_tag, hooks, logger,
            );
            return;
        }
        let detail = match &error.stack {
            Some(stack) if !stack.is_empty() => format!("ERROR: {}\n    {stack}", error.message),
            _ => format!("ERROR: {}", error.message),
        };
        self.log_stream("✗", &detail, true, provider, model, req_tag, hooks, logger);
        on_error(error);
    }

    #[expect(clippy::too_many_arguments, reason = "Explicit logger and clock seams")]
    fn log_stream(
        &self,
        symbol: &str,
        status: &str,
        is_error: bool,
        provider: &str,
        model: &str,
        req_tag: &str,
        hooks: &mut dyn Hooks,
        logger: &mut dyn Logger,
    ) {
        let duration = hooks.now_ms() - self.start_time;
        let text = format!("{status} · {provider}/{model} · {duration}ms");
        if is_error {
            logger.error_line(req_tag, symbol, &text);
        } else {
            logger.line(req_tag, symbol, &text);
        }
    }
}

/// Effects requested from the async pipe adapter, in source-observed order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PipeEffect {
    Debug(String),
    /// `streamController.onActivity?.()` of the raw-chunk tap (`streamHandler.js:240`);
    /// the adapter maps it to [`StreamController::fire_activity`].
    Activity,
    ArmTimer {
        generation: u64,
        delay_ms: u64,
    },
    ClearTimer(u64),
    HandleError,
    Abort,
    CancelReader,
    AbortWriter,
    CloseOutput,
    ErrorOutput,
    EmitTerminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadErrorKind {
    ControllerClosed,
    NetworkClose,
    Ordinary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadErrorDecision {
    pub kind: ReadErrorKind,
    pub handle_controller_error: bool,
    pub close_output: bool,
    pub emit_terminal: bool,
}

/// Tracks raw upstream bytes only; transformed output never resets this deadline.
pub struct RawByteWatchdog {
    timeout_ms: f64,
    timer: Option<u64>,
    generation: u64,
    chunks: u64,
    bytes: u64,
    /// streamHandler.js:204 `let lastChunkAt = Date.now()` — the pipe's OWN read, before `t0`.
    last_chunk_at: f64,
    /// streamHandler.js:206 `const t0 = Date.now()` — the base of every `dur=` the pipe logs
    /// (`:229-231,:253`), NOT the controller's earlier `startTime` (`:20`).
    t0: f64,
    active: bool,
    terminal_emitted: bool,
    abort_message: String,
}

impl RawByteWatchdog {
    /// `now_ms` is the `:204` `lastChunkAt` read.
    pub fn new(timeout_ms: f64, now_ms: f64) -> Self {
        Self {
            timeout_ms,
            timer: None,
            generation: 0,
            chunks: 0,
            bytes: 0,
            last_chunk_at: now_ms,
            t0: now_ms,
            active: true,
            terminal_emitted: false,
            abort_message: "upstream connection lost".into(),
        }
    }

    /// The pipe's `t0` (`:206`), set by `start_effects`.
    pub fn t0(&self) -> f64 {
        self.t0
    }

    /// `now_ms` is the `:206` `t0` read; `lastChunkAt` keeps its own (`:204`) value so the
    /// first chunk's `gap` counts the reads between the two, as the JS pipe does.
    pub fn start_effects(&mut self, now_ms: f64) -> Vec<PipeEffect> {
        self.active = true;
        self.t0 = now_ms;
        self.terminal_emitted = false;
        self.abort_message = "upstream connection lost".into();
        self.generation += 1;
        vec![
            PipeEffect::ArmTimer {
                generation: self.generation,
                delay_ms: self.timeout_ms.max(0.0) as u64,
            },
            PipeEffect::Debug(format!("pipe start | stallTimeout={}ms", self.timeout_ms)),
        ]
    }

    pub fn abort_message(&self) -> &str {
        &self.abort_message
    }

    pub fn stats(&self) -> (u64, u64, f64) {
        (self.chunks, self.bytes, self.last_chunk_at)
    }

    pub fn terminal_once(&mut self) -> bool {
        if self.terminal_emitted {
            false
        } else {
            self.terminal_emitted = true;
            true
        }
    }

    pub fn eof_effects(&mut self, duration_ms: f64) -> Vec<PipeEffect> {
        self.active = false;
        let mut effects = vec![PipeEffect::Debug(format!(
            "upstream EOF | chunks={} | bytes={} | dur={duration_ms}ms",
            self.chunks, self.bytes
        ))];
        effects.extend(self.clear_effects());
        effects
    }

    pub fn disconnect_effects(&mut self, reason: &str, duration_ms: f64) -> Vec<PipeEffect> {
        let mut effects = vec![PipeEffect::Debug(format!(
            "disconnect: {reason} | chunks={} | bytes={} | dur={duration_ms}ms",
            self.chunks, self.bytes
        ))];
        self.active = false;
        effects.extend(self.clear_effects());
        effects
    }

    pub fn error_effects(&mut self, message: &str, duration_ms: f64) -> Vec<PipeEffect> {
        let mut effects = vec![PipeEffect::Debug(format!(
            "error: {message} | chunks={} | bytes={} | dur={duration_ms}ms",
            self.chunks, self.bytes
        ))];
        self.active = false;
        effects.extend(self.clear_effects());
        effects
    }

    pub fn raw_chunk_effects(&mut self, byte_len: usize, now_ms: f64) -> Vec<PipeEffect> {
        if !self.active {
            return Vec::new();
        }
        // streamHandler.js:240: the tap's first statement fires `onActivity` (chatCore.js:368
        // wires `pending?.touch`), before the chunk counters and the debug line below.
        let mut effects = vec![PipeEffect::Activity];
        self.chunks += 1;
        self.bytes += byte_len as u64;
        let gap = now_ms - self.last_chunk_at;
        self.last_chunk_at = now_ms;
        if self.chunks <= 5 || self.chunks.is_multiple_of(20) || gap > 5000.0 {
            effects.push(PipeEffect::Debug(format!(
                "chunk #{} | size={}B | gap={}ms | total={}B",
                self.chunks, byte_len, gap, self.bytes
            )));
        }
        effects.extend(self.clear_effects());
        self.generation += 1;
        effects.push(PipeEffect::ArmTimer {
            generation: self.generation,
            delay_ms: self.timeout_ms.max(0.0) as u64,
        });
        effects
    }

    /// Stall stack text is supplied by the JS boundary; it is platform-specific.
    pub fn timeout_effects(&mut self, generation: u64, now_ms: f64) -> Vec<PipeEffect> {
        if !self.active || generation != self.generation {
            return Vec::new();
        }
        self.active = false;
        self.timer = None;
        self.abort_message = "stream stall timeout".into();
        vec![
            PipeEffect::Debug(format!(
                "STALL TIMEOUT {}ms | chunks={} | bytes={} | sinceLast={}ms",
                self.timeout_ms,
                self.chunks,
                self.bytes,
                now_ms - self.last_chunk_at
            )),
            PipeEffect::HandleError,
            PipeEffect::Abort,
        ]
    }

    pub fn read_error_decision(
        &mut self,
        controller_connected: bool,
        name: &str,
        message: &str,
        code: &str,
        terminal_available: bool,
    ) -> (ReadErrorDecision, Vec<PipeEffect>) {
        let controller_closed =
            message.contains("already closed") || message.contains("Invalid state");
        let network_close = name == "AbortError"
            || message.contains("aborted")
            || message.contains("socket hang up")
            || message.contains("ECONNRESET")
            || message.contains("ETIMEDOUT")
            || message.contains("EPIPE")
            || matches!(
                code,
                "ECONNRESET" | "ETIMEDOUT" | "EPIPE" | "UND_ERR_SOCKET"
            );
        let graceful = !controller_connected || network_close || terminal_available;
        let decision = ReadErrorDecision {
            kind: if controller_closed {
                ReadErrorKind::ControllerClosed
            } else if network_close {
                ReadErrorKind::NetworkClose
            } else {
                ReadErrorKind::Ordinary
            },
            handle_controller_error: !controller_closed,
            close_output: graceful,
            emit_terminal: graceful && terminal_available && self.terminal_once(),
        };
        let mut effects = Vec::new();
        if !controller_closed {
            effects.push(PipeEffect::HandleError);
        }
        effects.push(PipeEffect::CancelReader);
        effects.push(PipeEffect::AbortWriter);
        if decision.emit_terminal {
            effects.push(PipeEffect::EmitTerminal);
        }
        effects.push(if graceful {
            PipeEffect::CloseOutput
        } else {
            PipeEffect::ErrorOutput
        });
        (decision, effects)
    }

    fn clear_effects(&mut self) -> Vec<PipeEffect> {
        self.generation += 1;
        self.timer
            .take()
            .map(PipeEffect::ClearTimer)
            .into_iter()
            .collect()
    }

    pub fn timer_armed(&mut self, id: u64) {
        self.timer = Some(id);
    }

    pub fn timer_cleared(&mut self) {
        self.timer = None;
    }

    pub fn complete_effects(&mut self, duration_ms: f64) -> Vec<PipeEffect> {
        self.active = false;
        let mut effects = vec![PipeEffect::Debug(format!(
            "complete | chunks={} | bytes={} | dur={duration_ms}ms",
            self.chunks, self.bytes
        ))];
        effects.extend(self.clear_effects());
        effects
    }

    pub fn timer_generation(&self) -> u64 {
        self.generation
    }

    /// A pull after disconnect closes without reading upstream again.
    pub fn disconnected_terminal_effects(&mut self, terminal_available: bool) -> Vec<PipeEffect> {
        let mut effects = Vec::new();
        if terminal_available && self.terminal_once() {
            effects.push(PipeEffect::EmitTerminal);
        }
        effects.push(PipeEffect::CloseOutput);
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_chunk_invalidates_old_deadline_and_eof_clears_new_one() {
        let mut pipe = RawByteWatchdog::new(10.0, 0.0);
        pipe.start_effects(0.0);
        let old = pipe.timer_generation();
        pipe.timer_armed(1);
        let effects = pipe.raw_chunk_effects(3, 8.0);
        assert_eq!(effects[0], PipeEffect::Activity);
        assert!(matches!(effects[1], PipeEffect::Debug(_)));
        assert_eq!(effects[2], PipeEffect::ClearTimer(1));
        assert!(matches!(effects[3], PipeEffect::ArmTimer { .. }));
        assert!(pipe.timeout_effects(old, 10.0).is_empty());
        let current = pipe.timer_generation();
        pipe.timer_armed(2);
        assert_eq!(pipe.eof_effects(12.0)[1], PipeEffect::ClearTimer(2));
        assert!(pipe.timeout_effects(current, 18.0).is_empty());
    }

    #[test]
    fn terminal_is_emitted_once_and_only_if_available() {
        let mut pipe = RawByteWatchdog::new(10.0, 0.0);
        assert_eq!(
            pipe.disconnected_terminal_effects(false),
            vec![PipeEffect::CloseOutput]
        );
        assert_eq!(
            pipe.disconnected_terminal_effects(true),
            vec![PipeEffect::EmitTerminal, PipeEffect::CloseOutput]
        );
        assert_eq!(
            pipe.disconnected_terminal_effects(true),
            vec![PipeEffect::CloseOutput]
        );
    }

    #[test]
    fn read_error_policy_preserves_ordinary_errors_and_closes_network_errors() {
        let mut pipe = RawByteWatchdog::new(10.0, 0.0);
        let (ordinary, effects) = pipe.read_error_decision(true, "Error", "boom", "", false);
        assert!(!ordinary.close_output);
        assert_eq!(effects.last(), Some(&PipeEffect::ErrorOutput));
        let (network, effects) =
            pipe.read_error_decision(true, "Error", "socket hang up", "", true);
        assert!(network.close_output && network.emit_terminal);
        assert_eq!(effects.last(), Some(&PipeEffect::CloseOutput));
        let (closed, _) = pipe.read_error_decision(false, "Error", "Invalid state", "", true);
        assert!(!closed.handle_controller_error && !closed.emit_terminal);
    }
}
