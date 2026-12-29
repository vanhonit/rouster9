//! Accounts with a login: renewing it for a chat, the quota page and the Test button.

use super::*;

/// The login server and the Codex backend: only `new-at` is accepted by the backend.
async fn fake_openai(
    State(seen): State<Seen>,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    payload: Bytes,
) -> Response {
    let token = headers.get("authorization").and_then(|v| v.to_str().ok());
    let body: Value = serde_json::from_slice(&payload).unwrap_or(Value::Null);
    // Each answer has its own token count: usageRepo.js:259-281 drops a row that equals
    // another one of the same millisecond.
    let input_tokens = {
        let mut seen = seen.lock().unwrap();
        seen.push(json!({
            "path": uri.path(), "authorization": token, "refresh": body["refresh_token"],
        }));
        7 + seen.len()
    };
    let (status, kind, text) = if uri.path() == "/oauth/token" {
        // Long enough for the other request of a pair to arrive.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let fresh =
            json!({"access_token": "new-at", "refresh_token": "new-rt", "expires_in": 864_000});
        (200, "application/json", fresh.to_string())
    } else if uri.path() == QUOTA && token == Some("Bearer new-at") {
        let quota =
            json!({"plan_type": "plus", "rate_limit": {"primary_window": {"used_percent": 25}}});
        (200, "application/json", quota.to_string())
    } else if matches!(token, Some("Bearer new-at" | "Bearer signed-in-at")) {
        let events = [
            json!({"type": "response.created", "response": {"id": "resp_1"}}),
            json!({"type": "response.output_text.delta", "output_index": 0, "item_id": "m", "delta": "hello codex"}),
            json!({"type": "response.output_item.done", "output_index": 0, "item": {"type": "message", "id": "m", "role": "assistant", "content": [{"type": "output_text", "text": "hello codex"}]}}),
            json!({"type": "response.completed", "response": {"id": "resp_1", "status": "completed", "usage": {"input_tokens": input_tokens, "output_tokens": 3, "total_tokens": input_tokens + 3}}}),
        ];
        let text = events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect();
        (200, "text/event-stream", text)
    } else {
        (
            401,
            "application/json",
            r#"{"detail":"expired"}"#.to_owned(),
        )
    };
    Response::builder()
        .status(status)
        .header("content-type", kind)
        .body(Body::from(text))
        .unwrap()
}

async fn codex_setup(
    temp: &tempfile::TempDir,
    token: &str,
    expires_at: &str,
) -> (Arc<Database>, String, Seen) {
    let seen: Seen = Arc::default();
    let app = axum::Router::new()
        .fallback(fake_openai)
        .with_state(Arc::clone(&seen));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = Some(format!("http://{address}"));
    let db = Arc::new(database(temp));
    let call = |name: &str, value: Value| db.call(name, &[value]).unwrap().unwrap();
    call("updateSettings", json!({"requireApiKey": false}));
    let row = call(
        "createProviderConnection",
        json!({
            "provider": "codex", "authType": "oauth", "email": "a@example.test",
            "accessToken": "old-at", "refreshToken": token, "isActive": true,
            "expiresAt": expires_at, "lastRefreshAt": iso_now(),
        }),
    );
    let id = row["id"].as_str().unwrap().to_owned();
    (db, id, seen)
}

/// Now, in a form the stored timestamps use.
fn iso_now() -> String {
    nr_db::js::iso_string(now_ms() as i64)
}

async fn post_codex(db: &Arc<Database>, stream: bool, logins: bool) -> (u16, String) {
    let body = json!({
        "model": "codex/gpt-6-astra", "stream": stream,
        "messages": [{"role": "user", "content": "hi"}],
    });
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20440")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(Some(Arc::clone(db)));
    let route = "POST /v1/chat/completions";
    outcome(handle_switched(route, HashMap::new(), request, true, false, logins).await).await
}

const LOGIN: &str = "/oauth/token";
const BACKEND: &str = "/backend-api/codex/responses";
const QUOTA: &str = "/backend-api/wham/usage";

