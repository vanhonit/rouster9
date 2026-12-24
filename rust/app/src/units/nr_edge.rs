//! Glue from the front door to `nr-edge` for the first edge routes.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

const VARY_BODY: &str = "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding";
const VARY_EMPTY: &str =
    "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch";

/// ADR-027: construct a response with the framework's exact headers and body.
fn response(status: StatusCode, headers: &[(&str, &str)], body: &str) -> Response {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    // INFALLIBLE: all route headers and bodies are valid HTTP values.
    builder
        .body(Body::from(body.to_owned()))
        .unwrap_or_else(|_| status.into_response())
}

/// `src/app/api/version/route.js:2,57`: load the repository package version once per process.
fn current_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let path = std::path::Path::new(crate::original::ROOT).join("package.json");
        // INFALLIBLE: the original imports this file at module load and cannot start without it.
        let text = std::fs::read_to_string(path).expect("repository package.json");
        let package: serde_json::Value = serde_json::from_str(&text).expect("valid package.json");
        // INFALLIBLE: npm requires `version` to be a string; the original would answer without the
        // key if it were not.
        package["version"]
            .as_str()
            .expect("package version")
            .to_owned()
    })
}

/// Whether `/api/version` belongs to the Node child. Production defers it (ADR-054 review):
/// `current_version` reads the compile-time repository `package.json`, a path that does not
/// exist in a relocated production install — and the standalone distribution carries its own
/// `package.json` whose metadata may differ from the repository's. The child, which always
/// reads its own package next to `server.js`, answers instead. The replay mode keeps the
/// recorded behaviour: the front door answers from the repository, exactly as before.
fn version_is_deferred() -> bool {
    std::env::var(crate::startup::RUN_MODE).as_deref() == Ok(crate::startup::PRODUCTION)
}

/// Hands the request to the Node child through the same proxy every unwired route uses. The
/// front door puts the child handle into every request's extensions (`serve` in `main.rs`);
/// without it, the answer is a plain bad gateway, never a panic or a compile-time path read.
async fn defer_version_to_node(req: Request) -> Response {
    let Some(original) = req.extensions().get::<crate::original::Original>().cloned() else {
        return response(
            StatusCode::BAD_GATEWAY,
            &[],
            "front door: the version route belongs to the child, which is unavailable",
        );
    };
    crate::original::proxy(State(original), req).await
}

/// `Date.now()`: milliseconds since the epoch.
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis() as i64)
}

/// `src/app/api/version/route.js:11-30`: fetch and parse npm's latest version under the timeout.
async fn fetch_latest() -> Option<String> {
    let client = reqwest::Client::builder()
        // Node's https.get sends no Accept header; reqwest would add `accept: */*`.
        .default_headers(reqwest::header::HeaderMap::new())
        // Node's https.get does not follow redirects.
        .redirect(reqwest::redirect::Policy::none());
    let client = crate::outbound::through(client).ok()?.build().ok()?;
    let url = nr_edge::version::registry_url(std::env::var("NPM_REGISTRY_URL").ok().as_deref());
    let request = client.get(url).send();
    let result = tokio::time::timeout(
        std::time::Duration::from_millis(nr_edge::version::REQUEST_TIMEOUT_MS),
        async {
            let response = request.await.ok()?;
            response.text().await.ok()
        },
    )
    .await
    .ok()??;
    nr_edge::version::latest_from_body(&result)
}

/// `src/app/api/version/route.js:43-53`: read time, cache, fetch on miss, then store.
async fn version_response(current: &str) -> Response {
    static CACHE: OnceLock<Mutex<nr_edge::version::VersionCache>> = OnceLock::new();
    let now = now_ms();
    let cache = CACHE.get_or_init(|| Mutex::new(nr_edge::version::VersionCache::default()));
    let latest = cache
        .lock()
        .ok()
        .and_then(|guard| guard.cached(now).map(str::to_owned));
    let latest = match latest {
        Some(value) => Some(value),
        None => {
            let fetched = fetch_latest().await;
            if fetched.is_some() {
                // route.js:50: the original reads the clock again when a lookup succeeded.
                let stored_at = now_ms();
                if let Ok(mut guard) = cache.lock() {
                    guard.store(fetched.as_deref(), stored_at);
                }
            }
            fetched
        }
    };
    response(
        StatusCode::OK,
        &[("content-type", "application/json"), ("vary", VARY_BODY)],
        &nr_edge::version::response_json(current, latest.as_deref()),
    )
}

/// `src/app/api/health/route.js:3-15`, `init/route.js:3`, `version/route.js:55-61`.
pub async fn handle(route: &str, _params: HashMap<String, String>, req: Request) -> Response {
    match route {
        "GET /api/health" => {
            let mut headers = nr_edge::health::CORS_HEADERS.to_vec();
            headers.extend([("content-type", "application/json"), ("vary", VARY_BODY)]);
            response(StatusCode::OK, &headers, nr_edge::health::GET_BODY)
        }
        "OPTIONS /api/health" => {
            let mut headers = nr_edge::health::CORS_HEADERS.to_vec();
            headers.push(("vary", VARY_EMPTY));
            response(StatusCode::NO_CONTENT, &headers, "")
        }
        "GET /api/init" => response(
            StatusCode::OK,
            &[
                ("content-type", "text/plain;charset=UTF-8"),
                ("vary", VARY_BODY),
            ],
            nr_edge::init::BODY,
        ),
        "GET /api/version" => {
            let standalone = req
                .extensions()
                .get::<crate::original::Original>()
                .is_some_and(crate::original::Original::is_standalone);
            if standalone {
                // ADR-055: the binary is relocatable, so no repository path is read. npm is not
                // asked: its `9router` is the Node server, and the dashboard would offer it as an
                // update of this one.
                response(
                    StatusCode::OK,
                    &[("content-type", "application/json"), ("vary", VARY_BODY)],
                    &nr_edge::version::response_json(crate::startup::build_version(), None),
                )
            } else if version_is_deferred() {
                defer_version_to_node(req).await
            } else {
                version_response(current_version()).await
            }
        }
        _ => response(StatusCode::NOT_FOUND, &[], "front door: route not wired"),
    }
}
