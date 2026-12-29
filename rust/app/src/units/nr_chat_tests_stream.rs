//! Streaming answers over a fake provider, with their usage rows.

use super::*;

/// F7 response glue: a committed streaming request answers 200 text/event-stream through
/// a passthrough body forwarding the upstream bytes in order, the first chunk before the
/// upstream's 200 ms gap. The commit that prints `[RUST-CHAT] answered by Rust` is the
/// round-robin selection write the row carries afterwards, the same proof
/// `live_eligible_request_is_answered_by_rust` reads.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_streaming_request_streams_upstream_bytes_in_order() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let first = "data: {\"choices\":[{\"delta\":{\"content\":\"one\"}}]}\n\n".to_owned();
    let second = "data: {\"choices\":[{\"delta\":{\"content\":\"two\"}}]}\n\n".to_owned();
    let base = sse_upstream(first.clone(), second.clone(), 600).await;
    let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
    // auth.js:174-200: round-robin is the strategy that writes on selection.
    db.call(
        "updateSettings",
        &[json!({"fallbackStrategy": "round-robin"})],
    )
    .unwrap()
    .unwrap();
    let before = selection_state(&connection(&db, &id));
    let mut body = chat_body(PROVIDER);
    body["stream"] = json!(true);
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20440")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(Some(Arc::clone(&db)));
    let started = std::time::Instant::now();
    let response = handle_with(
        "POST /v1/chat/completions",
        HashMap::new(),
        request,
        true,
        false,
    )
    .await;
    assert_eq!(response.status().as_u16(), 200);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    assert!(content_type.contains("text/event-stream"), "{content_type}");
    let mut body = response.into_body().into_data_stream();
    let frame = tokio::time::timeout(Duration::from_millis(500), body.next())
        .await
        .expect("first chunk timed out")
        .expect("stream ended early")
        .expect("first frame errored");
    assert!(
        started.elapsed() < Duration::from_millis(450),
        "first chunk must arrive before the 600 ms upstream gap (the pre-answer gate and \
             database work take well under that), took {:?}",
        started.elapsed()
    );
    let mut received = frame.to_vec();
    loop {
        match tokio::time::timeout(Duration::from_millis(1_000), body.next()).await {
            Ok(Some(frame)) => received.extend_from_slice(&frame.expect("frame errored")),
            Ok(None) => break,
            Err(_) => panic!("stream did not end within 1 s"),
        }
    }
    // The F5 passthrough (stream.js:186-303) is not byte-identical to its input: it parses
    // every `data:` line, normalizes it (`fix_invalid_id`, injects `object`/
    // `chat.completion.chunk` and a `created` timestamp) and re-serializes it. Assert the
    // emitted frames structurally: the delta contents must arrive in upstream order, one
    // `data:` line each, ending with `[DONE]`.
    let text = String::from_utf8_lossy(&received).into_owned();
    let frames: Vec<&str> = text
        .split("\n\n")
        .filter(|frame| !frame.is_empty())
        .collect();
    assert!(frames.len() >= 3, "one, two and [DONE]: {text}");
    let mut contents = Vec::new();
    for frame in &frames[..frames.len() - 1] {
        let payload = frame.strip_prefix("data: ").unwrap_or_else(|| {
            panic!("frame must be a `data: ` line: {frame}");
        });
        let parsed: Value = serde_json::from_str(payload)
            .unwrap_or_else(|error| panic!("frame JSON: {error}: {payload}"));
        contents.push(
            parsed["choices"][0]["delta"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        );
    }
    assert_eq!(contents, ["one", "two"], "{text}");
    assert_eq!(
        frames.last(),
        Some(&"data: [DONE]"),
        "stream must end with [DONE]: {text}"
    );
    let after = connection(&db, &id);
    assert_ne!(selection_state(&after), before);
    assert_eq!(after["consecutiveUseCount"], 1, "{after}");
    nr_db::runtime::reset();
}