fn assert_saved(db: &Database, id: &str) {
    let row = connection(db, id);
    assert_eq!(row["accessToken"], "new-at");
    assert_eq!(row["refreshToken"], "new-rt");
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn codex_refreshes_an_expired_login_once_for_two_requests() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, id, seen) = codex_setup(&temp, "old-rt", "2020-01-01T00:00:00.000Z").await;
    // Not the owner of the login: nothing is sent.
    let refused = post_codex(&db, true, false).await;
    assert_eq!((refused.0, refused.1.as_str()), PROXIED);
    assert!(paths(&seen).is_empty());

    let (first, second) = tokio::join!(post_codex(&db, true, true), post_codex(&db, false, true));
    for (status, body) in [&first, &second] {
        assert_eq!(*status, 200, "{body}");
        assert!(body.contains("hello codex"), "{body}");
    }
    assert_eq!(paths(&seen), [LOGIN, BACKEND, BACKEND]);
    assert_eq!(seen.lock().unwrap()[0]["refresh"], "old-rt");
    assert_saved(&db, &id);
    // The saved login serves the next request without another refresh.
    assert_eq!(post_codex(&db, true, true).await.0, 200);
    assert_eq!(paths(&seen).iter().filter(|path| *path == LOGIN).count(), 1);
    assert_eq!(usage_rows(&db), 3);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

/// The quota page and a chat may need a new token at the same moment; the old one is spent once.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quota_and_chat_renew_an_expired_login_once() {
    use crate::units::nr_quota::tests::get;
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, id, seen) = codex_setup(&temp, "quota-rt", "2020-01-01T00:00:00.000Z").await;
    // Not the owner of the login: nothing is sent.
    assert_eq!(get(&db, &id, false).await.0, 500);
    assert!(paths(&seen).is_empty());

    let (first, chat, second) = tokio::join!(
        get(&db, &id, true),
        post_codex(&db, true, true),
        get(&db, &id, true)
    );
    assert_eq!(chat.0, 200, "{}", chat.1);
    for (status, quota) in [&first, &second] {
        assert_eq!(*status, 200, "{quota}");
        assert_eq!(quota["quotas"]["session"]["remaining"], 75);
    }
    let logins = || paths(&seen).iter().filter(|path| *path == LOGIN).count();
    assert_eq!(logins(), 1);
    assert_saved(&db, &id);
    assert_eq!(get(&db, &id, true).await.0, 200);
    assert_eq!(logins(), 1);
    assert_eq!(get(&db, "none", true).await.0, 404);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

/// The saved time says the token is good, the provider says it is not: one renewal, one retry.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quota_renews_a_login_the_provider_refuses() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, id, seen) = codex_setup(&temp, "refused-rt", "2099-01-01T00:00:00.000Z").await;
    let (status, quota) = crate::units::nr_quota::tests::get(&db, &id, true).await;
    assert_eq!((status, &quota["plan"]), (200, &json!("plus")));
    assert_eq!(paths(&seen), [QUOTA, LOGIN, QUOTA]);
    assert_saved(&db, &id);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn claude_quota_live_refresh() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let db = Arc::new(database(&temp));
    let seen: Seen = Arc::default();
    let log = seen.clone();
    let app = axum::Router::new().fallback(move |req: Request| {
            let log = log.clone();
            async move {
                let path = req.uri().path().to_owned();
                let auth = req.headers().get("authorization").and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
                log.lock().unwrap().push(json!({"path": path, "auth": auth}));
                match path.as_str() {
                    "/v1/oauth/token" => (StatusCode::OK, axum::Json(json!({"access_token":"new-claude-at","refresh_token":"new-claude-rt","expires_in":86400}))),
                    "/api/oauth/usage" if auth == "Bearer new-claude-at" => (StatusCode::OK, axum::Json(json!({"five_hour":{"utilization":25}}))),
                    _ => (StatusCode::UNAUTHORIZED, axum::Json(json!({"error":"expired"}))),
                }
            }
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = Some(format!("http://{address}"));
    let row = db.call("createProviderConnection", &[json!({"provider":"claude","authType":"oauth","accessToken":"old-claude-at","refreshToken":"quota-test-claude-rt","expiresAt":"2099-01-01T00:00:00.000Z","isActive":true})]).unwrap().unwrap();
    let id = row["id"].as_str().unwrap();
    let answer = crate::units::nr_quota::tests::get(&db, id, true).await;
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    server.abort();
    let saved = connection(&db, id);
    nr_db::runtime::reset();
    assert_eq!(answer.0, 200, "{}", answer.1);
    assert_eq!(answer.1["quotas"]["session (5h)"]["remaining"], 75);
    assert_eq!(
        paths(&seen),
        ["/api/oauth/usage", "/v1/oauth/token", "/api/oauth/usage"]
    );
    assert_eq!(saved["accessToken"], "new-claude-at");
    assert_eq!(saved["refreshToken"], "new-claude-rt");
}

/// The Test button: a login the provider refuses is renewed once, saved and marked as working.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn testing_a_login_renews_it_once() {
    use crate::units::nr_probe::tests::ask;
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, id, seen) = codex_setup(&temp, "probe-rt", "2099-01-01T00:00:00.000Z").await;
    let url = format!("/api/providers/{id}/test");
    let good = |refreshed| json!({"valid": true, "error": null, "refreshed": refreshed});
    assert_eq!(ask(&db, "POST", &url).await, (200, good(true)));
    assert_eq!(paths(&seen), [BACKEND, LOGIN, BACKEND]);
    assert_saved(&db, &id);
    assert_eq!(ask(&db, "POST", &url).await, (200, good(false)));
    assert_eq!(paths(&seen).iter().filter(|path| *path == LOGIN).count(), 1);
    let row = db
        .call("getProviderConnectionById", &[json!(id)])
        .unwrap()
        .unwrap();
    assert_eq!(row["testStatus"], "active");
    assert_eq!(ask(&db, "POST", "/api/providers/none/test").await.0, 404);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

