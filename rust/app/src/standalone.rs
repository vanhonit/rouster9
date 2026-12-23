//! Who may reach the chat path, and what standalone (ADR-055) answers when no Rust handler
//! takes a request. It lives outside `units/` because `units/mod.rs` is generated and keeps
//! its modules private.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use nr_auth::guard::{self, Decision, GuardEnv, GuardRequest};
use serde_json::Value;

use crate::db::Database;
use crate::guard_inputs;
use crate::original;
use crate::peer::{self, PeerContext};

/// src/proxy.js:29: the original clears the mimo login cookie it does not accept.
const CLEAR_MIMO_COOKIE: &str = "9r_mimo_login=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0";

/// The owned request view the blocking guard task reads.
struct GuardInput {
    method: String,
    path: String,
    url: String,
    query_key: Option<String>,
    headers: HashMap<String, String>,
    cookies: HashMap<String, String>,
}

/// The decision and `isAuthenticated`, which the mimo branch of src/proxy.js asks for.
struct Verdict {
    decision: Decision,
    authenticated: bool,
}

/// Runs `decide` on the process's real inputs. `None` (no session secret) admits nobody. A
/// failed settings read is `None` settings, as in the original's `loadSettings`: login is
/// then required. A failed key lookup is "not valid".
fn evaluate(input: &GuardInput, database: &Database) -> Option<Verdict> {
    let data_dir = database.data_dir();
    let jwt_secret = guard_inputs::jwt_secret(&data_dir)?;
    // An empty expected token never matches (`has_valid_cli_token` ignores empty headers).
    let cli_token =
        guard_inputs::cli_token(&nr_paths::Host::current(), &data_dir).unwrap_or_default();
    let settings = database
        .call("getSettings", &[])
        .and_then(Result::ok)
        .map(|row| guard_inputs::guard_settings(&row));
    let lookup = |key: &str| {
        matches!(
            database.call("validateApiKey", &[Value::String(key.to_owned())]),
            Some(Ok(Value::Bool(true)))
        )
    };
    let env = GuardEnv {
        cli_token: &cli_token,
        jwt_secret: &jwt_secret,
        now_sec: SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs(),
        api_key_lookup: &lookup,
    };
    let request = GuardRequest {
        method: &input.method,
        path: &input.path,
        url: &input.url,
        query_key: input.query_key.as_deref(),
        headers: &input.headers,
        cookies: &input.cookies,
        // Standalone requires NODE_ENV=production, so the Host fallback never applies.
        node_env_development: false,
        peer_token_env: Some(peer::generated_peer_token()),
    };
    Some(Verdict {
        decision: guard::decide(&request, settings.as_ref(), &env),
        authenticated: guard::is_authenticated(&request, settings.as_ref(), &env),
    })
}