/// The pumped streaming path (`pipeWithDisconnect`, streamHandler.js:195-259): the client
/// still receives the upstream frames in order ending with `[DONE]`, and the flush's
/// completion callback (`buildOnStreamComplete`, chatCore/streamingHandler.js:132-157)
/// persists exactly one usage row for the request.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_pumped_stream_keeps_frames_done_line_and_usage_row() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let first =
        "data: {\"id\":\"x\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_owned();
    let second = "data: [DONE]\n\n".to_owned();
    let base = sse_upstream(first.clone(), second.clone(), 300).await;
    let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
    let mut body = chat_body(PROVIDER);
    body["stream"] = json!(true);
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20441")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(Some(Arc::clone(&db)));
    let response = handle_with(
        "POST /v1/chat/completions",
        HashMap::new(),
        request,
        true,
        false,
    )
    .await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();
    let mut frames: Vec<Bytes> = Vec::new();
    let frame = tokio::time::timeout(Duration::from_millis(500), body.next())
        .await
        .expect("first chunk timed out")
        .expect("stream ended early")
        .expect("first frame errored");
    frames.push(frame);
    loop {
        match tokio::time::timeout(Duration::from_millis(1_000), body.next()).await {
            Ok(Some(frame)) => frames.push(frame.expect("frame errored")),
            Ok(None) => break,
            Err(_) => panic!("stream did not end within 1 s"),
        }
    }
    assert!(frames.len() >= 2, "expected at least 2 frames: {frames:?}");
    let received = frames
        .iter()
        .map(|frame| String::from_utf8_lossy(frame).into_owned())
        .collect::<Vec<_>>()
        .join("");
    let done_at = received
        .find("data: [DONE]")
        .expect("stream must end with [DONE]");
    let content_at = received
        .find("\"content\":\"hi\"")
        .expect("the delta content must reach the client");
    assert!(content_at < done_at, "frames out of order: {received}");
    assert!(
        received.ends_with("data: [DONE]\n\n"),
        "stream must end with [DONE]: {received}"
    );
    let history = usage_history(&db);
    assert_eq!(
        history.len(),
        1,
        "the flushed usage must land as exactly one row: {history:?} (received: {received})"
    );
    assert_eq!(history[0]["model"], "gpt-test", "{history:?}");
    nr_db::runtime::reset();
}