/// Browser sign-in, then a chat with the account it saved: no refresh, the new token is used.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn codex_chats_with_an_account_from_the_browser_sign_in() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, old, seen) = codex_setup(&temp, "unused-rt", &iso_now()).await;
    db.call("deleteProviderConnection", &[json!(old)])
        .unwrap()
        .unwrap();
    let id = crate::units::nr_oauth::tests::connect(&db).await;
    assert_eq!(connection(&db, &id)["accessToken"], "signed-in-at");
    let (status, body) = post_codex(&db, true, true).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hello codex"), "{body}");
    assert_eq!(paths(&seen), [BACKEND]);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

/// What the Codex CLI sends to `/v1/responses`, answered in its own event format.
#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_codex_cli_is_served_on_v1_responses() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, id, seen) = codex_setup(&temp, "old-rt-cli", "2099-01-01T00:00:00.000Z").await;
    let body = json!({
        "model": "codex/gpt-6-astra", "stream": true, "store": false,
        "instructions": "Be short.", "tool_choice": "auto", "parallel_tool_calls": true,
        "reasoning": {"effort": "high", "summary": "auto"},
        "include": ["reasoning.encrypted_content"],
        "input": [{"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]}],
        "tools": [
            {"type": "function", "name": "shell", "parameters": {"type": "object", "properties": {}}},
            {"type": "web_search"},
        ],
    });
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/responses")
        .header("host", "127.0.0.1:20440")
        .header("user-agent", "codex_cli_rs/0.130.0 (Mac OS 26.0; arm64)")
        .header("originator", "codex_cli_rs")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(Some(Arc::clone(&db)));
    let route = "POST /v1/responses";
    let (status, body) =
        outcome(handle_switched(route, HashMap::new(), request, true, false, true).await).await;
    assert_eq!(status, 200, "{body}");
    for part in [
        "event: response.output_text.delta",
        "hello codex",
        "event: response.completed",
    ] {
        assert!(body.contains(part), "{part}: {body}");
    }
    assert!(!body.contains("response.failed"), "{body}");
    assert_eq!(paths(&seen), [BACKEND, LOGIN, BACKEND]);
    assert_saved(&db, &id);
    assert_eq!(usage_rows(&db), 1);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

#[expect(
    clippy::await_holding_lock,
    reason = "nr_db runtime state is process-wide"
)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_refreshes_after_a_401_and_saves_the_new_login() {
    let _turn = crate::db::take_turn();
    let temp = tempfile::tempdir().unwrap();
    let (db, id, seen) = codex_setup(&temp, "old-rt-401", "2099-01-01T00:00:00.000Z").await;
    let (status, body) = post_codex(&db, true, true).await;
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("hello codex"), "{body}");
    assert_eq!(paths(&seen), [BACKEND, LOGIN, BACKEND]);
    assert_saved(&db, &id);
    *nr_chat_live::tests_redirect::TARGET.lock().unwrap() = None;
    nr_db::runtime::reset();
}

// ---- Combos ----
