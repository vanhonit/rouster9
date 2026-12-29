//! Combos: fallback, round robin, fusion and smart.

use super::*;

const COMBO: [&str; 2] = ["openai-compatible-one", "openai-compatible-two"];

/// A combo `team` over two fake providers, `one/gpt-test` then `two/gpt-test`.
fn combo_database(temp: &tempfile::TempDir, bases: [&str; 2], strategy: &str) -> Arc<Database> {
    let db = Arc::new(database(temp));
    let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
    call(
        "updateSettings",
        json!({"requireApiKey": false, "comboStrategy": strategy}),
    );
    for (id, base) in COMBO.into_iter().zip(bases) {
        let url = format!("{base}/v1");
        call(
            "createProviderConnection",
            json!({
                "provider": id, "authType": "apikey", "name": id, "apiKey": FAKE_KEY,
                "isActive": true, "providerSpecificData": {"baseUrl": url},
            }),
        );
        call(
            "createProviderNode",
            json!({
                "id": id, "type": "openai-compatible", "name": id, "apiType": "chat",
                "prefix": id.trim_start_matches("openai-compatible-"), "baseUrl": url,
            }),
        );
    }
    let models = json!(["one/gpt-test", "two/gpt-test"]);
    call("createCombo", json!({"name": "team", "models": models}));
    db
}

fn combo_body(stream: bool) -> Value {
    json!({"model": "team", "stream": stream, "messages": [{"role": "user", "content": "hi"}]})
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_combo_goes_to_the_next_model_when_one_fails() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let refusal = r#"{"error":{"message":"no such key"}}"#;
    let (bad, bad_seen) = fake_upstream(401, refusal).await;
    let (good, good_seen) = fake_upstream(200, &completion()).await;
    let db = combo_database(&temp, [&bad, &good], "fallback");
    // Switched off, everything stays with Node and nothing is sent.
    let off = post_live(&db, false, combo_body(false)).await;
    assert_eq!((off.0, off.1.as_str()), PROXIED);
    assert!(bad_seen.lock().unwrap().is_empty());

    let (status, body) = post_live(&db, true, combo_body(false)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hello from upstream"), "{body}");
    assert_eq!(bad_seen.lock().unwrap().len(), 1);
    assert_eq!(good_seen.lock().unwrap().len(), 1);
    assert_eq!(usage_rows(&db), 1);
    nr_db::runtime::reset();
}

/// An empty stream is not an answer; the served stream arrives whole, from its first byte.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_combo_goes_past_an_empty_stream() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let chunk = |delta: Value, finish: Value| {
        let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
        let value = json!({"id": "c", "object": "chat.completion.chunk", "choices": [choice]});
        format!("data: {value}\n\n")
    };
    let end = || chunk(json!({}), json!("stop")) + "data: [DONE]\n\n";
    let role = chunk(json!({"role": "assistant"}), Value::Null);
    let empty = sse_upstream(role.clone(), end(), 20).await;
    let words = role + &chunk(json!({"content": "first "}), Value::Null);
    let rest = chunk(json!({"content": "second"}), Value::Null) + &end();
    let good = sse_upstream(words, rest, 50).await;
    let db = combo_database(&temp, [&empty, &good], "fallback");
    let (status, body) = post_live(&db, true, combo_body(true)).await;
    assert_eq!(status, 200, "{body}");
    let first = body.find("first ").expect("the first words");
    let second = body.find("second").expect("the last words");
    assert!(first < second, "{body}");
    assert_eq!(body.matches("first ").count(), 1, "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_round_robin_combo_takes_turns() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (one, one_seen) = fake_upstream(200, &completion()).await;
    let (two, two_seen) = fake_upstream(200, &completion()).await;
    let db = combo_database(&temp, [&one, &two], "round-robin");
    for turn in 1..=4 {
        assert_eq!(post_live(&db, true, combo_body(false)).await.0, 200);
        let counts = [&one_seen, &two_seen].map(|seen| seen.lock().unwrap().len());
        assert_eq!(counts.iter().sum::<usize>(), turn);
        assert!(counts[0].abs_diff(counts[1]) <= 1, "{counts:?}");
    }
    nr_db::runtime::reset();
}