/// One pumped streaming request against a connection holding `FAKE_KEY`; returns the
/// single usage row it persisted. chat.js:89 attributes usage to the CLIENT's gateway
/// key, never to the selected connection's upstream credential.
async fn pumped_usage_row(authorization: Option<&str>) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let first = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_owned();
    let base = sse_upstream(first, "data: [DONE]\n\n".to_owned(), 10).await;
    let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
    let mut body = chat_body(PROVIDER);
    body["stream"] = json!(true);
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20442")
        .header("content-type", "application/json");
    if let Some(value) = authorization {
        request = request.header("authorization", value);
    }
    let mut request = request.body(Body::from(body.to_string())).unwrap();
    request.extensions_mut().insert(Some(Arc::clone(&db)));
    let response = handle_with(
        "POST /v1/chat/completions",
        HashMap::new(),
        request,
        true,
        false,
    )
    .await;
    assert_eq!(response.status().as_u16(), 200);
    tokio::time::timeout(
        Duration::from_secs(2),
        to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .expect("stream did not end")
    .unwrap();
    let mut history = usage_history(&db);
    assert_eq!(history.len(), 1, "{history:?}");
    nr_db::runtime::reset();
    history.remove(0)
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_pumped_stream_usage_is_attributed_to_the_client_key() {
    let _turn = crate::db::take_turn();
    let row = pumped_usage_row(Some("Bearer client-gateway-key")).await;
    // getUsageHistory exposes the masked key only (usageRepo.js:6-12).
    assert_eq!(row["apiKeyMasked"], "client-g***-key", "{row}");
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_pumped_stream_keyless_usage_has_no_api_key() {
    let _turn = crate::db::take_turn();
    let row = pumped_usage_row(None).await;
    assert_eq!(row.get("apiKeyMasked"), Some(&Value::Null), "{row}");
}

/// F7b(a) (`streamingHandler.js:140-152`): the pump's completion callback must update row
/// (1) in place — the same `streamDetailId`, the streamed content instead of the
/// `[Streaming in progress...]` placeholder — so the request holds exactly one
/// `requestDetails` row when it ends.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_pumped_stream_writes_both_detail_rows() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let first =
        "data: {\"id\":\"x\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_owned();
    let second = "data: [DONE]\n\n".to_owned();
    let base = sse_upstream(first.clone(), second.clone(), 300).await;
    let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
    // settingsRepo.js:42 defaults `enableObservability` to false: the requestDetails
    // saves are dropped until the dashboard switch is on (updateSettings merges).
    db.call("updateSettings", &[json!({"enableObservability": true})])
        .unwrap()
        .unwrap();
    // requestDetailsRepo.js:84-141 buffers saves (flush at batch size 20, on the 5 s
    // timer, at exit). Probe saves push the shared write buffer over the batch size so
    // rows reach this sandbox DB deterministically; every `Database::call` drains the
    // flush microtasks (`Driver::call`).
    fn probe_save(db: &Database) {
        db.call(
            "saveRequestDetail",
            &[json!({
                "provider": "probe-flush",
                "model": "probe-flush",
            })],
        )
        .unwrap()
        .unwrap();
    }
    fn rows_of(db: &Database) -> Vec<Value> {
        db.call("getRequestDetails", &[json!({"pageSize": 500})])
            .unwrap()
            .unwrap()["details"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
    // The observability config is cached process-wide for 5 s
    // (requestDetailsRepo.js:31-43) and sibling tests cache `enabled: false` from their
    // own settings — a save right after `updateSettings` can still be dropped. Probe
    // until one lands: the expiry miss re-reads THESE settings (enabled), so the request
    // below runs against a fresh enabled cache.
    let has_probe = |rows: &[Value]| rows.iter().any(|row| row["provider"] == "probe-flush");
    let mut rows = rows_of(&db);
    for _ in 0..80 {
        if has_probe(&rows) {
            break;
        }
        probe_save(&db);
        tokio::time::sleep(Duration::from_millis(250)).await;
        rows = rows_of(&db);
    }
    assert!(
        has_probe(&rows),
        "observability never took effect for this db: {rows:?}"
    );
    let mut body = chat_body(PROVIDER);
    body["stream"] = json!(true);
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20441")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(Some(Arc::clone(&db)));
    let response = handle_with(
        "POST /v1/chat/completions",
        HashMap::new(),
        request,
        true,
        false,
    )
    .await;
    assert_eq!(response.status().as_u16(), 200);
    let mut body = response.into_body().into_data_stream();
    loop {
        match tokio::time::timeout(Duration::from_millis(1_000), body.next()).await {
            Ok(Some(frame)) => {
                let _ = frame.expect("frame errored");
            }
            Ok(None) => break,
            Err(_) => panic!("stream did not end within 1 s"),
        }
    }
    let mine = |rows: &[Value]| -> Vec<Value> {
        rows.iter()
            .filter(|row| row["connectionId"] == json!(id))
            .cloned()
            .collect()
    };
    let mut rows = rows_of(&db);
    let mut mine_rows = mine(&rows);
    for _ in 0..60 {
        if !mine_rows.is_empty() {
            break;
        }
        probe_save(&db);
        rows = rows_of(&db);
        mine_rows = mine(&rows);
    }
    // Rows (1) and (2) share one streamDetailId, so the request holds exactly one row.
    assert_eq!(
        mine_rows.len(),
        1,
        "exactly one requestDetails row for the request: {rows:?}"
    );
    let row = &mine_rows[0];
    assert_eq!(row["provider"], PROVIDER, "{row}");
    assert_eq!(row["model"], "gpt-test", "{row}");
    assert_eq!(row["status"], "success", "{row}");
    assert_eq!(row["response"]["type"], "streaming", "{row}");
    // RED before the change: row (1) still holds the placeholder instead of the content.
    assert_eq!(row["response"]["content"], "hi", "{row}");
    assert!(row["response"]["thinking"].is_null(), "{row}");
    assert!(
        row["latency"]["total"].as_f64().is_some_and(|ms| ms >= 0.0),
        "{row}"
    );
    assert!(
        row["latency"]["ttft"].as_f64().is_some_and(|ms| ms >= 0.0),
        "{row}"
    );
    assert_eq!(row["request"]["stream"], true, "{row}");
    assert_eq!(row["request"]["messages"][0]["content"], "hi", "{row}");
    assert_eq!(
        row["providerRequest"]["messages"][0]["content"], "hi",
        "{row}"
    );
    nr_db::runtime::reset();
}
