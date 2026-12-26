//! `GET` and `OPTIONS /v1/models` and `/v1/models/{kind or model id}`
//! (src/app/api/v1/models/route.js and [...model]/route.js). The list itself is
//! `nr_catalog::connection`; this file reads the database, fetches the catalogs Rust can fetch
//! (OpenCode and the compatible providers) and applies the key's access list.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use nr_catalog::Catalog;
use nr_catalog::connection::{
    LLM_KIND, LiveCatalogs, LiveResolverPolicy, ModelInputs, build_models_list_with_live,
    models_list_response,
};
use serde_json::{Map, Value, json};

use crate::db::Database;
use crate::original::{self, Original};
use crate::peer::INTERNAL_MODELS_FETCH_HEADER as INTERNAL_FETCH;
use crate::standalone::{chat_local, remote_refusal};

const VARY_BODY: &str = "rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding";
const OPENCODE_MODELS: &str = "https://opencode.ai/zen/v1/models";
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CATALOG: usize = 8 * 1024 * 1024;

/// What the client asked for.
#[derive(Clone, Debug, PartialEq)]
enum Asked {
    /// All models of these kinds.
    List(&'static [&'static str]),
    One(String),
}

impl Asked {
    /// `path` as in the request, still encoded.
    fn read(path: &str) -> Self {
        let rest = path.strip_prefix("/v1/models").unwrap_or_default();
        let parts = rest.split('/').filter(|part| !part.is_empty());
        let id = parts.map(crate::dashboard::decoded).collect::<Vec<_>>();
        match id.join("/").as_str() {
            "" => Self::List(&[LLM_KIND]),
            "image" => Self::List(&["image"]),
            "tts" => Self::List(&["tts"]),
            "stt" => Self::List(&["stt"]),
            "embedding" => Self::List(&["embedding"]),
            "image-to-text" => Self::List(&["imageToText"]),
            "web" => Self::List(&["webSearch", "webFetch"]),
            id => Self::One(id.to_owned()),
        }
    }

    fn kinds(&self) -> &'static [&'static str] {
        match self {
            Self::List(kinds) => kinds,
            Self::One(_) => &[LLM_KIND],
        }
    }
}

struct ReadDb<'a>(&'a Database);

impl nr_chat_seams::Db for ReadDb<'_> {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        match self.0.call(name, args) {
            Some(Ok(value)) => Ok(value),
            _ => Err(format!("{name} failed")),
        }
    }
}

/// The rows of route.js 373-407.
struct Rows {
    connections: Vec<Value>,
    combos: Vec<Value>,
    custom_models: Vec<Value>,
    aliases: Map<String, Value>,
    disabled: Map<String, Value>,
}

fn read_rows(database: &Database) -> Result<Rows, String> {
    use nr_chat_seams::Db;
    let list = |name: &str, args: &[Value]| match ReadDb(database).call(name, args)? {
        Value::Array(rows) => Ok(rows),
        _ => Err(format!("{name} is not a list")),
    };
    let table = |name: &str| match ReadDb(database).call(name, &[])? {
        Value::Object(table) => Ok::<_, String>(table),
        _ => Ok(Map::new()),
    };
    Ok(Rows {
        connections: list("getProviderConnections", &[json!({})])?,
        combos: list("getCombos", &[])?,
        custom_models: list("getCustomModels", &[])?,
        aliases: table("getModelAliases")?,
        disabled: table("getDisabledModels")?,
    })
}

