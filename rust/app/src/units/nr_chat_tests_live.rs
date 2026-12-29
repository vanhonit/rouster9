//! Requests Rust answers, or refuses, over a fake provider.

use super::*;

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_switch_off_leaves_everything_to_node() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(200, &completion()).await;
    let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
    let before = selection_state(&connection(&db, &id));
    let answer = post_live(&db, false, chat_body(PROVIDER)).await;
    assert_eq!((answer.0, answer.1.as_str()), PROXIED);
    assert_eq!(seen.lock().unwrap().len(), 0);
    assert_eq!(selection_state(&connection(&db, &id)), before);
    assert_eq!(usage_rows(&db), 0);
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_eligible_request_is_answered_by_rust() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(200, &completion()).await;
    let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
    // auth.js:174-200: round-robin is the strategy that writes on selection.
    db.call(
        "updateSettings",
        &[json!({"fallbackStrategy": "round-robin"})],
    )
    .unwrap()
    .unwrap();
    let before = selection_state(&connection(&db, &id));
    let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hello from upstream"), "{body}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0]["path"], "/v1/chat/completions");
    assert_eq!(seen[0]["authorization"], format!("Bearer {FAKE_KEY}"));
    let sent: Value = serde_json::from_str(seen[0]["body"].as_str().unwrap()).unwrap();
    assert_eq!(sent["model"], "gpt-test", "{sent}");
    assert_eq!(usage_rows(&db), 1);
    let after = connection(&db, &id);
    assert_ne!(selection_state(&after), before);
    assert_eq!(after["consecutiveUseCount"], 1, "{after}");
    nr_db::runtime::reset();
}

/// base.js:133: a header saved through the dashboard reaches the provider until it is cleared.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_provider_override_header_reaches_the_upstream() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(200, &completion()).await;
    let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
    let path = format!("/api/providers/{PROVIDER}/overrides");
    for (payload, expected) in [
        (r#"{"headers":{"X-Test":"mine"}}"#, json!("mine")),
        (r#"{"headers":{}}"#, Value::Null),
    ] {
        let saved = standalone_send(Some(db.clone()), "PUT", &path, "127.0.0.1", payload).await;
        assert_eq!(saved.0, 200, "{}", saved.1);
        let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
        assert_eq!(status, 200, "{body}");
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last["x-test"], expected);
        assert_eq!(last["authorization"], format!("Bearer {FAKE_KEY}"));
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
    nr_db::runtime::reset();
}

/// ADR-049: RTK is on by default (settingsRepo.js:52); a tool result now stays in Rust and
/// reaches the upstream compressed (chatCore.js:289), a read tool's result untouched.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_tool_results_are_compressed_by_rust() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(200, &completion()).await;
    let (db, _id) = live_database(&temp, PROVIDER, &base, json!({}));
    let log = "INFO worker heartbeat ok id=7\n".repeat(30);
    let mut body = chat_body(PROVIDER);
    body["messages"] = json!([
        {"role": "user", "content": "run"},
        {"role": "assistant", "content": null, "tool_calls": [
            {"id": "c1", "type": "function", "function": {"name": "bash", "arguments": "{}"}},
            {"id": "c2", "type": "function", "function": {"name": "read_file", "arguments": "{}"}},
        ]},
        {"role": "tool", "tool_call_id": "c1", "content": log},
        {"role": "tool", "tool_call_id": "c2", "content": log},
    ]);
    let (status, answer) = post_live(&db, true, body).await;
    assert_eq!(status, 200, "{answer}");
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    let sent: Value = serde_json::from_str(seen[0]["body"].as_str().unwrap()).unwrap();
    let bash = sent["messages"][2]["content"].as_str().unwrap();
    assert!(bash.contains("duplicate lines"), "{bash}");
    assert!(bash.len() < log.len());
    assert_eq!(sent["messages"][3]["content"], log.as_str());
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_refused_requests_reach_node_untouched() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(200, &completion()).await;
    let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
    let before = selection_state(&connection(&db, &id));
    // The one switch of the Token Saver page the Rust core refuses.
    db.call("updateSettings", &[json!({"reaAllowEnabled": true})])
        .unwrap()
        .unwrap();
    let answer = post_live(&db, true, chat_body(PROVIDER)).await;
    assert_eq!((answer.0, answer.1.as_str()), PROXIED);
    assert_eq!(seen.lock().unwrap().len(), 0);
    assert_eq!(selection_state(&connection(&db, &id)), before);
    assert_eq!(usage_rows(&db), 0);
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_proxy_connection_and_other_providers_reach_node() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(200, &completion()).await;
    let (db, id) = live_database(
        &temp,
        PROVIDER,
        &base,
        json!({"connectionProxyEnabled": true, "connectionProxyUrl": "http://127.0.0.1:9"}),
    );
    let before = selection_state(&connection(&db, &id));
    let answer = post_live(&db, true, chat_body(PROVIDER)).await;
    assert_eq!((answer.0, answer.1.as_str()), PROXIED);
    assert_eq!(selection_state(&connection(&db, &id)), before);
    db.call(
            "createProviderConnection",
            &[json!({"provider": "claude", "authType": "apikey", "name": "plain", "apiKey": FAKE_KEY, "isActive": true})],
        )
        .unwrap()
        .unwrap();
    let answer = post_live(&db, true, chat_body("claude")).await;
    assert_eq!((answer.0, answer.1.as_str()), PROXIED);
    assert_eq!(seen.lock().unwrap().len(), 0);
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_upstream_429_is_answered_by_rust_and_marks_the_account() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (base, seen) = fake_upstream(429, r#"{"error":{"message":"slow down"}}"#).await;
    let (db, id) = live_database(&temp, PROVIDER, &base, json!({}));
    let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
    // chat.js:284-289, 387-395: the 429 locks the only account for this model, the retry
    // finds every account locked and answers 503 with the last error.
    assert_eq!(status, 503, "{body}");
    // `parseError` of base.js:96 keeps the raw body, as the original answers.
    assert!(
        body.contains(r#"[429]: {\"error\":{\"message\":\"slow down\"}}"#),
        "{body}"
    );
    assert_eq!(seen.lock().unwrap().len(), 1);
    let row = connection(&db, &id);
    assert!(
        nr_jsw::truthy(&row["lastError"]) || nr_jsw::truthy(&row["rateLimitedUntil"]),
        "{row}"
    );
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_dropped_connection_is_answered_by_rust() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let base = closing_upstream().await;
    let (db, _) = live_database(&temp, PROVIDER, &base, json!({}));
    let (status, body) = post_live(&db, true, chat_body(PROVIDER)).await;
    assert_ne!((status, body.as_str()), PROXIED);
    // The 502 locks the only account (auth.js markAccountUnavailable); the retry answers
    // 503 with the transport error, as chat.js:284-289 does.
    assert_eq!(status, 503, "{body}");
    assert!(body.contains("fetch failed"), "{body}");
    nr_db::runtime::reset();
}
