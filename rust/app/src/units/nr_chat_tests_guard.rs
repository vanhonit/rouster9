//! Who may use the Rust chat path, and what the others are answered.

use super::*;

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn require_api_key_answers_401_before_the_model_check() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = database(&temp);
    db.call("updateSettings", &[json!({"requireApiKey": true})])
        .unwrap()
        .unwrap();
    let (status, body) = post(Some(db), &[], "{}").await;
    assert_eq!(status, 401);
    assert_eq!(
        body,
        r#"{"error":{"message":"Missing API key","type":"authentication_error","code":"invalid_api_key"}}"#
    );
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unknown_key_is_invalid_when_keys_are_required() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = database(&temp);
    db.call("updateSettings", &[json!({"requireApiKey": true})])
        .unwrap()
        .unwrap();
    let auth = concat!("Bearer ", "unknown-test-key-only");
    let (status, body) = post(
        Some(db),
        &[("authorization", auth)],
        r#"{"model":"gpt-4o"}"#,
    )
    .await;
    assert_eq!(status, 401);
    assert!(body.contains("Invalid API key"), "{body}");
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_model_is_400_when_keys_are_not_required() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = database(&temp);
    db.call("updateSettings", &[json!({"requireApiKey": false})])
        .unwrap()
        .unwrap();
    let (status, body) = post(Some(db), &[], "{}").await;
    assert_eq!(status, 400);
    assert!(body.contains("Missing model"), "{body}");
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn valid_requests_combos_and_odd_bodies_go_to_the_original() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&temp));
    db.call("updateSettings", &[json!({"requireApiKey": false})])
        .unwrap()
        .unwrap();
    db.call(
        "createCombo",
        &[json!({"name": "team", "models": ["openai/gpt-4o"]})],
    )
    .unwrap()
    .unwrap();
    for body in [
        r#"{"model":"gpt-4o"}"#,
        r#"{"model":"team"}"#,
        r#"{"model":5}"#,
        "null",
    ] {
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440")
            .body(Body::from(body))
            .unwrap();
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        request
            .extensions_mut()
            .insert(peer_context("127.0.0.1", false));
        let response = handle("POST /v1/chat/completions", HashMap::new(), request).await;
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        assert_eq!(
            (status, std::str::from_utf8(&bytes).unwrap()),
            PROXIED,
            "{body}"
        );
    }
    nr_db::runtime::reset();
}

#[tokio::test]
async fn no_database_goes_to_the_original() {
    let (status, body) = post(None, &[], "{}").await;
    assert_eq!((status, body.as_str()), PROXIED);
}

// ---- Standalone (ADR-055) ----------------------------------------------------

const REMOTE_401: &str = r#"{"error":"API key required for remote API access"}"#;

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_provider_overrides_routes() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&temp));
    let path = "/api/providers/claude/overrides";
    let answer = standalone_send(Some(db.clone()), "GET", path, "127.0.0.1", "").await;
    assert_eq!(answer.0, 200, "{}", answer.1);
    let body: Value = serde_json::from_str(&answer.1).unwrap();
    assert!(
        body["builtinHeaders"]
            .as_object()
            .is_some_and(|h| !h.is_empty())
    );
    let alias = standalone_send(
        Some(db.clone()),
        "GET",
        "/api/providers/cc/overrides",
        "127.0.0.1",
        "",
    )
    .await;
    assert_eq!(answer, alias);
    let saved = |db: &Arc<Database>| {
        db.call("getSettings", &[]).unwrap().unwrap()["providerOverrides"]["claude"].clone()
    };
    // (payload, status, the answer's headers, the saved headers)
    for (payload, status, shown, stored) in [
        (r#"{"headers":{"Authorization":"fake"}}"#, 400, None, None),
        (r#"{"headers":{"X-Token":"[REDACTED]"}}"#, 400, None, None),
        (
            r#"{"headers":{"X-Test":"value","X-Token":"fake-secret"}}"#,
            200,
            Some(json!({"X-Test":"value","X-Token":"[REDACTED]"})),
            Some(json!({"X-Test":"value","X-Token":"fake-secret"})),
        ),
        // The form is filled from GET: the placeholder keeps the saved value.
        (
            r#"{"headers":{"X-Test":"new","X-Token":"[REDACTED]"}}"#,
            200,
            Some(json!({"X-Test":"new","X-Token":"[REDACTED]"})),
            Some(json!({"X-Test":"new","X-Token":"fake-secret"})),
        ),
        (r#"{"headers":{}}"#, 200, Some(json!({})), None),
    ] {
        let answer = standalone_send(Some(db.clone()), "PUT", path, "127.0.0.1", payload).await;
        assert_eq!(answer.0, status, "{}", answer.1);
        assert!(!answer.1.contains("fake-secret"));
        if let Some(shown) = shown {
            let body: Value = serde_json::from_str(&answer.1).unwrap();
            assert_eq!(body["headers"], shown);
        }
        assert_eq!(saved(&db).get("headers").cloned(), stored, "{payload}");
    }
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_providers_client_route() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&temp));
    for (name, active) in [("a", true), ("b", false)] {
        db.call("createProviderConnection", &[json!({"provider":"glm","authType":"apikey","name":name,"isActive":active,"apiKey":"fake-only"})]).unwrap().unwrap();
    }
    let answer = standalone_send(
        Some(db.clone()),
        "GET",
        "/api/providers/client?page=1&pageSize=20&accountStatus=active&sort=priority&provider=glm",
        "127.0.0.1",
        "",
    )
    .await;
    assert_eq!(answer.0, 200, "{}", answer.1);
    let result: Value = serde_json::from_str(&answer.1).unwrap();
    assert_eq!(result["pagination"]["total"], 1);
    assert_eq!(result["totals"]["providerFilteredConnections"], 2);
    assert_eq!(result["connections"].as_array().unwrap().len(), 1);
    assert!(!answer.1.contains("fake-only"));
    nr_db::runtime::reset();
}