/// One catalog to ask for.
struct Fetch {
    provider: String,
    url: String,
    headers: Vec<(&'static str, String)>,
}

/// The catalogs this request needs, and the empty answers known without a request.
fn plan(rows: &Rows, skip_dynamic: bool, opencode_url: &str) -> (Vec<Fetch>, LiveCatalogs) {
    let (mut fetches, mut known) = (Vec::new(), LiveCatalogs::new());
    let mut first: HashMap<&str, &Value> = HashMap::new();
    for connection in rows.connections.iter().filter(|c| c["isActive"] != false) {
        if let Some(provider) = connection["provider"].as_str() {
            first.entry(provider).or_insert(connection);
        }
    }
    // route.js 460: without an active connection only the static list is shown.
    if first.is_empty() {
        return (fetches, known);
    }
    let listed = |connection: &Value| {
        let models = connection["providerSpecificData"]["enabledModels"].as_array();
        models.is_some_and(|models| !models.is_empty())
    };
    if !first.get("opencode").is_some_and(|c| listed(c)) {
        fetches.push(Fetch {
            provider: "opencode".to_owned(),
            url: opencode_url.to_owned(),
            headers: vec![("x-opencode-client", "desktop".to_owned())],
        });
    }
    for (provider, connection) in first {
        let anthropic = provider.starts_with("anthropic-compatible-");
        if listed(connection) || !(anthropic || provider.starts_with("openai-compatible-")) {
            continue;
        }
        match compatible_fetch(provider, connection, anthropic).filter(|_| !skip_dynamic) {
            Some(fetch) => fetches.push(fetch),
            None => {
                known.insert(provider.to_owned(), Value::Null);
            }
        }
    }
    (fetches, known)
}

/// The request of `fetchCompatibleModelIds` (route.js 251-279). For a base URL that ends in
/// `/messages` the original cuts the path in the wrong place and asks `/messag`; this asks
/// `/models`, as it intends.
fn compatible_fetch(provider: &str, connection: &Value, anthropic: bool) -> Option<Fetch> {
    let key = connection["apiKey"]
        .as_str()
        .filter(|key| !key.is_empty())?;
    let base = connection["providerSpecificData"]["baseUrl"]
        .as_str()?
        .trim();
    let base = base.strip_suffix('/').unwrap_or(base);
    if base.is_empty() {
        return None;
    }
    let mut headers = vec![
        ("content-type", "application/json".to_owned()),
        ("authorization", format!("Bearer {key}")),
        (INTERNAL_FETCH, "1".to_owned()),
    ];
    let mut root = base;
    if anthropic {
        root = base.strip_suffix("/messages").unwrap_or(base);
        headers.push(("x-api-key", key.to_owned()));
        headers.push(("anthropic-version", "2023-06-01".to_owned()));
    }
    Some(Fetch {
        provider: provider.to_owned(),
        url: format!("{root}/models"),
        headers,
    })
}

/// The JSON body, or `None` for any failure. Redirects are not followed: the request carries
/// the account's key.
async fn fetch_json(fetch: &Fetch) -> Option<Value> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(FETCH_TIMEOUT);
    let client = crate::outbound::through(client).ok()?.build().ok()?;
    let mut request = client.get(&fetch.url);
    for (name, value) in &fetch.headers {
        request = request.header(*name, value);
    }
    let mut response = request.send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > MAX_CATALOG {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).ok()
}

/// `a || b || c` over the named properties.
fn first_truthy<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter()
        .map(|key| &value[*key])
        .find(|value| nr_jsw::truthy(value))
}

fn model_id<'a>(model: &'a Value, keys: &[&str]) -> Option<&'a str> {
    let id = first_truthy(model, keys)?.as_str()?;
    (!id.trim().is_empty()).then_some(id)
}

/// route.js 211-214 and 294-302: the ids of an OpenAI-style list, each once.
fn compatible_models(data: &Value) -> Vec<Value> {
    let models = data
        .as_array()
        .or_else(|| first_truthy(data, &["data", "models", "results"])?.as_array());
    let mut seen = HashSet::new();
    models
        .into_iter()
        .flatten()
        .filter_map(|model| model_id(model, &["id", "name", "model"]))
        .filter(|id| seen.insert(*id))
        .map(|id| json!({"id": id}))
        .collect()
}

