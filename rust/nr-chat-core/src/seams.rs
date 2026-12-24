//! ADR-042 impure chat-core seams.
use serde_json::Value;

/// Response returned by the non-streaming handler boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerResponse {
    pub status: i64,
    pub headers: Vec<(String, String)>,
    /// The handler response body: text for a single response or an array of passthrough chunks.
    pub body: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatCoreOutcome {
    pub success: bool,
    pub response: HandlerResponse,
    /// Credentials after chatCore and translateRequest mutations (`rawHeaders`, `_clientSessionId`).
    pub credentials: Value,
    /// `chatCore.js:559-562`: the streaming branch's `sourceFormat` and `targetFormat`
    /// (`providerResponseFormat`, :432 `result.responseFormat || targetFormat`) — the two
    /// values `buildTransformStream` reads to pick passthrough or translate
    /// (streamingHandler.js:38 `needsTranslation(targetFormat, sourceFormat)` =
    /// `sourceFormat !== targetFormat`) — and the `toolNameMap` / `customToolNames` the
    /// transform then runs with (chatCore.js:228-229, lifted off the translated body). The F3
    /// stubbed pipe never varies them, so the live pump reads them here; `None` on every other
    /// outcome, and `value()` omits the key then (the recorded rows stay byte-identical).
    pub stream_formats: Option<StreamFormats>,
    /// streamingHandler.js:106: the placeholder row, NOT yet computed, when the store asked
    /// `handle_streaming_response` to defer it (`UsageStore::defer_stream_placeholder`) — the
    /// live pump computes and saves it after its pipe start (JS order: pipe `:104`, save `:106`).
    /// `None` on every stubbed-path outcome; `value()` emits `"$streamPlaceholder"` only then.
    pub placeholder: Option<crate::streaming::StreamPlaceholder>,
}

/// The streaming call's format facts (chatCore.js:559-562).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamFormats {
    pub source: Value,
    pub target: Value,
    pub tool_name_map: Value,
    pub custom_tool_names: Value,
}

impl ChatCoreOutcome {
    pub fn value(&self) -> Value {
        let mut value = serde_json::json!({
            "success": self.success,
            "response": {
                "status": self.response.status,
                "headers": self.response.headers.iter().map(|(name, value)| serde_json::json!([name, value])).collect::<Vec<_>>(),
                "body": self.response.body,
            },
            "credentials": self.credentials,
        });
        if let Some(formats) = &self.stream_formats {
            value["streamFormats"] = serde_json::json!({
                "source": formats.source,
                "target": formats.target,
                "toolNameMap": formats.tool_name_map,
                "customToolNames": formats.custom_tool_names,
            });
        }
        if let Some(placeholder) = &self.placeholder {
            value["$streamPlaceholder"] = placeholder.to_value();
        }
        value
    }
}

/// `trackPendingRequest`'s return value (`@/lib/usageDb.js`): the finish/touch handle of one
/// pending row. `chatCore.js:358` binds it to `pending`; `:359` closes `trackDone` over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingHandle {
    /// Store-assigned pending id (`pending#N`, numbered by first appearance).
    pub id: u64,
}

pub trait UsageStore {
    // `open-sse/handlers/chatCore.js:358` starts the row; the F7c handle replaces the
    // flag-suffixed re-calls the F3 slice used for `pending?.finish()` (:439,:515,:566)
    // and `pending?.touch()` (:539).
    fn track_pending(&mut self, args: Value) -> Option<PendingHandle>;
    // `usageDb.js` `pending.finish(failed)`; `failed` is `true` on the error paths.
    fn pending_finish(&mut self, id: u64, failed: bool);
    // `usageDb.js` `pending.touch()` (the keep-alive of `chatCore.js:368,539`).
    fn pending_touch(&mut self, id: u64);
    fn append_request_log(&mut self, args: Value);
    fn save_request_detail(&mut self, args: Value);
    fn save_request_usage(&mut self, args: Value);
    fn save_usage_stats(&mut self, args: Value);
    // streamingHandler.js:104 then :106: on the real path the pipe starts before the
    // placeholder row's two clock reads. `true` = the caller owns the pipe and will save
    // the placeholder (carried out on the outcome) after its pipe start; the F3 loader
    // stubs the pipe, so every store keeps the default and the row is saved in place.
    fn defer_stream_placeholder(&mut self) -> bool {
        false
    }
}
pub trait RequestTrace {
    // `open-sse/handlers/chatCore.js:172-175,429,448-450,519-525` request logger methods.
    fn record(&mut self, level: &str, args: Value);
}
/// Optional logger marker passed by the F4 handler. `chatCore.js:175,188-190,252-269,353-354`.
pub trait Logger {
    fn debug(&mut self, tag: &str, message: &str);
    fn info(&mut self, _tag: &str, _message: &str) {}
    fn warn(&mut self, _tag: &str, _message: &str) {}
    fn line(&mut self, req_tag: &str, icon: &str, text: &str);
    fn error_line(&mut self, req_tag: &str, icon: &str, text: &str);
    fn fmt_think(&self, thinking: &Value) -> String;
    fn tag_for_session(&self, seed: &str) -> String;
}
pub trait CredentialRefresher {
    fn refresh_with_retry(
        &mut self,
        refresh: &mut dyn FnMut() -> Option<Value>,
        wait: &mut dyn FnMut(f64),
    ) -> Option<Value> {
        crate::token_refresh::refresh_with_retry(refresh, wait)
    }
}
pub trait StreamSink {
    fn write(&mut self, data: String);
    fn close(&mut self);
    fn error(&mut self, data: String);
}

