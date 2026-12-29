//! What the tests of the chat path share: requests, databases and fake providers.

use super::*;
use axum::body::Bytes;
use axum::extract::State;
use futures_util::StreamExt;
use std::sync::Mutex;
use std::time::Duration;

#[path = "nr_chat_tests_combo.rs"]
mod combo;
#[path = "nr_chat_tests_guard.rs"]
mod guard;
#[path = "nr_chat_tests_live.rs"]
mod live;
#[path = "nr_chat_tests_logins.rs"]
mod logins;
#[path = "nr_chat_tests_stream.rs"]
mod stream;

async fn post(database: Option<Database>, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20440");
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let mut request = builder.body(Body::from(body.to_owned())).unwrap();
    request.extensions_mut().insert(database.map(Arc::new));
    request
        .extensions_mut()
        .insert(peer_context("127.0.0.1", false));
    let response = handle("POST /v1/chat/completions", HashMap::new(), request).await;
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

pub(super) fn database(temp: &tempfile::TempDir) -> Database {
    Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap()
}

/// The PeerContext `peer::normalize_request` derives for a real connection on the
/// front door's listener. Tests that exercise the production `handle` entry must
/// present one, exactly as the wired middleware does for every HTTP request.
fn peer_context(ip: &str, via_proxy: bool) -> crate::peer::PeerContext {
    let tcp_peer: std::net::SocketAddr = if ip.contains(':') {
        format!("[{ip}]:51000").parse().unwrap()
    } else {
        format!("{ip}:51000").parse().unwrap()
    };
    crate::peer::PeerContext {
        tcp_peer,
        effective_client_ip: ip.to_owned(),
        via_proxy,
    }
}

// Without an `Original` extension a fallback answers a bare 500 with an empty body: the
// tests read that as "proxied to Node".
const PROXIED: (u16, &str) = (500, "");

/// One request through the generated router with a standalone `Original`, as `serve`
/// wires it.
async fn standalone_send(
    database: Option<Arc<Database>>,
    method: &str,
    uri: &str,
    peer: &str,
    body: &str,
) -> (u16, String) {
    use tower::ServiceExt;
    let original = Original::standalone();
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1:20440")
        .body(Body::from(body.to_owned()))
        .unwrap();
    request.extensions_mut().insert(original.clone());
    request.extensions_mut().insert(database);
    request.extensions_mut().insert(peer_context(peer, false));
    let router = crate::units::router().with_state(original);
    outcome(router.oneshot(request).await.unwrap()).await
}

fn assert_gap(answer: &(u16, String), reason: &str) {
    assert_eq!(answer.0, 501, "{}", answer.1);
    let body: Value = serde_json::from_str(&answer.1).unwrap();
    assert_eq!(body["error"]["type"], "not_implemented");
    assert_eq!(body["error"]["code"], "rust_port_gap");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(message.contains(reason), "{message}");
}

/// Status first, then the body: `into_body` consumes the response.
async fn outcome(response: Response) -> (u16, String) {
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn handle_with(
    route: &str,
    params: HashMap<String, String>,
    req: Request,
    enabled: bool,
    env_proxy: bool,
) -> Response {
    handle_switched(route, params, req, enabled, env_proxy, false).await
}

// ---- Codex login over HTTP, against a fake OpenAI ----

fn paths(seen: &Seen) -> Vec<String> {
    let seen = seen.lock().unwrap();
    seen.iter()
        .map(|row| row["path"].as_str().unwrap().to_owned())
        .collect()
}

type Seen = Arc<Mutex<Vec<Value>>>;
pub(super) const PROVIDER: &str = "openai-compatible-live";
const FAKE_KEY: &str = "sk-fake-live-test";
const NODE_PREFIX: &str = "live";

async fn upstream_answer(
    State((seen, status, body)): State<(Seen, u16, String)>,
    headers: axum::http::HeaderMap,
    uri: axum::http::Uri,
    payload: axum::body::Bytes,
) -> Response {
    seen.lock().unwrap().push(json!({
        "path": uri.path(),
        "authorization": headers.get("authorization").and_then(|v| v.to_str().ok()),
        "x-test": headers.get("x-test").and_then(|v| v.to_str().ok()),
        "body": String::from_utf8_lossy(&payload),
    }));
    Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(body))
        .unwrap()
}

/// A fake provider on 127.0.0.1 answering every request with `status` and `body`.
async fn fake_upstream(status: u16, body: &str) -> (String, Seen) {
    let seen: Seen = Arc::default();
    let app = axum::Router::new().fallback(upstream_answer).with_state((
        Arc::clone(&seen),
        status,
        body.to_owned(),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (format!("http://{address}"), seen)
}

/// A listener that drops every connection without answering.
async fn closing_upstream() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            drop(socket);
        }
    });
    format!("http://{address}")
}