#[tokio::test]
async fn standalone_answers_a_remote_chat_with_401_before_the_body() {
    for path in ["/v1/chat/completions", "/v1/messages", "/v1/responses"] {
        for method in ["POST", "OPTIONS"] {
            let answer = standalone_send(None, method, path, "203.0.113.7", "not json").await;
            assert_eq!(
                (answer.0, answer.1.as_str()),
                (401, REMOTE_401),
                "{method} {path}"
            );
        }
    }
}

#[tokio::test]
async fn standalone_answers_an_unported_route_with_501_without_the_query() {
    for peer in ["127.0.0.1", "203.0.113.7"] {
        let answer = standalone_send(
            None,
            "GET",
            "/api/translator/load?key=fake-query-value",
            peer,
            "",
        )
        .await;
        // The pages show `error` as it is, so it is text.
        let body: Value = serde_json::from_str(&answer.1).unwrap();
        let told = "Not available in the Rust server yet: GET /api/translator/load";
        assert_eq!((answer.0, &body["error"]), (501, &json!(told)));
        assert!(!answer.1.contains("fake-query-value"), "{}", answer.1);
    }
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_runs_the_rust_chat_path_and_reports_the_refusal() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&temp));
    db.call("updateSettings", &[json!({"requireApiKey": false})])
        .unwrap()
        .unwrap();
    // No NR_RUST_CHAT: the reason comes from past the switch.
    let send = async |body: &str| {
        let path = "/v1/chat/completions";
        standalone_send(Some(Arc::clone(&db)), "POST", path, "127.0.0.1", body).await
    };
    // A provider that needs no account is served by the original, not yet by Rust.
    let answer = send(r#"{"model":"opencode/big-pickle"}"#).await;
    assert_gap(&answer, "not ported in standalone mode: ");
    assert!(!answer.1.contains("disabled"), "{}", answer.1);
    // One that has no account gets the original's 404.
    let answer = send(r#"{"model":"gpt-4o"}"#).await;
    assert_eq!(answer.0, 404, "{}", answer.1);
    let told = "No active credentials for provider: openai";
    assert!(answer.1.contains(told), "{}", answer.1);
    nr_db::runtime::reset();
}

// ---- Locality admission (dashboardGuard parity) -------------------------------
// The tests below need no database: the guard answers before any body parse or DB
// read, and the fallback (no `Original` extension) is the bare 500 the suite reads
// as "the original owns this request".

fn guard_request(
    headers: &[(&str, &str)],
    peer: Option<crate::peer::PeerContext>,
    body: &'static str,
) -> Request {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20440");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let mut request = builder.body(Body::from(body)).unwrap();
    if let Some(peer) = peer {
        request.extensions_mut().insert(peer);
    }
    request
}

#[tokio::test]
async fn a_request_without_a_peer_context_goes_to_the_original() {
    // In the deployed front door `peer::normalize_request` puts a PeerContext on
    // every real connection; a request without one has no peer proof and must not be
    // answered by Rust.
    let request = guard_request(&[], None, r#"{"model":"gpt-4o"}"#);
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
}

#[test]
fn a_remote_peer_goes_to_the_original_even_with_a_loopback_origin() {
    // A plain test that drives its own runtime: the process-wide database turn is held
    // around `block_on`, never across an await point.
    let _turn = crate::db::take_turn();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (status, body) = runtime.block_on(async {
        let temp = tempfile::tempdir().unwrap();
        let db = Arc::new(database(&temp));
        // The database extension is present, so a fallback here can only come from the
        // guard: the remote peer is denied despite the loopback Origin it claims.
        let mut request = guard_request(
            &[("origin", "http://127.0.0.1:5173")],
            Some(peer_context("203.0.113.9", false)),
            r#"{"model":"gpt-4o"}"#,
        );
        request.extensions_mut().insert(Some(Arc::clone(&db)));
        let answer = handle("POST /v1/chat/completions", HashMap::new(), request).await;
        let answer = outcome(answer).await;
        nr_db::runtime::reset();
        answer
    });
    assert_eq!((status, body.as_str()), PROXIED);
}

#[tokio::test]
async fn a_loopback_proxy_hop_goes_to_the_original() {
    // Loopback TCP but through a proxy: exactly the shape the Node middleware reads
    // as remote (custom-server.js stamps x-9r-via-proxy=1).
    let request = guard_request(
        &[],
        Some(peer_context("127.0.0.1", true)),
        r#"{"model":"gpt-4o"}"#,
    );
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
    // A loopback peer claiming the proxy's XFF view is remote the same way.
    let forwarded = guard_request(
        &[("x-forwarded-for", "203.0.113.9")],
        Some(peer_context("127.0.0.1", true)),
        r#"{"model":"gpt-4o"}"#,
    );
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), forwarded).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
}