/// route.js 75-106: the free OpenCode models.
fn opencode_models(data: &Value) -> Vec<Value> {
    let models = data["models"]
        .as_array()
        .or_else(|| data["data"].as_array());
    let mut free = Vec::new();
    for model in models.into_iter().flatten() {
        let Some(id) = model_id(model, &["id", "name"]) else {
            continue;
        };
        if !(id.ends_with("-free") || id == "big-pickle") || id == "deepseek-v4-flash-free" {
            continue;
        }
        let mut caps = Map::new();
        for (key, limit) in [("contextWindow", "context"), ("maxOutput", "output")] {
            let limit = &model["limit"][limit];
            if nr_jsw::truthy(limit) {
                caps.insert(key.to_owned(), limit.clone());
            }
        }
        for key in ["reasoning", "tools"] {
            if nr_jsw::truthy(&model["capabilities"][key]["supported"]) {
                caps.insert(key.to_owned(), json!(true));
            }
        }
        let mut entry = json!({"id": id});
        if !caps.is_empty() {
            entry["capabilities"] = Value::Object(caps);
        }
        free.push(entry);
    }
    free
}

/// Asks all catalogs at once. A failed one is `null`: the static models stay.
async fn fetch_all(fetches: Vec<Fetch>, mut known: LiveCatalogs) -> LiveCatalogs {
    let answers = futures_util::future::join_all(fetches.iter().map(fetch_json)).await;
    for (fetch, answer) in fetches.into_iter().zip(answers) {
        let models = answer.map(|data| match fetch.provider.as_str() {
            "opencode" => opencode_models(&data),
            _ => compatible_models(&data),
        });
        known.insert(
            fetch.provider,
            models.map_or(Value::Null, |models| json!({"models": models})),
        );
    }
    known
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis() as i64)
}

fn build(
    asked: &Asked,
    database: &Database,
    rows: &Rows,
    live: &LiveCatalogs,
    live_resolvers: LiveResolverPolicy,
    headers: &Value,
    url: &str,
) -> Result<(StatusCode, String), String> {
    let catalog = Catalog::load().map_err(|error| error.to_string())?;
    let inputs = ModelInputs {
        connections: &rows.connections,
        combos: &rows.combos,
        custom_models: &rows.custom_models,
        model_aliases: &rows.aliases,
        disabled: &rows.disabled,
        live_resolvers,
    };
    let list = build_models_list_with_live(&catalog, &inputs, live, asked.kinds())
        .map_err(|error| error.to_string())?;
    let mut db = ReadDb(database);
    let mut access = nr_chat_seams::get_key_access_context(&mut db, headers, url, now_ms())?;
    let list = nr_chat_seams::filter_models_list_for_key(&mut db, access.as_mut(), list)?;
    let Asked::One(id) = asked else {
        let body = models_list_response(&list).map_err(|error| error.to_string())?;
        return Ok((StatusCode::OK, body));
    };
    if let Some(model) = list.iter().find(|model| model["id"] == id.as_str()) {
        return Ok((StatusCode::OK, nr_jsw::stringify(model)));
    }
    let message = format!("The model '{id}' does not exist or you do not have access to it.");
    let body = json!({"error": {"message": message, "type": "invalid_request_error",
        "code": "model_not_found"}});
    Ok((StatusCode::NOT_FOUND, nr_jsw::stringify(&body)))
}

async fn list(
    asked: Asked,
    database: Arc<Database>,
    headers: Value,
    url: String,
    policy: LiveResolverPolicy,
    opencode_url: &str,
) -> Result<(StatusCode, String), String> {
    const STOPPED: &str = "the model list stopped";
    let reader = Arc::clone(&database);
    let rows = tokio::task::spawn_blocking(move || read_rows(&reader))
        .await
        .map_err(|_| STOPPED)??;
    let (mut fetches, known) = plan(&rows, headers[INTERNAL_FETCH] == "1", opencode_url);
    // A catalog of chat models says nothing about the other kinds.
    if !asked.kinds().contains(&LLM_KIND) {
        fetches.clear();
    }
    let live = fetch_all(fetches, known).await;
    tokio::task::spawn_blocking(move || {
        build(&asked, &database, &rows, &live, policy, &headers, &url)
    })
    .await
    .map_err(|_| STOPPED)?
}