fn json_refusal(status: StatusCode, body: String) -> Response {
    (status, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

/// The framework sends a same-origin middleware redirect as a relative location (measured by
/// rust/testkit/standalone-guard-diff.mjs). Every guard redirect targets the request's own
/// origin, so the client's Host header never reaches the answer.
fn relative_location(location: &str) -> Option<HeaderValue> {
    let uri = location.parse::<axum::http::Uri>().ok()?;
    HeaderValue::try_from(uri.path_and_query()?.as_str()).ok()
}

/// src/proxy.js `config.matcher`: the only paths the original's middleware does not see.
fn outside_matcher(path: &str) -> bool {
    ["/_next/static", "/_next/image", "/favicon.ico"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

/// The original's middleware (`src/proxy.js`, `src/dashboardGuard.js`) in front of every
/// route and of the 501 port gap. It fails closed: a request it cannot judge is refused.
/// `peer::normalize` strips every client `x-9r-*` header, so a CLI token never arrives here
/// and is not accepted yet.
pub(crate) async fn guard_request(mut req: Request, next: Next) -> Response {
    let path = req.uri().path().to_owned();
    if outside_matcher(&path) {
        return next.run(req).await;
    }
    let mut headers = guard_headers(&req);
    if req.extensions().get::<PeerContext>().is_none() || !origin_admissible(&req) {
        // Unproven peer or an Origin the guard cannot read: never a local request.
        headers.insert("x-9r-via-proxy".to_owned(), "1".to_owned());
    }
    let Some(host) = headers.get("host").filter(|host| !host.is_empty()) else {
        return json_refusal(
            StatusCode::BAD_REQUEST,
            r#"{"error":"Host header required"}"#.to_owned(),
        );
    };
    let query = req.uri().query().unwrap_or("");
    let separator = if query.is_empty() { "" } else { "?" };
    let url = format!("http://{host}{path}{separator}{query}");
    let query_key = guard_inputs::query_value(query, "key");
    // Node joins repeated Cookie headers with "; ".
    let cookie_header = req
        .headers()
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .collect::<Vec<_>>()
        .join("; ");
    let input = GuardInput {
        method: req.method().as_str().to_owned(),
        path,
        url,
        query_key,
        headers,
        cookies: guard_inputs::parse_cookies(&cookie_header),
    };
    let database = req
        .extensions()
        .get::<Option<Arc<Database>>>()
        .cloned()
        .flatten();
    let verdict = match database {
        Some(database) => tokio::task::spawn_blocking(move || evaluate(&input, &database))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let Some(verdict) = verdict else {
        return json_refusal(
            StatusCode::INTERNAL_SERVER_ERROR,
            r#"{"error":"Access check unavailable"}"#.to_owned(),
        );
    };
    let mimo = guard_inputs::has_mimo_login_cookie(&cookie_header);
    if mimo && verdict.authenticated {
        return original::port_gap("the mimo login session proxy");
    }
    if mimo {
        // The original drops the cookie on the way past; the handlers must not see it.
        let kept = cookie_header
            .split(';')
            .map(str::trim)
            .filter(|pair| !guard_inputs::has_mimo_login_cookie(pair))
            .collect::<Vec<_>>()
            .join("; ");
        req.headers_mut().remove(header::COOKIE);
        if let Ok(kept) = HeaderValue::try_from(kept) {
            req.headers_mut().insert(header::COOKIE, kept);
        }
    }
    let mut response = match verdict.decision {
        Decision::Next => next.run(req).await,
        Decision::Json { status, body } => json_refusal(
            StatusCode::from_u16(status).unwrap_or(StatusCode::FORBIDDEN),
            body.to_owned(),
        ),
        Decision::Redirect { status, location } => match relative_location(&location) {
            Some(location) => (
                StatusCode::from_u16(status).unwrap_or(StatusCode::TEMPORARY_REDIRECT),
                [(header::LOCATION, location)],
            )
                .into_response(),
            None => StatusCode::BAD_REQUEST.into_response(),
        },
    };
    if mimo {
        response.headers_mut().append(
            header::SET_COOKIE,
            HeaderValue::from_static(CLEAR_MIMO_COOKIE),
        );
    }
    response
}

/// The header view `custom-server.js:66-72` would have stamped onto this request, built
/// without mutating it: a fallback must still forward the request untouched (original.rs
/// re-derives the same truth for the original via `fallback_ip_header`). The two proof
/// headers overwrite whatever the client sent — `peer::normalize` already stripped
/// client-supplied `x-9r-*` and forwarding headers, so the guard never reads a value the
/// client controlled.
fn guard_headers(req: &Request) -> HashMap<String, String> {
    let mut headers: HashMap<String, String> = HashMap::new();
    for (name, value) in req.headers() {
        if let Ok(value) = value.to_str() {
            headers
                .entry(name.as_str().to_owned())
                .or_insert_with(|| value.to_owned());
        }
    }
    if let Some(context) = req.extensions().get::<PeerContext>() {
        headers.insert(
            "x-9r-real-ip".to_owned(),
            context.effective_client_ip.clone(),
        );
        headers.insert(
            "x-9r-peer-token".to_owned(),
            peer::generated_peer_token().to_owned(),
        );
        if context.via_proxy {
            headers.insert("x-9r-via-proxy".to_owned(), "1".to_owned());
        }
    }
    headers
}

/// The admission guard reads one Origin value; a hostile client controls the raw bytes.
/// `guard_headers` keeps only the first convertible value per header, so two shapes slip
/// past it: a duplicate Origin whose first value is loopback masks the hostile one, and
/// an Origin value that is not valid visible ASCII (`to_str` fails) drops out entirely —
/// the guard would then read "no Origin" where the client sent a hostile one. Both are
/// fail-closed: more than one Origin value, or a present-but-unreadable one, is not a
/// request the guard may classify.
fn origin_admissible(req: &Request) -> bool {
    let mut values = req.headers().get_all("origin").iter();
    let Some(first) = values.next() else {
        return true;
    };
    if values.next().is_some() {
        return false;
    }
    first.to_str().is_ok()
}

/// dashboardGuard.js:127-139 `isLocalRequest` over the stamped view: only the front door's
/// own peer proof (a verified local PeerContext), no proxy marker, a loopback effective
/// client IP and — when an Origin is present — a loopback Origin URL. Requests without a
/// PeerContext have no proof and are not local: the rejection is explicit, not an
/// accident of the token mismatch, so no caller can reach the guard's classification
/// without the front door's middleware. `node_env_development` stays hard `false`:
/// the deployed front door and its child both run NODE_ENV=production, so the source's
/// `host`-header fallback is a development affordance this guard must not widen.
pub(crate) fn chat_local(req: &Request) -> bool {
    if req.extensions().get::<PeerContext>().is_none() {
        return false;
    }
    if !origin_admissible(req) {
        return false;
    }
    let headers = guard_headers(req);
    let cookies = HashMap::new();
    let request = GuardRequest {
        method: "",
        path: "",
        url: "",
        query_key: None,
        headers: &headers,
        cookies: &cookies,
        node_env_development: false,
        peer_token_env: Some(peer::generated_peer_token()),
    };
    guard::is_local_request(&request)
}

/// dashboardGuard.js: the original's answer to a remote LLM API call without access.
/// Standalone admits no remote caller, with or without a key.
pub(crate) fn remote_refusal() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::CONTENT_TYPE, "application/json")],
        serde_json::json!({"error": "API key required for remote API access"}).to_string(),
    )
        .into_response()
}

/// A method the router does not register, a route it does not know, or a unit switched to
/// `original`. The chat paths still refuse a remote caller with 401; everything else is a
/// 501 naming the method and path (never the query, which can carry `?key=`).
pub(crate) fn unrouted(req: &Request) -> Response {
    let method = req.method();
    let path = req.uri().path();
    let chat = matches!(
        path,
        "/v1/chat/completions" | "/v1/messages" | "/v1/responses"
    );
    if chat && (method == "POST" || method == "OPTIONS") && !chat_local(req) {
        return remote_refusal();
    }
    let what = format!("{method} {path}");
    if path.starts_with("/api/") && !path.starts_with("/api/v1") {
        return original::page_gap(&what);
    }
    original::port_gap(&what)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{Body, to_bytes};
    use axum::extract::ConnectInfo;
    use std::net::SocketAddr;
    use tower::ServiceExt;

    const LOCAL: &str = "127.0.0.1:50000";
    const REMOTE: &str = "203.0.113.7:50000";
    const UNAUTHORIZED: &str = r#"{"error":"Unauthorized"}"#;
    const LOCAL_ONLY: &str = r#"{"error":"Local only: CLI token required"}"#;
    const KEY_REQUIRED: &str = r#"{"error":"API key required for remote API access"}"#;

    struct Answer {
        status: u16,
        headers: axum::http::HeaderMap,
        body: String,
    }

    /// Runs `check` against the real app of a standalone process over a fresh database.
    fn with_app(check: impl AsyncFnOnce(Option<Arc<Database>>)) {
        let _turn = crate::db::take_turn();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let temp = tempfile::tempdir().unwrap();
            let directory = temp.path().to_string_lossy().into_owned();
            let database = Arc::new(Database::start_in(Some(directory)).unwrap());
            check(Some(database)).await;
            nr_db::runtime::reset();
        });
    }

    async fn send(
        database: &Option<Arc<Database>>,
        peer: &str,
        method: &str,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> Answer {
        let mut request = Request::builder().method(method).uri(uri);
        if !headers.iter().any(|(name, _)| *name == "host") {
            request = request.header("host", "127.0.0.1:20440");
        }
        for (name, value) in headers.iter().filter(|(_, value)| !value.is_empty()) {
            request = request.header(*name, *value);
        }
        let mut request = request.body(Body::empty()).unwrap();
        let peer: SocketAddr = peer.parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(peer));
        let app = crate::app(database.clone(), original::Original::standalone());
        let response = app.oneshot(request).await.unwrap();
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        Answer {
            status,
            headers,
            body: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    fn assert_answer(answer: &Answer, status: u16, body: &str, what: &str) {
        assert_eq!(
            (answer.status, answer.body.as_str()),
            (status, body),
            "{what}"
        );
    }

    fn now() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    fn cookie(secret: &str, issued_at: u64) -> String {
        let mut claims = serde_json::Map::new();
        claims.insert("authenticated".to_owned(), Value::Bool(true));
        let token =
            nr_auth::dashboard_session::create_dashboard_auth_token(secret, claims, issued_at)
                .unwrap();
        format!("auth_token={token}")
    }

    fn secret(database: &Option<Arc<Database>>) -> String {
        guard_inputs::jwt_secret(&database.as_ref().unwrap().data_dir()).unwrap()
    }

    #[test]
    fn a_protected_route_without_a_session_is_401_before_the_port_gap() {
        with_app(async |db| {
            for peer in [LOCAL, REMOTE] {
                for uri in ["/api/keys", "/api/settings", "/api/providers?key=x"] {
                    let answer = send(&db, peer, "GET", uri, &[]).await;
                    assert_answer(&answer, 401, UNAUTHORIZED, uri);
                }
            }
        });
    }

    #[test]
    fn only_a_valid_session_cookie_reaches_the_route() {
        with_app(async |db| {
            let secret = secret(&db);
            let valid = cookie(&secret, now());
            let answer = send(&db, LOCAL, "GET", "/api/keys", &[("cookie", &valid)]).await;
            assert_eq!(answer.status, 200, "{}", answer.body);
            let expired = cookie(&secret, now() - 400 * 24 * 3600);
            let forged = cookie("another-secret", now());
            for bad in [expired.as_str(), forged.as_str(), "auth_token=x", "other=1"] {
                let answer = send(&db, LOCAL, "GET", "/api/keys", &[("cookie", bad)]).await;
                assert_answer(&answer, 401, UNAUTHORIZED, "bad cookie");
            }
        });
    }

    #[test]
    fn login_not_required_opens_the_api_but_not_the_always_protected_routes() {
        with_app(async |db| {
            let settings = serde_json::json!({"requireLogin": false});
            let database = db.as_ref().unwrap();
            database
                .call("updateSettings", &[settings])
                .unwrap()
                .unwrap();
            assert_eq!(send(&db, LOCAL, "GET", "/api/keys", &[]).await.status, 200);
            let answer = send(&db, LOCAL, "POST", "/api/shutdown", &[]).await;
            assert_answer(&answer, 401, UNAUTHORIZED, "always protected");
        });
    }

    #[test]
    fn a_local_only_route_needs_a_local_peer_and_a_session() {
        with_app(async |db| {
            let valid = cookie(&secret(&db), now());
            let uri = "/api/tunnel/enable";
            let answer = send(&db, LOCAL, "POST", uri, &[]).await;
            assert_answer(&answer, 403, LOCAL_ONLY, "no session");
            let refused: [(&str, &[(&str, &str)]); 4] = [
                (REMOTE, &[("cookie", &valid)]),
                (
                    LOCAL,
                    &[("cookie", &valid), ("x-forwarded-for", "127.0.0.1")],
                ),
                (
                    LOCAL,
                    &[("cookie", &valid), ("origin", "https://evil.example")],
                ),
                (
                    LOCAL,
                    &[
                        ("cookie", &valid),
                        ("origin", "http://localhost"),
                        ("origin", "https://evil.example"),
                    ],
                ),
            ];
            for (peer, headers) in refused {
                let answer = send(&db, peer, "POST", uri, headers).await;
                assert_answer(&answer, 403, LOCAL_ONLY, "not local");
            }
            let answer = send(&db, LOCAL, "POST", uri, &[("cookie", &valid)]).await;
            assert_eq!(answer.status, 501, "{}", answer.body);
        });
    }

    #[test]
    fn a_remote_llm_call_cannot_forge_a_local_peer() {
        with_app(async |db| {
            let attempts: [&[(&str, &str)]; 4] = [
                &[],
                &[("x-9r-real-ip", "127.0.0.1"), ("x-9r-peer-token", "forged")],
                &[("x-real-ip", "127.0.0.1"), ("host", "localhost")],
                &[("authorization", "Bearer sk-unknown")],
            ];
            for headers in attempts {
                let answer = send(&db, REMOTE, "GET", "/v1/models", headers).await;
                assert_answer(&answer, 401, KEY_REQUIRED, "remote");
            }
            assert_eq!(send(&db, LOCAL, "GET", "/v1/models", &[]).await.status, 200);
        });
    }

    #[test]
    fn dashboard_and_root_redirect_like_the_original() {
        with_app(async |db| {
            for (uri, target) in [("/dashboard", "/login"), ("/", "/dashboard")] {
                let answer = send(&db, LOCAL, "GET", uri, &[]).await;
                assert_eq!(answer.status, 307, "{uri}");
                assert_eq!(answer.headers["location"], target, "{uri}");
            }
            let valid = cookie(&secret(&db), now());
            let answer = send(&db, LOCAL, "GET", "/dashboard", &[("cookie", &valid)]).await;
            assert_eq!(answer.status, 501, "{}", answer.body);
        });
    }

    #[test]
    fn public_routes_stay_open() {
        with_app(async |db| {
            for peer in [LOCAL, REMOTE] {
                let answer = send(&db, peer, "GET", "/api/health", &[]).await;
                assert_answer(&answer, 200, r#"{"ok":true}"#, "health");
            }
        });
    }

    #[test]
    fn a_forged_mimo_cookie_is_cleared_and_admits_nobody() {
        with_app(async |db| {
            let headers = [("cookie", "9r_mimo_login=forged")];
            let answer = send(&db, REMOTE, "GET", "/api/keys", &headers).await;
            assert_answer(&answer, 401, UNAUTHORIZED, "mimo");
            assert_eq!(answer.headers["set-cookie"], CLEAR_MIMO_COOKIE);
            let answer = send(&db, LOCAL, "GET", "/api/auth/status", &headers).await;
            assert_eq!(answer.status, 200, "{}", answer.body);
            assert_eq!(answer.headers["set-cookie"], CLEAR_MIMO_COOKIE);
        });
    }

    #[test]
    fn a_request_the_guard_cannot_judge_is_refused() {
        with_app(async |db| {
            let answer = send(&None, LOCAL, "GET", "/api/keys", &[]).await;
            assert_eq!(answer.status, 500, "{}", answer.body);
            let answer = send(&db, LOCAL, "GET", "/api/keys", &[("host", "")]).await;
            assert_eq!(answer.status, 400, "{}", answer.body);
        });
    }
}