#[tokio::test]
async fn a_loopback_peer_with_a_hostile_origin_goes_to_the_original() {
    for origin in [
        "https://evil.example",
        "http://localhost.evil.example:8443",
        "not-a-url",
    ] {
        let request = guard_request(
            &[("origin", origin)],
            Some(peer_context("127.0.0.1", false)),
            r#"{"model":"gpt-4o"}"#,
        );
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
        assert_eq!((status, body.as_str()), PROXIED, "origin={origin}");
    }
}

#[tokio::test]
async fn duplicate_origin_values_are_never_local() {
    // The hostile duplicate rides behind a loopback first value: reading only the
    // first value (or the merged view) must not admit the request. Both orders are
    // the shapes a raw HTTP/1.1 client can send.
    for first in ["http://127.0.0.1:5173", "https://evil.example"] {
        let second = if first == "https://evil.example" {
            "http://127.0.0.1:5173"
        } else {
            "https://evil.example"
        };
        let mut request = Request::builder()
            .method("POST")
            .uri("/v1/chat/completions")
            .header("host", "127.0.0.1:20440")
            .header("origin", first)
            .header("origin", second)
            .body(Body::from(r#"{"model":"gpt-4o"}"#))
            .unwrap();
        request
            .extensions_mut()
            .insert(peer_context("127.0.0.1", false));
        let (status, body) =
            outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
        assert_eq!((status, body.as_str()), PROXIED, "first={first}");
    }
}

#[tokio::test]
async fn an_unreadable_origin_value_is_never_local() {
    // obs-text bytes fail `to_str`: guard_headers would skip the value and the guard
    // would classify the request as having no Origin at all — the admission must fail
    // closed instead, even when the unreadable value looks loopback-shaped.
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20440")
        .header(
            "origin",
            axum::http::HeaderValue::from_bytes(&b"http://127.0.0.1:5173/\xff"[..]).unwrap(),
        )
        .body(Body::from(r#"{"model":"gpt-4o"}"#))
        .unwrap();
    request
        .extensions_mut()
        .insert(peer_context("127.0.0.1", false));
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), request).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
}

#[tokio::test]
async fn forged_proof_headers_cannot_make_a_remote_request_local() {
    // The guard reads the stamps from the PeerContext, never from the client: the
    // forged loopback proof of a remote peer is overwritten and still denied.
    let forged = guard_request(
        &[
            ("x-9r-real-ip", "127.0.0.1"),
            ("x-9r-peer-token", &"a".repeat(48)),
        ],
        Some(peer_context("203.0.113.9", false)),
        r#"{"model":"gpt-4o"}"#,
    );
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), forged).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
    // A forged proxy marker on a direct local peer can only deny, never admit: the
    // guard conservatively reads the request as remote and hands it to the original.
    let marked = guard_request(
        &[("x-9r-via-proxy", "1")],
        Some(peer_context("127.0.0.1", false)),
        r#"{"model":"gpt-4o"}"#,
    );
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), marked).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
}

#[tokio::test]
async fn options_preflight_is_admitted_only_for_a_local_peer() {
    // Local preflight keeps the permissive CORS answer.
    let local = guard_request(&[], Some(peer_context("127.0.0.1", false)), "");
    let response = handle("OPTIONS /v1/chat/completions", HashMap::new(), local).await;
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .and_then(|value| value.to_str().ok()),
        Some("*")
    );
    // Remote and proof-less preflights reach the original instead: its middleware
    // answers them (401 for a remote peer), never the Rust CORS branch.
    for peer in [
        None,
        Some(peer_context("203.0.113.9", false)),
        Some(peer_context("127.0.0.1", true)),
    ] {
        let request = guard_request(&[], peer, "");
        let (status, body) =
            outcome(handle("OPTIONS /v1/chat/completions", HashMap::new(), request).await).await;
        assert_eq!((status, body.as_str()), PROXIED);
    }
}

#[tokio::test]
async fn malformed_json_still_reaches_the_rust_400_only_when_local() {
    // Local: the 400 before any auth logic is unchanged.
    let local = guard_request(&[], Some(peer_context("127.0.0.1", false)), "not json {");
    let response = handle("POST /v1/chat/completions", HashMap::new(), local).await;
    assert_eq!(response.status().as_u16(), 400);
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(body.contains("Invalid JSON body"), "{body}");
    // Remote: the guard fires before the parse, so the original owns the answer.
    let remote = guard_request(&[], Some(peer_context("203.0.113.9", false)), "not json {");
    let (status, body) =
        outcome(handle("POST /v1/chat/completions", HashMap::new(), remote).await).await;
    assert_eq!((status, body.as_str()), PROXIED);
}
