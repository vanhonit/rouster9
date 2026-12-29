//! The order of the effects of the pump, and what its completion writes.

use super::super::tests::{PROVIDER, database, live_database, usage_history};
use super::*;

/// A test logger: machine and tap-sink handles record into one shared log, so a test
/// can assert the real dispatch order of the effects.
struct RecordingLogger {
    log: Arc<Mutex<Vec<String>>>,
}

impl PumpLogger for RecordingLogger {
    fn debug(&mut self, tag: &str, message: &str) {
        self.log
            .lock()
            .expect("test log")
            .push(format!("dbg {tag} {message}"));
    }
    fn line(&mut self, req_tag: &str, icon: &str, text: &str) {
        self.log
            .lock()
            .expect("test log")
            .push(format!("line {req_tag} {icon} {text}"));
    }
    fn error_line(&mut self, req_tag: &str, icon: &str, text: &str) {
        self.log
            .lock()
            .expect("test log")
            .push(format!("error {req_tag} {icon} {text}"));
    }
    fn fmt_think(&self, _thinking: &Value) -> String {
        String::new()
    }
    fn tag_for_session(&self, seed: &str) -> String {
        seed.to_owned()
    }
}

/// Pump-level ordering: the chunk tap's dbg row and the EOF tap's dbg/clear rows go
/// through the synchronous sink in the JS order (streamHandler.js:238-254 chunk before
/// the transform, :253 EOF before the flush, :229 complete before the controller's
/// onFinish). Both logger handles record into one shared log, so the assertions are the
/// real dispatch order, and the armed ids reported back cancel every pump timer through
/// the sink's own table handle.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pump_dispatches_tap_effects_through_the_sink_in_js_order() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let database = Arc::new(database(&temp));
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let log_for_assert = Arc::clone(&log);
    let (sink_tx, mut sink_rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    tokio::task::spawn_blocking(move || {
        let (pump_tx, _pump_rx) = tokio::sync::mpsc::unbounded_channel::<PumpMsg>();
        let table = Arc::new(Mutex::new(TimerTable {
            next: 1,
            tasks: HashMap::new(),
        }));
        let table_left = Arc::clone(&table);
        let mut hooks = PumpHooks {
            table: Arc::clone(&table),
            fire: pump_tx.clone(),
            handle: tokio::runtime::Handle::current(),
        };
        let io_hooks = PumpHooks {
            table,
            fire: pump_tx,
            handle: tokio::runtime::Handle::current(),
        };
        let options = SseStreamOptions::passthrough(
            json!("openai"),
            json!("gpt-test"),
            json!("conn-1"),
            json!({"model": "gpt-test"}),
            json!("sk-test"),
            json!({"$map": []}),
            false,
        );
        let mut live =
            LiveStream::new(options, "openai", "gpt-test", 10_000.0, &mut hooks).unwrap();
        let finish_log = Arc::clone(&log);
        live.controller.set_callbacks(
            Some(Box::new(move || {
                finish_log
                    .lock()
                    .expect("test log")
                    .push("controller_on_finish".to_owned());
            })),
            None,
        );
        let mut run = PumpRun {
            live,
            hooks,
            io_hooks,
            usage: DbUsage::new(Arc::clone(&database)),
            complete_usage: DbUsage::new(Arc::clone(&database)),
            done: DoneCtx {
                provider: json!("openai"),
                model: json!("gpt-test"),
                connection_id: json!("conn-1"),
                api_key: json!("sk-test"),
                endpoint: json!("/v1/chat/completions"),
                started_at_ms: 1_000.0,
                detail_id: None,
                pending_handle: None,
                translated_body: json!({}),
            },
            done_line: None,
            logger: SendLogger(Box::new(RecordingLogger {
                log: Arc::clone(&log),
            })),
            sink_logger: SendLogger(Box::new(RecordingLogger {
                log: Arc::clone(&log),
            })),
            debug_enabled: false,
            tx: sink_tx,
            request_abort: nr_executors::AbortController::default(),
        };
        // streamHandler.js:230-231: armStall before piping, then the pipe-start debug.
        let start = run.live.start(&mut run.hooks, &mut run.logger);
        run_effects(start, &mut run);
        let chunk = b"data: {\"choices\":[{\"delta\":{\"content\":\"he\"}}]}\n\n".to_vec();
        assert!(run.process(PumpMsg::Chunk(chunk)));
        assert!(!run.process(PumpMsg::Eof));
        // The armed ids were reported back: both timers (the pipe-start stall deadline
        // and the chunk's) were cancelled through the sink's own table handle.
        assert!(
            table_left
                .lock()
                .expect("pump timer table")
                .tasks
                .is_empty(),
            "armed timers must be cancelled through the sink"
        );
    })
    .await
    .unwrap();
    let rows = log_for_assert.lock().expect("test log").clone();
    let find = |needle: &str| {
        rows.iter()
            .position(|row| row.starts_with(needle))
            .unwrap_or_else(|| panic!("no row {needle} in {rows:?}"))
    };
    let pipe_start = find("dbg STREAM pipe start");
    let chunk_dbg = find("dbg STREAM chunk #1");
    let eof_dbg = find("dbg STREAM upstream EOF");
    let complete_dbg = find("dbg STREAM complete");
    let on_finish = find("controller_on_finish");
    let done_at = rows
        .iter()
        .position(|row| row.contains("📊"))
        .unwrap_or_else(|| panic!("no done line in {rows:?}"));
    // The tap dispatch precedes the flush's completion: the chunk debug precedes the
    // EOF debug, the EOF debug precedes the complete debug, the complete debug precedes
    // the controller's onFinish, and onFinish precedes the 📊 line the done callback's
    // slot produced.
    assert!(pipe_start < chunk_dbg, "{rows:?}");
    assert!(chunk_dbg < eof_dbg, "{rows:?}");
    assert!(eof_dbg < complete_dbg, "{rows:?}");
    assert!(complete_dbg < on_finish, "{rows:?}");
    assert!(on_finish < done_at, "{rows:?}");
    // The transform's own output reached the client sink: the delta content, then
    // [DONE] from the flush.
    let mut received = Vec::new();
    while let Ok(item) = sink_rx.try_recv() {
        received.push(String::from_utf8_lossy(&item.unwrap()).into_owned());
    }
    let received = received.join("");
    let content_at = received
        .find("\"content\":\"he\"")
        .expect("the delta content must reach the client");
    let done_sentinel = received
        .find("data: [DONE]")
        .expect("the flush must end the stream with [DONE]");
    assert!(content_at < done_sentinel, "{received}");
    nr_db::runtime::reset();
}