/// One member Rust cannot serve: Node gets the whole combo, and no member was called.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_combo_with_a_member_or_strategy_rust_cannot_serve_sends_nothing() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (one, seen) = fake_upstream(200, &completion()).await;
    let db = combo_database(&temp, [&one, &one], "fallback");
    let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
    let models = json!(["one/gpt-test", "claude/claude-sonnet-4-5"]);
    call("createCombo", json!({"name": "mixed", "models": models}));
    let mut mixed = combo_body(false);
    mixed["model"] = json!("mixed");
    let answer = post_live(&db, true, mixed).await;
    assert_eq!((answer.0, answer.1.as_str()), PROXIED);
    // A judge Rust cannot serve is refused before the panel is paid for.
    let own = json!({"team": {"judgeModel": "claude/claude-sonnet-4-5"}});
    let settings = json!({"comboStrategy": "fusion", "comboStrategies": own});
    call("updateSettings", settings);
    let answer = post_live(&db, true, combo_body(false)).await;
    assert_eq!((answer.0, answer.1.as_str()), PROXIED);
    assert!(seen.lock().unwrap().is_empty());
    nr_db::runtime::reset();
}

type Arrivals = Arc<Mutex<Vec<(std::time::Instant, Value)>>>;

/// A provider that answers with `words` after `ms`, and remembers when it was asked what.
async fn slow_upstream(words: &str, ms: u64) -> (String, Arrivals) {
    let answer = completion().replace("hello from upstream", words);
    let seen = Arrivals::default();
    let kept = Arc::clone(&seen);
    let app = axum::Router::new().fallback(move |body: Bytes| {
        let (kept, answer) = (Arc::clone(&kept), answer.clone());
        async move {
            let asked = serde_json::from_slice(&body).unwrap();
            kept.lock()
                .unwrap()
                .push((std::time::Instant::now(), asked));
            tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
            ([("content-type", "application/json")], answer)
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{address}"), seen)
}

/// The panel is asked at the same time and without tools; the judge gets both answers, the
/// client's tools and the last word.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fusion_combo_asks_everyone_and_then_the_judge() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (one, one_seen) = slow_upstream("words of one", 700).await;
    let (two, two_seen) = slow_upstream("words of two", 700).await;
    let db = combo_database(&temp, [&one, &two], "fusion");
    let mut body = combo_body(false);
    let tool = json!({"type": "function", "function": {"name": "look", "parameters": {}}});
    body["tools"] = json!([tool]);
    let (status, answer) = post_live(&db, true, body).await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("words of one"), "{answer}");
    let (one, two) = (
        one_seen.lock().unwrap().clone(),
        two_seen.lock().unwrap().clone(),
    );
    assert_eq!((one.len(), two.len()), (2, 1));
    // Each was asked before the other had answered.
    let apart = two[0].0.max(one[0].0) - two[0].0.min(one[0].0);
    assert!(apart.as_millis() < 700, "asked {apart:?} apart");
    let (one, two) = (
        one.into_iter().map(|(_, body)| body).collect::<Vec<_>>(),
        two.into_iter().map(|(_, body)| body).collect::<Vec<_>>(),
    );
    eprintln!("panel asked {apart:?} apart");
    for sent in [&one[0], &two[0]] {
        assert!(sent.get("tools").is_none(), "{sent}");
        assert_eq!(sent["messages"].as_array().map(Vec::len), Some(1));
    }
    assert_eq!(one[1]["tools"][0]["function"]["name"], "look");
    let asked = one[1]["messages"][1]["content"].as_str().unwrap();
    for words in ["You are the JUDGE", "words of one", "words of two"] {
        assert!(asked.contains(words), "{asked}");
    }
    assert_eq!(usage_rows(&db), 3);

    // One member is late: its answer is left out, and still paid for.
    let own = json!({"team": {"judgeModel": "two/gpt-test", "fusionTuning":
            {"panelHardTimeoutMs": 100}}});
    let settings = json!({"comboStrategies": own});
    db.call("updateSettings", &[settings]).unwrap().unwrap();
    let (status, answer) = post_live(&db, true, combo_body(false)).await;
    assert_eq!(status, 503, "{answer}");
    assert!(
        answer.contains("All fusion panel models failed"),
        "{answer}"
    );
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    assert_eq!(usage_rows(&db), 5);
    nr_db::runtime::reset();
}

/// The router picks the member, a conversation keeps it, and without a router the normal order
/// serves.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_smart_combo_follows_its_router() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (one, one_seen) = slow_upstream("words of one", 1).await;
    let (two, two_seen) = slow_upstream("words of two", 1).await;
    let route = json!({"answers": {"route": {"choice": "two/gpt-test", "confidence": 0.9}}});
    let (router, router_seen) = fake_upstream(200, &route.to_string()).await;
    let db = combo_database(&temp, [&one, &two], "smart");
    let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
    let ways = |extra: Value| {
        let mut own = json!({"routerModel": "nace/drex"});
        for (name, value) in extra.as_object().unwrap() {
            own[name] = value.clone();
        }
        call("updateSettings", json!({"comboStrategies": {"team": own}}));
    };
    let count = |seen: &Arrivals| seen.lock().unwrap().len();
    let mut body = combo_body(false);
    body["metadata"] = json!({"user_id": "smart-test-conversation"});

    // No account for the router yet: the normal order.
    ways(json!({"smartPolicy": "strict"}));
    let (status, answer) = post_live(&db, true, body.clone()).await;
    assert_eq!(status, 200, "{answer}");
    assert!(answer.contains("words of one"), "{answer}");

    call(
        "createProviderConnection",
        json!({"provider": "nace", "authType": "apikey", "name": "router",
                "apiKey": FAKE_KEY, "isActive": true, "providerSpecificData": {"baseUrl": router}}),
    );
    for _ in 0..2 {
        let (status, answer) = post_live(&db, true, body.clone()).await;
        assert_eq!(status, 200, "{answer}");
        assert!(answer.contains("words of two"), "{answer}");
    }
    // Strict: the second request of the conversation did not ask again.
    assert_eq!(router_seen.lock().unwrap().len(), 1);
    assert_eq!((count(&one_seen), count(&two_seen)), (1, 2));

    // Without a conversation to tell apart, every request asks.
    for _ in 0..2 {
        post_live(&db, true, combo_body(false)).await;
    }
    assert_eq!(router_seen.lock().unwrap().len(), 3);
    // Not sure enough: the normal order.
    ways(json!({"smartPolicy": "custom", "confidenceThreshold": 0.95}));
    let (_, answer) = post_live(&db, true, combo_body(false)).await;
    assert!(answer.contains("words of one"), "{answer}");
    nr_db::runtime::reset();
}

