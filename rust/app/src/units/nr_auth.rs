//! Glue from the front door to `nr-auth`: read the request, run the middleware decision,
//! call the pure route cores of `nr_auth::routes` against the front door's database handle
//! and answer exactly what the original handlers answer (status, headers that matter, body,
//! one Set-Cookie per cookie action).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::Value;

use crate::db::Database;
use crate::original::{self, Original};
use crate::peer;

/// ADR-027: the framework's `vary` on every JSON body, as `units::nr_edge` sends it.
const VARY_BODY: &str = "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding";

/// `original.rs` reads the same bound when it proxies a fallback.
const MAX_BODY: usize = 64 * 1024 * 1024;

/// `Date.now()`: milliseconds since the epoch.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

/// `dashboardSession.js` keeps the secret in a module variable: load it once per process,
/// from `JWT_SECRET` or the data directory (`dashboard_session::load_jwt_secret_os`).
/// `None` means the load failed and the original (whose own module load would have failed
/// the same way) must answer.
fn jwt_secret(data_dir: &str) -> Option<String> {
    static SECRET: OnceLock<Result<String, ()>> = OnceLock::new();
    SECRET
        .get_or_init(|| {
            nr_auth::dashboard_session::load_jwt_secret_os(
                std::env::var("JWT_SECRET").ok().as_deref(),
                std::path::Path::new(data_dir),
            )
            .map_err(|_| ())
        })
        .as_ref()
        .ok()
        .cloned()
}

/// `getConsistentMachineId("9r-cli-auth")` (machineId.js:49-54), cached per process like
/// the original's `cachedCliToken` module variable.
fn cli_token(host: &nr_paths::Host, data_dir: &str) -> Option<String> {
    static TOKEN: OnceLock<Result<String, ()>> = OnceLock::new();
    TOKEN
        .get_or_init(|| {
            nr_paths::MachineIdentity::new(host.clone(), data_dir)
                .get_consistent_machine_id(Some(nr_paths::machine_id::CLI_AUTH_SALT))
                .map_err(|_| ())
        })
        .as_ref()
        .ok()
        .cloned()
}

/// src/proxy.js: any `9r_mimo_login` cookie means the request takes the mimo branch, which
/// also appends a clearing Set-Cookie header — the branch is not ported, so the original
/// must answer.
fn has_mimo_login_cookie(cookie_header: &str) -> bool {
    cookie_header.contains("9r_mimo_login=")
}

/// The `cookie` header as `request.cookies`: `name=value` pairs separated by `;`,
/// whitespace around a pair ignored.
fn parse_cookies(cookie_header: &str) -> HashMap<String, String> {
    let mut cookies = HashMap::new();
    for pair in cookie_header.split(';') {
        let pair = pair.trim();
        if let Some((name, value)) = pair.split_once('=')
            && !name.is_empty()
        {
            cookies.insert(name.to_owned(), value.to_owned());
        }
    }
    cookies
}

/// `nextUrl.searchParams.get(name)` of a raw query string, first occurrence wins, a name
/// without `=` is the empty string. The value stays percent-encoded: the four wired routes
/// carry no query, and the only reader (`extractApiKey`'s `?key=` fallback) sits behind
/// paths these routes never take.
fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        (key == name).then(|| value.to_owned())
    })
}

/// Defers the request to the original (one fallback, journalled). The `Original` extension
/// is always present in production (`main.rs` inserts the layer); only a front door built
/// without its fallback lacks it, and then there is no ground truth to defer to.
async fn fallback(req: Request) -> Response {
    match req.extensions().get::<Original>().cloned() {
        Some(original) => original::proxy(State(original), req).await,
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "front door: the original extension is missing",
        )
            .into_response(),
    }
}