fn completion() -> String {
    json!({
        "id": "chatcmpl-live",
        "object": "chat.completion",
        "model": "gpt-test",
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": "hello from upstream"},
            "finish_reason": "stop",
        }],
        "usage": {"prompt_tokens": 3, "completion_tokens": 4, "total_tokens": 7},
    })
    .to_string()
}

/// A temp database with `requireApiKey` off and one API-key connection for `provider`.
pub(super) fn live_database(
    temp: &tempfile::TempDir,
    provider: &str,
    base: &str,
    extra_specific: Value,
) -> (Arc<Database>, String) {
    let db = Arc::new(database(temp));
    // settingsRepo.js:52 leaves rtkEnabled at its default (true): the gate admits a body
    // without tool results, where RTK is a no-op.
    db.call("updateSettings", &[json!({"requireApiKey": false})])
        .unwrap()
        .unwrap();
    let mut specific = json!({"baseUrl": format!("{base}/v1")});
    if let (Some(target), Some(extra)) = (specific.as_object_mut(), extra_specific.as_object()) {
        for (key, value) in extra {
            target.insert(key.clone(), value.clone());
        }
    }
    let created = db
        .call(
            "createProviderConnection",
            &[json!({
                "provider": provider,
                "authType": "apikey",
                "name": "live-test",
                "apiKey": FAKE_KEY,
                "isActive": true,
                "providerSpecificData": specific,
            })],
        )
        .unwrap()
        .unwrap();
    let id = created["id"].as_str().unwrap().to_owned();
    // model.js:45-48: an openai-compatible node maps the client prefix to the provider id.
    if provider.starts_with("openai-compatible-") {
        db.call(
            "createProviderNode",
            &[json!({
                "id": provider,
                "type": "openai-compatible",
                "name": "live",
                "prefix": NODE_PREFIX,
                "apiType": "chat",
                "baseUrl": format!("{base}/v1"),
            })],
        )
        .unwrap()
        .unwrap();
    }
    (db, id)
}

fn connection(db: &Database, id: &str) -> Value {
    db.call("getProviderConnectionById", &[json!(id)])
        .unwrap()
        .unwrap()
}

fn usage_rows(db: &Database) -> usize {
    db.call("getUsageHistory", &[json!({})])
        .unwrap()
        .unwrap()
        .as_array()
        .map_or(0, Vec::len)
}

pub(super) fn usage_history(db: &Database) -> Vec<Value> {
    db.call("getUsageHistory", &[json!({})])
        .unwrap()
        .unwrap()
        .as_array()
        .cloned()
        .unwrap_or_default()
}

async fn post_live(db: &Arc<Database>, enabled: bool, body: Value) -> (u16, String) {
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/chat/completions")
        .header("host", "127.0.0.1:20440")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(Some(Arc::clone(db)));
    let response = handle_with(
        "POST /v1/chat/completions",
        HashMap::new(),
        request,
        enabled,
        false,
    )
    .await;
    let status = response.status().as_u16();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

/// The client model: the node prefix for an openai-compatible provider (model.js:45-48),
/// else `provider/model`.
fn chat_body(provider: &str) -> Value {
    let prefix = if provider.starts_with("openai-compatible-") {
        NODE_PREFIX
    } else {
        provider
    };
    json!({
        "model": format!("{prefix}/gpt-test"),
        "messages": [{"role": "user", "content": "hi"}],
        "stream": false,
    })
}

/// The fields the round-robin selection writes (auth.js:150-175).
fn selection_state(row: &Value) -> Value {
    json!([row["lastUsedAt"], row["consecutiveUseCount"]])
}

/// A fake SSE upstream: `first` bytes at once, `second` after `gap_ms` more. The
/// nr_chat_live.rs test helper, copied because that module is `pub(super)` and its tests
/// are private.
async fn sse_upstream(first: String, second: String, gap_ms: u64) -> String {
    let app = axum::Router::new()
        .fallback(sse_answer)
        .with_state((first, second, gap_ms));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{address}")
}

async fn sse_answer(State((first, second, gap_ms)): State<(String, String, u64)>) -> Response {
    let stream = futures_util::stream::unfold(
        (vec![first, second], 0u8, gap_ms),
        |(mut chunks, step, gap_ms)| async move {
            match step {
                0 => {
                    let chunk = chunks.remove(0);
                    Some((
                        Ok::<Bytes, std::convert::Infallible>(Bytes::from(chunk)),
                        (chunks, 1, gap_ms),
                    ))
                }
                1 => {
                    tokio::time::sleep(Duration::from_millis(gap_ms)).await;
                    let chunk = chunks.remove(0);
                    Some((Ok(Bytes::from(chunk)), (chunks, 2, gap_ms)))
                }
                _ => None,
            }
        },
    );
    (
        StatusCode::OK,
        [("content-type", "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}