/// The judge's answer streams to the client as it is written.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_judge_of_a_fusion_combo_can_stream() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (one, _) = slow_upstream("words of one", 1).await;
    let (two, _) = slow_upstream("words of two", 1).await;
    let db = combo_database(&temp, [&one, &two], "fusion");
    let chunk = |delta: Value, finish: Value| {
        let choice = json!({"index": 0, "delta": delta, "finish_reason": finish});
        let value = json!({"id": "c", "object": "chat.completion.chunk", "choices": [choice]});
        format!("data: {value}\n\n")
    };
    let end = chunk(json!({"content": "end"}), json!("stop")) + "data: [DONE]\n\n";
    let judge = sse_upstream(chunk(json!({"content": "start "}), Value::Null), end, 50).await;
    let id = "openai-compatible-judge";
    let base = format!("{judge}/v1");
    let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
    call(
        "createProviderConnection",
        json!({"provider": id, "authType": "apikey", "name": id, "apiKey": FAKE_KEY,
                "isActive": true, "providerSpecificData": {"baseUrl": base}}),
    );
    call(
        "createProviderNode",
        json!({"id": id, "type": "openai-compatible", "name": id, "apiType": "chat",
                "prefix": "judge", "baseUrl": base}),
    );
    let own = json!({"team": {"judgeModel": "judge/gpt-test"}});
    call("updateSettings", json!({"comboStrategies": own}));
    let (status, body) = post_live(&db, true, combo_body(true)).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("start ") && body.contains("end"), "{body}");
    assert!(!body.contains("words of"), "{body}");
    assert!(body.trim_end().ends_with("data: [DONE]"), "{body}");
    nr_db::runtime::reset();
}