/// The route core's answer as the framework sends it: the status, the handler's own
/// headers, `content-type`, the ADR-027 `vary` (every route body here is non-empty) and
/// one Set-Cookie header per cookie action.
fn to_response(answer: nr_auth::routes::RouteResponse) -> Response {
    let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    for (name, value) in &answer.headers {
        builder = builder.header(*name, value.as_str());
    }
    builder = builder
        .header("content-type", "application/json")
        .header("vary", VARY_BODY);
    for cookie in &answer.cookies {
        builder = builder.header("set-cookie", nr_auth::routes::cookies::serialize(cookie));
    }
    // INFALLIBLE: route cores emit valid status codes, header values, bodies and cookie
    // lines only (their tests pin the exact bytes of every recorded case).
    builder
        .body(Body::from(answer.body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// `process.env.NODE_ENV === "development"`.
fn node_env_development() -> bool {
    std::env::var("NODE_ENV").is_ok_and(|v| v == "development")
}

/// The middleware decision (`dashboardGuard.js` `proxy(request)`) for one request. The four
/// wired paths are public API paths, so the expected answer is `Decision::Next`; anything
/// else (and every input that cannot be built) sends the request back to the original.
fn guard_decides_next(
    request: nr_auth::guard::GuardRequest<'_>,
    cli_token: &str,
    jwt_secret: &str,
    now_sec: u64,
    settings: Option<&nr_auth::guard::GuardSettings>,
    database: &Database,
) -> bool {
    let lookup = |key: &str| match database.call("validateApiKey", &[Value::String(key.to_owned())])
    {
        Some(Ok(found)) => found.as_bool().unwrap_or(false),
        _ => false,
    };
    let env = nr_auth::guard::GuardEnv {
        cli_token,
        jwt_secret,
        now_sec,
        api_key_lookup: &lookup,
    };
    nr_auth::guard::decide(&request, settings, &env) == nr_auth::guard::Decision::Next
}

/// The settings flags the guard reads, exactly like the probe example's `guard_settings`.
fn guard_settings(settings: &Value) -> nr_auth::guard::GuardSettings {
    nr_auth::guard::GuardSettings {
        require_login: settings.get("requireLogin").and_then(Value::as_bool),
        tunnel_dashboard_access: settings
            .get("tunnelDashboardAccess")
            .and_then(Value::as_bool),
        tunnel_url: settings
            .get("tunnelUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        tailscale_url: settings
            .get("tailscaleUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
    }
}

/// `GET /api/settings/require-login`: `Ok` on a row, the catch path on a read failure —
/// the original turns any settings read error into its catch branch.
fn settings_result(row: Option<&Result<Value, String>>) -> Result<&Value, &str> {
    match row {
        Some(Ok(settings)) => Ok(settings),
        Some(Err(error)) => Err(error.as_str()),
        // `getSettings` is a known repository call; a missing answer is a read failure.
        None => Err("getSettings returned nothing"),
    }
}

pub async fn handle(route: &str, _params: HashMap<String, String>, mut req: Request) -> Response {
    peer::stamp(&mut req);

    // No database extension (or a failed open): the original runs its own database, so it
    // holds the ground truth for every answer below.
    let Some(database) = req
        .extensions()
        .get::<Option<Arc<Database>>>()
        .cloned()
        .flatten()
    else {
        return fallback(req).await;
    };

    let cookie_header = req
        .headers()
        .get("cookie")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_owned();
    if has_mimo_login_cookie(&cookie_header) {
        return fallback(req).await;
    }

    // Lowercased header names (http keeps them lowercase), first value wins.
    let mut headers: HashMap<String, String> = HashMap::new();
    for (name, value) in req.headers() {
        if let Ok(value) = value.to_str() {
            headers
                .entry(name.as_str().to_owned())
                .or_insert_with(|| value.to_owned());
        }
    }
    let cookies = parse_cookies(&cookie_header);
    let method = req.method().as_str().to_owned();
    let path = req.uri().path().to_owned();
    let query = req.uri().query().unwrap_or("").to_owned();
    // The original's `request.url` carries the Host of the request; without one the guard's
    // URL checks (local request, redirect location) would run on another host than Next's.
    let Some(host) = headers.get("host").filter(|host| !host.is_empty()).cloned() else {
        return fallback(req).await;
    };
    let url = if query.is_empty() {
        format!("http://{host}{path}")
    } else {
        format!("http://{host}{path}?{query}")
    };
    let query_key = query_value(&query, "key");

    // Read the login body up front and put it back, so a later fallback still proxies the
    // original bytes.
    let login_body = if route == "POST /api/auth/login" {
        let (parts, body) = req.into_parts();
        match to_bytes(body, MAX_BODY).await {
            Ok(bytes) => {
                let bytes = bytes.to_vec();
                req = Request::from_parts(parts, Body::from(bytes.clone()));
                Some(bytes)
            }
            // The original proxies an unreadable stream to the same 413.
            Err(_) => {
                req = Request::from_parts(parts, Body::empty());
                return fallback(req).await;
            }
        }
    } else {
        None
    };

    // The adapter blocks and the secret loaders touch files: one blocking task reads the
    // settings row and resolves both per-process secrets.
    let data_dir = database.data_dir();
    let host = nr_paths::Host::current();
    let prepared = {
        let database = Arc::clone(&database);
        tokio::task::spawn_blocking(move || {
            (
                database.call("getSettings", &[]),
                jwt_secret(&data_dir),
                cli_token(&host, &data_dir),
            )
        })
        .await
    };
    let (settings_row, jwt, cli) = match prepared {
        Ok(prepared) => prepared,
        // A panicked blocking task cannot produce the original's answer: defer.
        Err(_) => return fallback(req).await,
    };
    let settings_row = settings_row.map(|row| row.map_err(|error| error.to_string()));
    // Guard inputs that cannot be built mean no Rust answer (the middleware itself would
    // have crashed at module load): defer.
    let (Some(jwt), Some(cli)) = (jwt, cli) else {
        return fallback(req).await;
    };

    let now = now_ms();
    let now_sec = u64::try_from(now / 1000).unwrap_or(0);
    let guard_settings = settings_row
        .as_ref()
        .and_then(|row| row.as_ref().ok())
        .map(guard_settings);
    // The token `peer::stamp` puts on Rust-routed requests, as custom-server.js does.
    let guard_request = nr_auth::guard::GuardRequest {
        method: &method,
        path: &path,
        url: &url,
        query_key: query_key.as_deref(),
        headers: &headers,
        cookies: &cookies,
        node_env_development: node_env_development(),
        peer_token_env: Some(peer::generated_peer_token()),
    };
    if !guard_decides_next(
        guard_request,
        &cli,
        &jwt,
        now_sec,
        guard_settings.as_ref(),
        &database,
    ) {
        return fallback(req).await;
    }

    match route {
        "POST /api/auth/logout" => to_response(nr_auth::routes::logout()),
        "GET /api/settings/require-login" => to_response(nr_auth::routes::require_login(
            settings_result(settings_row.as_ref()),
        )),
        "GET /api/auth/status" => {
            let token = cookies.get("auth_token").map(String::as_str);
            let session =
                nr_auth::dashboard_session::get_dashboard_auth_session(&jwt, token, now_sec);
            let session = session.map(|claims| Value::Object(claims.values));
            to_response(nr_auth::routes::status(
                settings_result(settings_row.as_ref()),
                session.as_ref(),
            ))
        }
        "POST /api/auth/login" => {
            // The login handler has no catch path for a settings read failure: it reads
            // `settings.password` unconditionally, so defer instead of inventing an answer.
            let Some(Ok(settings)) = settings_row.as_ref() else {
                return fallback(req).await;
            };
            let settings = settings.clone();
            let limiter = LOGIN_LIMITER
                .get_or_init(|| Mutex::new(nr_auth::login_limiter::LoginLimiter::default()));
            // bcryptjs runs inside the route core: compute the whole call on the blocking
            // pool, with the one process-wide limiter locked for the call.
            let answer = tokio::task::spawn_blocking(move || {
                let login_body = login_body.unwrap_or_default();
                let body = String::from_utf8_lossy(&login_body);
                let parsed = nr_auth::v8_json::parse_exact(&body);
                let initial_password = std::env::var("INITIAL_PASSWORD").ok();
                let mut limiter = limiter
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let request = nr_auth::routes::RouteRequest {
                    guard: nr_auth::guard::GuardRequest {
                        method: &method,
                        path: &path,
                        url: &url,
                        query_key: query_key.as_deref(),
                        headers: &headers,
                        cookies: &cookies,
                        node_env_development: node_env_development(),
                        peer_token_env: Some(peer::generated_peer_token()),
                    },
                    body: match &parsed {
                        Ok(parsed) => nr_auth::routes::Body::Json(&parsed.value),
                        Err(error) => nr_auth::routes::Body::ParseError(error),
                    },
                    settings: &settings,
                    session: None,
                    initial_password: initial_password.as_deref(),
                    trust_proxy: std::env::var("TRUST_PROXY").is_ok_and(|v| v == "true"),
                    peer_token_env: Some(peer::generated_peer_token()),
                    jwt_secret: &jwt,
                    auth_cookie_secure: std::env::var("AUTH_COOKIE_SECURE")
                        .is_ok_and(|v| v == "true"),
                    now_ms: now,
                };
                nr_auth::routes::login(&request, &mut limiter)
                // A panicked blocking task cannot produce the original's answer: defer.
            })
            .await;
            match answer {
                Ok(answer) => to_response(answer),
                Err(_) => fallback(req).await,
            }
        }
        // The generated router only routes the four names above here; anything else is a
        // wiring bug, and the original holds the ground truth for it.
        _ => fallback(req).await,
    }
}

/// One limiter for the whole process, exactly like the original's module state: lockouts
/// survive across requests (the recorded lockout cases share one server run).
static LOGIN_LIMITER: OnceLock<Mutex<nr_auth::login_limiter::LoginLimiter>> = OnceLock::new();

#[cfg(test)]
mod tests {
    use super::*;

    fn case_body(name: &str) -> String {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../app-cases/http")
            .join(format!("{name}.body"));
        std::fs::read_to_string(path).expect("recorded body file")
    }

    async fn body_of(response: Response) -> String {
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn logout_answers_the_four_deletion_cookies() {
        let response = to_response(nr_auth::routes::logout());
        assert_eq!(response.status(), 200);
        let headers = response.headers();
        assert_eq!(
            headers
                .get("cache-control")
                .and_then(|value| value.to_str().ok()),
            Some("no-store")
        );
        assert_eq!(
            headers
                .get("content-type")
                .and_then(|value| value.to_str().ok()),
            Some("application/json")
        );
        assert_eq!(
            headers.get("vary").and_then(|value| value.to_str().ok()),
            Some(VARY_BODY)
        );
        let set_cookies: Vec<_> = headers
            .get_all("set-cookie")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .collect();
        assert_eq!(
            set_cookies,
            [
                "auth_token=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
                "oidc_state=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
                "oidc_nonce=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
                "oidc_code_verifier=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            ]
        );
        assert_eq!(body_of(response).await, "{\"success\":true}");
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state must stay isolated for each async test"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn require_login_reads_the_settings_row() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let database =
            Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap();
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/settings/require-login")
            // Every HTTP/1.1 request carries one; without it the glue defers to the original.
            .header("host", "127.0.0.1:20440")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(Some(Arc::new(database)));
        let response = handle("GET /api/settings/require-login", HashMap::new(), request).await;
        assert_eq!(response.status(), 200);
        assert_eq!(
            body_of(response).await,
            case_body("zz-auth-c02-require-login")
        );
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state must stay isolated for each async test"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn status_without_a_cookie_is_not_authenticated() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let database =
            Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap();
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/auth/status")
            .header("host", "127.0.0.1:20440")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(Some(Arc::new(database)));
        let response = handle("GET /api/auth/status", HashMap::new(), request).await;
        assert_eq!(response.status(), 200);
        assert_eq!(body_of(response).await, case_body("auth-status"));
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state must stay isolated for each async test"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_request_without_a_host_header_goes_to_the_original() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let database =
            Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap();
        let mut request = Request::builder()
            .method("GET")
            .uri("/api/settings/require-login")
            .body(Body::empty())
            .unwrap();
        request.extensions_mut().insert(Some(Arc::new(database)));
        let response = handle("GET /api/settings/require-login", HashMap::new(), request).await;
        // No `Original` extension exists in a unit test, so the fallback has nothing to defer to.
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            body_of(response).await,
            "front door: the original extension is missing"
        );
        nr_db::runtime::reset();
    }

    #[test]
    fn a_mimo_login_cookie_goes_to_the_original() {
        assert!(has_mimo_login_cookie("auth_token=x; 9r_mimo_login=y"));
        assert!(has_mimo_login_cookie("9r_mimo_login="));
        assert!(!has_mimo_login_cookie("auth_token=x"));
        assert!(!has_mimo_login_cookie("mimo_login=y"));
    }
}