fn answer(status: StatusCode, headers: &[(&str, &str)], body: String) -> Response {
    let mut builder = Response::builder().status(status);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

pub async fn handle(route: &str, _params: HashMap<String, String>, req: Request) -> Response {
    handle_with(route, req, OPENCODE_MODELS).await
}

async fn handle_with(route: &str, req: Request, opencode_url: &str) -> Response {
    let original = req.extensions().get::<Original>().cloned();
    let standalone = original.as_ref().is_some_and(Original::is_standalone);
    if !chat_local(&req) {
        return if standalone {
            remote_refusal()
        } else {
            defer(original, req, "a remote caller").await
        };
    }
    if route == "OPTIONS /v1/models" {
        let cors = [
            ("access-control-allow-origin", "*"),
            ("access-control-allow-methods", "GET, OPTIONS"),
            ("access-control-allow-headers", "*"),
        ];
        return answer(StatusCode::OK, &cors, String::new());
    }
    let database = req.extensions().get::<Option<Arc<Database>>>();
    let Some(database) = database.cloned().flatten() else {
        return defer(original, req, "the model list needs a database").await;
    };
    let headers: Map<String, Value> = req
        .headers()
        .iter()
        .filter_map(|(name, value)| Some((name.to_string(), json!(value.to_str().ok()?))))
        .collect();
    let url = format!("http://localhost{}", req.uri());
    // Node can fetch the catalogs that are not ported. Alone, Rust shows the static models of
    // those providers, which is what the original shows when such a fetch fails.
    let policy = if standalone {
        LiveResolverPolicy::OfflineFallback
    } else {
        LiveResolverPolicy::Unsupported
    };
    let asked = Asked::read(req.uri().path());
    match list(
        asked,
        database,
        Value::Object(headers),
        url,
        policy,
        opencode_url,
    )
    .await
    {
        Ok((status, body)) => {
            let headers = [
                ("access-control-allow-origin", "*"),
                ("content-type", "application/json"),
                ("vary", VARY_BODY),
            ];
            answer(status, &headers, body)
        }
        Err(reason) => defer(original, req, &reason).await,
    }
}

/// Hybrid: Node answers. Standalone: 501 with the reason.
async fn defer(original: Option<Original>, req: Request, reason: &str) -> Response {
    match original {
        Some(original) if original.is_standalone() => original::port_gap(reason),
        Some(original) => original::proxy(State(original), req).await,
        None => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type Seen = Arc<Mutex<Vec<(String, axum::http::HeaderMap)>>>;

    /// Answers every request with `status` and `body`.
    async fn upstream(status: u16, body: Value) -> (String, Seen) {
        let seen: Seen = Arc::default();
        let log = Arc::clone(&seen);
        let app = axum::Router::new().fallback(move |req: Request| {
            let entry = (req.uri().path().to_owned(), req.headers().clone());
            log.lock().unwrap().push(entry);
            let answer = (StatusCode::from_u16(status).unwrap(), axum::Json(body));
            async move { answer }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (base, seen)
    }

    fn database(temp: &tempfile::TempDir) -> Arc<Database> {
        Arc::new(Database::start_in(Some(temp.path().to_string_lossy().into_owned())).unwrap())
    }

    fn write(database: &Database, name: &str, args: &[Value]) -> Value {
        database.call(name, args).unwrap().unwrap()
    }

    fn connect(database: &Database, provider: &str, data: Value) {
        let row = json!({
            "provider": provider, "authType": "apikey", "name": provider,
            "apiKey": "fake-key", "isActive": true, "providerSpecificData": data,
        });
        write(database, "createProviderConnection", &[row]);
    }

    async fn get(
        database: &Arc<Database>,
        original: Option<Original>,
        opencode: &str,
        headers: &[(&str, &str)],
        ip: &str,
    ) -> (u16, Value) {
        let mut request = Request::builder()
            .uri("/v1/models")
            .header("host", "localhost");
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut request = request.body(Body::empty()).unwrap();
        // The front door's own header rules run first, as in `main.rs`.
        let peer = format!("{ip}:5000").parse().unwrap();
        let context = crate::peer::normalize(request.headers_mut(), peer);
        request.extensions_mut().insert(context);
        request.extensions_mut().insert(Some(Arc::clone(database)));
        if let Some(original) = original {
            request.extensions_mut().insert(original);
        }
        let response = handle_with("GET /v1/models", request, opencode).await;
        let status = response.status().as_u16();
        let body = axum::body::to_bytes(response.into_body(), usize::MAX);
        let body = body.await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn ids(body: &Value) -> Vec<&str> {
        let models = body["data"].as_array().into_iter().flatten();
        models.filter_map(|model| model["id"].as_str()).collect()
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lists_combos_fetched_models_and_hides_what_a_key_may_not_use() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        let free = json!({"data": [
            {"id": "new-free", "limit": {"context": 1234, "output": 56}}, {"id": "paid"},
            {"id": "deepseek-v4-flash-free"},
        ]});
        let (opencode, _) = upstream(200, free).await;
        let models = json!({"data": [{"id": "alpha"}, {"name": "beta"}, {"id": "alpha"}]});
        let (own, seen) = upstream(200, models).await;
        let node = "openai-compatible-one";
        let data = json!({"prefix": "one", "baseUrl": format!("{own}/v1/")});
        connect(&db, node, data);
        write(
            &db,
            "createProviderNode",
            &[json!({
                "id": node, "type": "openai-compatible", "name": node, "prefix": "one",
                "apiType": "chat", "baseUrl": format!("{own}/v1"),
            })],
        );
        let combo = |name: &str| json!({"name": name, "models": ["one/alpha", "one/beta"]});
        write(&db, "createCombo", &[combo("team")]);
        write(&db, "createCombo", &[combo("other")]);

        let (status, body) = get(&db, None, &opencode, &[], "127.0.0.1").await;
        assert_eq!(status, 200);
        let all = ids(&body);
        assert_eq!(all.iter().filter(|id| **id == "one/alpha").count(), 1);
        for id in ["team", "other", "one/beta", "oc/new-free"] {
            assert!(all.contains(&id), "{id}: {all:?}");
        }
        assert!(!all.iter().any(|id| id.ends_with("/paid")), "{all:?}");
        {
            let seen = seen.lock().unwrap();
            let (path, headers) = &seen[0];
            assert_eq!(path, "/v1/models");
            assert_eq!(headers["authorization"], "Bearer fake-key");
            assert_eq!(headers[INTERNAL_FETCH], "1");
        }

        // The fetch of another 9router asks nobody else.
        let internal = [(INTERNAL_FETCH, "1")];
        let (_, body) = get(&db, None, &opencode, &internal, "127.0.0.1").await;
        assert!(!ids(&body).contains(&"one/alpha"));
        assert_eq!(seen.lock().unwrap().len(), 1);

        // `createApiKey` is not ported: the row is written as the original stores it.
        db.run(|ctx| {
            let sql = "INSERT INTO apiKeys(id, key, name, isActive, createdAt, accessRestricted, accessAllow) VALUES(?, ?, ?, 1, ?, 1, ?)";
            let row = [
                json!("k1"),
                json!("limited-test-key"),
                json!("limited"),
                json!("2026-01-01T00:00:00.000Z"),
                json!(r#"["team","one/beta"]"#),
            ];
            ctx.adapter.run(sql, &row).unwrap();
        });
        let auth = [("authorization", "Bearer limited-test-key")];
        let (_, body) = get(&db, None, &opencode, &auth, "127.0.0.1").await;
        assert_eq!(ids(&body), ["team", "one/beta"]);
        nr_db::runtime::reset();
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unported_catalog_defers_to_node_or_shows_the_static_models() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let db = database(&temp);
        connect(&db, "minimax", json!({}));
        let (down, _) = upstream(500, json!({})).await;
        // No `Original` here: the bare 500 is "Node answers this".
        assert_eq!(get(&db, None, &down, &[], "127.0.0.1").await.0, 500);
        let alone = || Some(Original::standalone());
        let (status, body) = get(&db, alone(), &down, &[], "127.0.0.1").await;
        assert_eq!(status, 200);
        let all = ids(&body);
        assert!(all.iter().any(|id| id.starts_with("minimax/")), "{all:?}");
        assert!(all.iter().any(|id| id.starts_with("oc/")), "{all:?}");
        let remote = get(&db, alone(), &down, &[], "203.0.113.7").await;
        assert_eq!(remote.0, 401);
        nr_db::runtime::reset();
    }
}