/// Optional callbacks from `open-sse/handlers/chatCore.js:473-477,545`.
pub trait Callbacks {
    /// `credentials` is the post-call object mutated by chatCore and translateRequest.
    fn on_request_success(&mut self, credentials: &Value);
    fn on_credentials_refreshed(&mut self, new_credentials: &Value);
    fn on_disconnect(&mut self);
}

/// The programs behind the savers that need one; without them those savers do nothing.
pub trait SaverClients {
    fn headroom(&mut self) -> Option<&mut dyn nr_savers::HeadroomFetch> {
        None
    }
    fn pxpipe(&mut self) -> Option<&mut dyn nr_savers::PxpipeTransform> {
        None
    }
    /// `onPxpipeEvent`: what PXPipe did with a request.
    fn on_pxpipe(&mut self, _provider: &str, _model: &Value, _summary: &Value) {}
}
pub trait BypassPolicy {
    fn bypass(&self) -> Option<Value>;
}
pub trait Hooks {
    // `open-sse/handlers/chatCore.js:68,435,510`; every source Date.now() is one seam read.
    fn now_ms(&mut self) -> f64;
    // `open-sse/utils/requestDetail.js`; seeded Math.random source.
    fn random(&mut self) -> f64;
    // `open-sse/utils/requestDetail.js`; crypto/random UUID seam.
    fn uuid(&mut self) -> String;
    // `open-sse/utils/streamHandler.js`; timer seam for streaming paths.
    fn set_timer(&mut self, _delay_ms: f64) -> u64 {
        0
    }
    fn clear_timer(&mut self, _id: u64) {}
    /// `process.env[name]` as the source reads it at call time (`envMs` of
    /// runtimeConfig.js:34-40); `None` when unset. The recorder answers `None`, so every
    /// harness sees the source default.
    fn env_var(&mut self, _name: &str) -> Option<String> {
        None
    }
    fn sleep(&mut self, _delay_ms: f64) {}
}

/// Executor boundary used by chatCore. The scripted F3 executor records this exact value.
pub trait ChatExecutor {
    // `open-sse/handlers/chatCore.js:408-424`.
    fn execute(&mut self, args: Value) -> Result<Value, String>;
    // `open-sse/handlers/chatCore.js:456-500`.
    fn refresh_credentials(&mut self) -> Option<Value> {
        None
    }
    fn no_auth(&self) -> bool {
        false
    }
    fn parse_error(&mut self, _response: &Value) -> Option<Value> {
        None
    }
    fn has_specialized_executor(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;

    #[test]
    fn outcome_preserves_stringified_body_and_header_order() {
        let outcome = ChatCoreOutcome {
            success: true,
            response: HandlerResponse {
                status: 200,
                headers: vec![
                    ("access-control-allow-origin".to_owned(), "*".to_owned()),
                    ("content-type".to_owned(), "application/json".to_owned()),
                ],
                body: serde_json::json!("{\"choices\":[]}"),
            },
            credentials: serde_json::json!({}),
            stream_formats: None,
            placeholder: None,
        };
        let value = outcome.value();
        assert_eq!(value["response"]["body"], "{\"choices\":[]}");
        assert_eq!(
            value["response"]["headers"][0],
            serde_json::json!(["access-control-allow-origin", "*"])
        );
        assert_eq!(
            value["response"]["headers"][1],
            serde_json::json!(["content-type", "application/json"])
        );
    }
}
