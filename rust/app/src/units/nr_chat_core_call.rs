//! Calls the chat core for one account and hands a live upstream stream on.

use std::rc::Rc;
use std::sync::Arc;

use serde_json::{Value, json};

use super::super::nr_console_log as console;
use super::super::nr_savers::LiveSavers;
use super::nr_chat_adapters::LiveCallbacks;
use super::nr_chat_live::{
    DbUsage, LiveCoreHooks, LiveExecutor, LiveTrace, NoBypass, NoRefresh, NoSink, StdoutLogger,
};
use super::nr_chat_state::{Phase, PumpCtx, Shared};

/// `sessionSeed` (chatCore.js:69-76): the client's session, else the account.
fn conversation_tag(call: &Value, provider: &str) -> &'static str {
    let (request, account) = (&call["clientRawRequest"], &call["connectionId"]);
    let session = nr_xlate_shared::utils_session_manager::conversation_session(
        &request["headers"],
        &call["body"],
        account,
        provider,
    );
    let account = account.as_str().unwrap_or_default();
    console::tag_for_session(session.as_deref().unwrap_or(account))
}

pub(super) struct Core(pub(super) Shared);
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
        // `chatCore.js:549 sharedCtx`: the fields the streaming completion callback and the F5
        // options read after the handoff. Captured before `args` moves into the core.
        let mut ctx = PumpCtx {
            provider: json!(provider),
            model: info.get("model").cloned().unwrap_or(Value::Null),
            connection_id: args
                .get("connectionId")
                .cloned()
                .unwrap_or_else(nr_jsw::undefined),
            // chat.js:89: the client's gateway key. `credentials.apiKey` is the upstream
            // provider's secret and must never reach usage rows. An empty key is keyless
            // (requestDetail.js:146 `apiKey || undefined`).
            api_key: args
                .get("apiKey")
                .filter(|key| nr_jsw::truthy(key))
                .cloned()
                .unwrap_or(Value::Null),
            request_body: args.get("body").cloned().unwrap_or(Value::Null),
            endpoint: args
                .get("clientRawRequest")
                .and_then(|request| request.get("endpoint"))
                .cloned()
                .unwrap_or(Value::Null),
            started_at_ms: self.0.borrow().started_at_ms,
            detail_id: None,
            pxpipe: None,
            pending_handle: None,
            stream_formats: None,
            credentials: Value::Null,
            user_agent: args["clientRawRequest"]["headers"]["user-agent"]
                .as_str()
                .unwrap_or("")
                .to_owned(),
            tag: conversation_tag(&args, provider),
        };
        let mut logger = StdoutLogger { tag: ctx.tag };
        // chatCore.js:146-148 classes a body as streaming unless `stream` is exactly false —
        // the same test the gate applies (`nr_chat_gate::non_streaming`). Only such a body
        // can end with a live upstream body to hand to the axum layer.
        let streaming_class = !matches!(
            args.get("body").and_then(|body| body.get("stream")),
            Some(Value::Bool(false))
        );
        let mut executor = match LiveExecutor::new(provider, handle.clone()) {
            Ok(executor) => executor,
            Err(error) => return self.fail(error),
        };
        if streaming_class {
            executor.enable_live_streaming();
        }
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
        let mut usage = DbUsage::new(Arc::clone(&database));
        let mut savers = LiveSavers::new(handle.clone(), &database);
        let result = nr_chat_core::handle_chat_core_logged(
            args,
            &mut LiveCoreHooks::new(handle),
            &mut usage,
            &mut LiveTrace,
            &mut NoSink,
            &mut NoRefresh,
            &mut savers,
            &NoBypass,
            &mut executor,
            &mut callbacks,
            &mut logger,
        );
        if let Some(reason) = executor.unsupported.take() {
            return self.fail(reason);
        }
        match result {
            Ok(value) => {
                // chat.js:362 `if (result.success) return result.response;` — with the live
                // handoff the response's bytes stay in the executor's retained body, which
                // `run_handler` moves into the axum answer; the value itself is unchanged.
                if let Some(body) = executor.take_live_body()
                    && live_streaming_outcome(&value)
                {
                    // chatCore.js:558 `buildOnStreamComplete` carries the `streamDetailId`
                    // row (1) was saved under; the seam captured it during the save.
                    ctx.detail_id = usage.last_detail_id.take();
                    ctx.pxpipe = savers.summary.take();
                    // chatCore.js:563 `onTerminal: trackDone`: the pump finishes the handle
                    // the core started; the seam captured it during the start.
                    ctx.pending_handle = usage.last_pending_handle.take();
                    // chatCore.js:559-562: the streaming call's format facts and credentials.
                    ctx.stream_formats = value.get("streamFormats").cloned();
                    ctx.credentials = value.get("credentials").cloned().unwrap_or(Value::Null);
                    let mut live = self.0.borrow_mut();
                    live.live_stream = Some(body);
                    live.live_abort = executor.request_abort_controller();
                    live.live_response = Some(value.clone());
                    live.live_ctx = Some(ctx);
                }
                value
            }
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

/// A successful streaming outcome of the core (chat.js:362 takes `result.response`): the
/// status is 2xx, the headers carry `text/event-stream`, and the body slot holds the
/// passthrough chunks, plain text — or null, which is what the live handoff carries: the
/// executor keeps the bytes in the retained body (`nr_chat_live.rs` answers
/// `{"body": null, "chunks": []}`, so the core's `handler_body` falls back to that null).
fn live_streaming_outcome(value: &Value) -> bool {
    if value.get("success") == Some(&Value::Bool(false)) {
        return false;
    }
    let response = &value["response"];
    let status = response["status"].as_i64().unwrap_or(0);
    if !(200..300).contains(&status) {
        return false;
    }
    let sse = response["headers"].as_array().is_some_and(|rows| {
        rows.iter().any(|row| {
            row.get(0)
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case("content-type"))
                && row
                    .get(1)
                    .and_then(Value::as_str)
                    .is_some_and(|kind| kind.to_ascii_lowercase().contains("text/event-stream"))
        })
    });
    sse && matches!(
        response["body"],
        Value::Null | Value::String(_) | Value::Array(_)
    )
}