/// `buildOnStreamComplete`'s observable behavior, deterministically: the `📊 DONE` line
/// (streamingHandler.js:156, `formatDoneLine` of requestDetail.js:102-117) carries the
/// prompt/completion tokens, and the silent usage save
/// (streamingHandler.js:155 → requestDetail.js:119-147) lands exactly one row.
#[tokio::test]
async fn streaming_complete_logs_done_line_and_saves_usage_once() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, _id) = live_database(&temp, PROVIDER, "http://127.0.0.1:9/v1", json!({}));
    let mut complete_usage = DbUsage::new(Arc::clone(&db));
    let done = DoneCtx {
        provider: json!(PROVIDER),
        model: json!("gpt-test"),
        connection_id: Value::Null,
        api_key: Value::Null,
        endpoint: Value::Null,
        started_at_ms: 1_000.0,
        detail_id: None,
        pending_handle: None,
        translated_body: Value::Null,
    };
    let mut slot: Option<String> = None;
    {
        let mut complete = done_callback(&done, &mut complete_usage, &mut slot);
        complete(
            Value::Null,
            json!({
                "prompt_tokens": 5,
                "completion_tokens": 7,
                "total_tokens": 12,
            }),
            Value::Null,
        );
    }
    let line = slot.expect("the completion callback must produce the DONE line");
    assert!(
        line.starts_with("DONE ") && line.ends_with(" · IN 5 · OUT 7"),
        "DONE line pattern: {line}"
    );
    assert!(line.contains("· IN 5"), "{line}");
    let history = usage_history(&db);
    assert_eq!(history.len(), 1, "one silent save, one row: {history:?}");
    assert_eq!(history[0]["model"], "gpt-test", "{history:?}");
    // streamingHandler.js:132-140: latency.ttft defaults to the total when no first-token
    // timestamp arrived (`ttftAt ? ttftAt - start : Date.now() - start`), and
    // formatDoneLine (requestDetail.js:110-112) prints it whenever truthy — so the
    // streaming DONE line always carries a TTFT segment.
    assert!(
        line.contains(" · TTFT "),
        "ttft falls back to the total latency and is printed: {line}"
    );
    nr_db::runtime::reset();
}
