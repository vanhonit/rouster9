//! What the parts of one chat request share: its state, its place against the commit point and
//! the database access that respects it.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

use nr_executors::transport::BodyStream;
use serde_json::Value;

use crate::db::Database;

/// Where the request stands against the commit point (the first database write).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    /// No write yet: any failure proxies to the Node original.
    Pending,
    /// The eligibility gate refused the request: Node owns it, every later seam is inert.
    Deferred,
    /// The gate passed and the first write ran: Rust must answer, never proxy.
    Committed,
}

/// The pump context of `chatCore.js:549 sharedCtx`: what the streaming completion callback
/// (`buildOnStreamComplete`) and the F5 options need after the handoff.
pub(super) struct PumpCtx {
    pub(super) provider: Value,
    pub(super) model: Value,
    pub(super) connection_id: Value,
    pub(super) api_key: Value,
    pub(super) request_body: Value,
    pub(super) endpoint: Value,
    pub(super) started_at_ms: f64,
    /// `streamingHandler.js:130` `streamDetailId`: row (1)'s id, captured from the `DbUsage`
    /// seam after the core ran; the pump's row (2) updates the same row.
    pub(super) detail_id: Option<String>,
    /// What PXPipe did with the request; `None` when it is off.
    pub(super) pxpipe: Option<Value>,
    /// `chatCore.js:358` `pending`: the handle the pre-pump core started; the pump's
    /// `onTerminal: trackDone` (chatCore.js:563) finishes it at the stream's terminal.
    pub(super) pending_handle: Option<nr_db::repos::usage_repo::PendingHandle>,
    /// `chatCore.js:559-562`: `{source, target, toolNameMap, customToolNames}` of the streaming
    /// call, as the core's outcome carries them; `None` on the stubbed path. The pump picks
    /// `translate` iff `source !== target` (streamingHandler.js:38 `needsTranslation`).
    pub(super) stream_formats: Option<Value>,
    /// `chatCore.js:559-562` `credentials`: the credentials after chatCore's mutations, as the
    /// core's outcome carries them (`value.credentials`); the translate transform reads them.
    pub(super) credentials: Value,
    /// chat.js `userAgent`: `buildTransformStream` reads it.
    pub(super) user_agent: String,
    /// The dot of the conversation's console lines.
    pub(super) tag: &'static str,
}

/// The pump context plus the retained upstream body: one committed streaming request.
pub(super) struct PumpJob {
    pub(super) body: BodyStream,
    pub(super) abort: nr_executors::AbortController,
    pub(super) database: Arc<Database>,
    pub(super) ctx: PumpCtx,
}

/// `debugLog.js` prints only when `NODE_ENV !== "production"`; the launcher serves production.
pub(super) const STREAM_DEBUG_ENABLED: bool = false;

/// State shared by the live seams of one request.
pub(super) struct Live {
    pub(super) database: Arc<Database>,
    pub(super) url: String,
    pub(super) key_access: Option<nr_chat_seams::KeyAccessContext>,
    /// Set by the first seam whose database read failed before the commit point: the outcome
    /// is then discarded and Node answers.
    pub(super) failed: bool,
    pub(super) gate: GateEnv,
    pub(super) body: Value,
    pub(super) phase: Phase,
    /// The first internal failure after the commit point; the request then ends in a Rust 500.
    pub(super) fatal: Option<String>,
    /// The request's start (`chat.js` `requestStartTime`), captured at `run_handler` entry.
    pub(super) started_at_ms: f64,
    /// The retained upstream SSE body of a committed streaming call, handed to the axum
    /// layer through `RunOutcome::Stream`.
    pub(super) live_stream: Option<BodyStream>,
    /// The request abort controller of the retained body: the client's disconnect cuts it.
    pub(super) live_abort: Option<nr_executors::AbortController>,
    /// The successful streaming outcome the retained body belongs to.
    pub(super) live_response: Option<Value>,
    /// The `sharedCtx` captured at the live handoff, moved into the pump with the body.
    pub(super) live_ctx: Option<PumpCtx>,
    /// Why the gate refused; standalone answers it in its 501.
    pub(super) deferred: Option<String>,
}

/// What the gate reads from the process, captured once by `handle`.
#[derive(Clone)]
pub(super) struct GateEnv {
    pub(super) enabled: bool,
    pub(super) env_proxy: bool,
    pub(super) logins: bool,
    /// No Node behind this server.
    pub(super) alone: bool,
    pub(super) handle: tokio::runtime::Handle,
    pub(super) committed: Arc<AtomicBool>,
}

pub(super) type Shared = Rc<RefCell<Live>>;

pub(in crate::units) struct DbCall<'a>(pub(in crate::units) &'a Database);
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
pub(super) fn with_db<T>(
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

pub(super) fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |duration| duration.as_millis() as f64)
}