/// Without Node, a combo is served by the members Rust can serve, and an Anthropic API key
/// serves a Claude model.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_standalone_combo_leaves_out_what_rust_cannot_serve() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (one, seen) = fake_upstream(200, &completion()).await;
    let db = combo_database(&temp, [&one, &one], "fallback");
    let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
    for (provider, kind, field) in [
        ("claude", "oauth", "accessToken"),
        ("anthropic", "apikey", "apiKey"),
    ] {
        let mut row =
            json!({"provider": provider, "authType": kind, "name": provider, "isActive": true});
        row[field] = json!(FAKE_KEY);
        call("createProviderConnection", row);
    }
    let claude = "cc/claude-opus-5-5";
    for (name, models) in [
        ("mixed", json!([claude, "one/gpt-test"])),
        ("only", json!([claude])),
    ] {
        call("createCombo", json!({"name": name, "models": models}));
    }
    let send = async |model: &str| {
        let mut body = combo_body(false);
        body["model"] = json!(model);
        let (db, body) = (Some(Arc::clone(&db)), body.to_string());
        standalone_send(db, "POST", "/v1/chat/completions", "127.0.0.1", &body).await
    };
    let answer = send("mixed").await;
    assert_eq!(answer.0, 200, "{}", answer.1);
    assert_eq!(paths(&seen), ["/v1/chat/completions"]);
    assert_gap(&send("only").await, "combo member cc/claude-opus-5-5");
    assert_eq!(seen.lock().unwrap().len(), 1);

    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = Some(one);
    send("anthropic/claude-opus-5-5").await;
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    assert_eq!(paths(&seen)[1], "/v1/messages");
    let sent = seen.lock().unwrap()[1]["body"].as_str().unwrap().to_owned();
    assert!(sent.contains("\"model\":\"claude-opus-5-5\""), "{sent}");
    nr_db::runtime::reset();
}

// ---- Live path (NR_RUST_CHAT) ----

/// Claude is asked for compressed answers and sends them; `fetch` of the original unpacks them.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compressed_answer_is_unpacked() {
    use base64::Engine as _;
    let _turn = crate::db::take_turn();
    for (encoding, packed) in [
        (
            "gzip",
            "H4sIAAAAAAAAEz2OUQrCMBBEryLzHUVQEHIVkRKTtY1td0N3i0LJ3aVC+zkP5s0syAkeEQ7yfFO0NXTBTlHGMpBlYTiMkmiAR1vsaKQGh9hJjqTw9wWZE33hzw4jqYaW4BdMMhA8gmpWC/zvCBvxOjFzCbGndPjIlBTV4ZU5a9dMFFQYHmpSUB8O8yYsk4zFGpOeWOEvq2/7uNOrg4mFYQe3Wn+OjXVl5AAAAA==",
        ),
        (
            "deflate",
            "eJw9jlEKwjAQRK8i8x1FUBByFZESk7WNbXdDd4tCyd2lQvs5D+bNLMgJHhEO8nxTtDV0wU5RxjKQZWE4jJJogEdb7GikBofYSY6k8PcFmRN94c8OI6mGluAXTDIQPIJqVgv87wgb8Toxcwmxp3T4yJQU1eGVOWvXTBRUGB5qUlAfDvMmLJOMxRqTnljhL6tv+7jTq4OJhWEHt1p/b3tPAQ==",
        ),
        (
            "br",
            "G+MAYIzDdKM9f4RybDYZD7+8aX/zKUXZBklCGHC5b7rUYel7ehooFyQB1Vpbi/pON7ngBb7bIS8WkizM39C5VdeGVaAxtnOJixBMhD84cjSxl5A9HYwV0qSNcFKZFPDfpWbjfx6rIthyMqYye/pGiTd7Sn7FNX/vnWPu/KHQBZLT0JNDnNHhAQ==",
        ),
        (
            "zstd",
            "KLUv/SDk9QQAYoshHWBJ2wZAWr+bSaRr2m+z7GQ2RVEAs+pOTCYRAMDxrRGk0tu/AQE8ax7bRC+1bCE/g/a1zcfrcklGGIwUIfza+bBVMJw8TFmKaLau+b21NCPmcnymZU/wWRTmVL8A/EIeRU8K8JwGrWF+b84+9CqOT3lW/a6LOtNSawC6GG0y4WB/N8cf9CQHADQL55Q4PQFThEUqqHhmiBiCuQQ=",
        ),
    ] {
        let packed = base64::engine::general_purpose::STANDARD
            .decode(packed)
            .unwrap();
        let app = axum::Router::new().fallback(move || async move {
            let headers = [
                ("content-type", "application/json"),
                ("content-encoding", encoding),
            ];
            (headers, packed)
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let temp = tempfile::tempdir().unwrap();
        let db = combo_database(&temp, [&base, &base], "fallback");
        let (status, body) = post_live(&db, true, combo_body(false)).await;
        assert_eq!(status, 200, "{encoding}: {body}");
        assert!(body.contains("unpacked words"), "{encoding}: {body}");
        nr_db::runtime::reset();
    }
}
