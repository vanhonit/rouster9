//! `GET /api/providers/suggested-models`, `GET /api/providers/kilo/free-models` and
//! `GET|POST /api/models/catalog-sync` (the route.js of the same paths). Standalone only, behind
//! the dashboard login.
//!
//! Stricter than the original: it fetches any address the caller names, which reaches the private
//! network. Here only the addresses of the providers' own `modelsFetcher` entries are read.
use std::sync::Mutex;
use std::time::Duration;

use axum::extract::Request;
use axum::http::Uri;
use axum::response::Response;
use nr_db::js;
use nr_executors::AbortController;
use nr_executors::transport::{Transport, UpstreamRequest, read_body};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use super::nr_chat_handler::DirectTransport;
use super::nr_manage::{js_now, serve};
use super::nr_quota::{first, known};
use crate::db::Database;

#[path = "nr_catalog_sync.rs"]
pub(crate) mod nr_catalog_sync;

const TIMEOUT: Duration = Duration::from_secs(10);
const KILO_URL: &str = "https://api.kilo.ai/api/gateway/models";
const KILO_FRESH_MS: i64 = 60 * 60 * 1000;
const LARGE_CONTEXT: f64 = 200_000.0;

/// `modelsFetcher` of open-sse/providers/registry/*.js. Entries of type `openai` are left out: the
/// original has no filter for that type either and answers 400.
const LISTS: [(&str, &str); 9] = [
    ("https://openrouter.ai/api/v1/models", "openrouter-free"),
    (KILO_URL, "openrouter-free"),
    ("https://opencode.ai/zen/v1/models", "opencode-free"),
    ("https://opencode.ai/inference/go/v1/models", "opencode-go"),
    ("https://models.dev/api.json", "mimo-free"),
    (
        "https://agent.minimax.io/mavis/api/v1/models?region=en&buildEnv=prod",
        "minimax-code",
    ),
    (
        "https://agent.minimax.cn/mavis/api/v1/models?region=cn&buildEnv=prod",
        "minimax-code",
    ),
    ("https://api.airforce/v1/models", "airforce-free"),
    (
        "https://inference-api.nousresearch.com/v1/models",
        "nous-free",
    ),
];

/// The last good Kilo list and when it was read.
static KILO: Mutex<Option<(Vec<Value>, i64)>> = Mutex::new(None);

fn text<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

fn fetch(handle: &Handle, url: &str) -> Result<(u16, Value), String> {
    let (status, _, bytes) = fetch_raw(handle, url, None, TIMEOUT)?;
    let body = js::parse(&String::from_utf8_lossy(&bytes));
    Ok((status, body.unwrap_or(Value::Null)))
}

type Raw = (u16, Vec<(String, String)>, Vec<u8>);

/// A `GET` with one more header; status, headers (lowercase names) and body.
fn fetch_raw(
    handle: &Handle,
    url: &str,
    header: Option<(String, String)>,
    timeout: Duration,
) -> Result<Raw, String> {
    let accept = ("Accept".to_owned(), "application/json".to_owned());
    let request = UpstreamRequest {
        method: "GET".into(),
        url: url.into(),
        headers: std::iter::once(accept).chain(header).collect(),
        body: None,
        signal: AbortController::new().signal(),
        proxy_options: Value::Null,
        direct_fetch: false,
    };
    let mut transport = DirectTransport::new()?;
    transport.supports(&request)?;
    let answer = handle.block_on(tokio::time::timeout(timeout, async {
        let mut response = transport.fetch(request).await?;
        let bytes = read_body(&mut response).await?;
        Ok::<_, nr_executors::ExecError>((response.status, response.headers, bytes))
    }));
    match answer {
        Ok(Ok(answer)) => Ok(answer),
        Ok(Err(error)) => Err(error.message),
        Err(_) => Err("The operation was aborted due to timeout".into()),
    }
}

/// `{id, name, contextLength}`; what is not known is left out, as `undefined` is.
fn row(id: &Value, name: Value, context: &Value) -> Value {
    let fields = [
        ("id", id.clone()),
        ("name", name),
        ("contextLength", context.clone()),
    ];
    let known = fields.into_iter().filter(|(_, value)| !value.is_null());
    let row: Map<String, Value> = known
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    Value::Object(row)
}

fn largest_first(mut rows: Vec<Value>) -> Vec<Value> {
    let size = |row: &Value| row["contextLength"].as_f64().unwrap_or(0.0);
    rows.sort_by(|a, b| size(b).total_cmp(&size(a)));
    rows
}

/// `asPositiveInteger`
fn positive(value: &Value) -> Value {
    let number = js::to_number(value);
    if number > 0.0 && number.fract() == 0.0 {
        js::number(number)
    } else {
        Value::Null
    }
}

/// `normalizeNousFreeModels`
fn nous(models: &[Value]) -> Vec<Value> {
    let free = |value: &Value| !value.is_null() && js::to_number(value) == 0.0;
    let mut rows = Vec::new();
    for model in models {
        let outputs = model["architecture"]["output_modalities"].as_array();
        let writes = outputs.is_none_or(|all| all.is_empty() || all.contains(&json!("text")));
        let top = &model["top_provider"];
        let context = positive(&known(&[&model["context_length"], &top["context_length"]]));
        let large = context.as_f64().is_some_and(|size| size >= LARGE_CONTEXT);
        let price = &model["pricing"];
        let id = js::trim(text(model, "id"));
        if !writes || !large || !free(&price["prompt"]) || !free(&price["completion"]) {
            continue;
        }
        if id.is_empty() {
            continue;
        }
        let id = json!(id);
        let mut entry = row(&id, first(&[&model["name"], &id]), &context);
        let output = positive(&top["max_completion_tokens"]);
        for (name, value) in [
            ("maxOutputTokens", &output),
            ("description", &model["description"]),
        ] {
            if js::truthy(value) {
                entry[name] = value.clone();
            }
        }
        rows.push(entry);
    }
    rows.sort_by_key(|row| !text(row, "id").starts_with("nousresearch/"));
    largest_first(rows)
}

/// suggested-models/filters.js
fn filtered(kind: &str, models: &[Value]) -> Vec<Value> {
    let ends = |model: &Value, end: &str| text(model, "id").ends_with(end);
    let named = |model: &Value| first(&[&model["name"], &model["id"]]);
    let models_iter = models.iter();
    match kind {
        "openrouter-free" => {
            let free = models_iter.filter(|model| {
                let price = &model["pricing"];
                let context = model["context_length"].as_f64();
                price["prompt"] == "0"
                    && price["completion"] == "0"
                    && context.is_some_and(|size| size >= LARGE_CONTEXT)
            });
            let rows = free.map(|m| row(&m["id"], m["name"].clone(), &m["context_length"]));
            largest_first(rows.collect())
        }
        "opencode-free" => models_iter
            .filter(|model| ends(model, "-free") || model["id"] == "big-pickle")
            // The provider answers "Model is unavailable" for this one.
            .filter(|model| model["id"] != "deepseek-v4-flash-free")
            .map(|model| row(&model["id"], model["id"].clone(), &Value::Null))
            .collect(),
        "opencode-go" => models_iter
            .filter(|model| model["id"].is_string())
            .map(|model| row(&model["id"], model["id"].clone(), &Value::Null))
            .collect(),
        "mimo-free" => models_iter
            .filter(|model| {
                text(model, "id").starts_with("mimo")
                    || text(model, "name").to_lowercase().contains("mimo")
            })
            .map(|model| row(&model["id"], named(model), &Value::Null))
            .collect(),
        "minimax-code" => {
            let providers = models.first().and_then(|all| all["providers"].as_array());
            let mut providers = providers.into_iter().flatten();
            let minimax = providers.find(|provider| provider["providerId"] == "minimax");
            let found = minimax.and_then(|provider| provider["config"]["models"].as_object());
            let found = found.into_iter().flatten();
            let rows = found
                .filter(|(id, model)| !js::trim(id).is_empty() && js::is_object(model))
                .map(|(id, model)| {
                    let id = json!(id);
                    let context = js::to_number(&model["limit"]["context"]);
                    let context = Some(context).filter(|size| size.is_finite() && *size != 0.0);
                    let context = context.map_or(Value::Null, js::number);
                    row(&id, first(&[&model["name"], &id]), &context)
                });
            largest_first(rows.collect())
        }
        "airforce-free" => {
            let chat = |model: &Value| {
                let media = &model["media_type"];
                !js::truthy(media) || media == "chat" || media == "text"
            };
            let free = models_iter
                .filter(|model| model["tier"] == "free" || ends(model, ":free"))
                .filter(|model| model["supports_chat"] == true && chat(model));
            let rows = free.map(|m| row(&m["id"], named(m), &m["context_length"]));
            let mut rows: Vec<Value> = rows.collect();
            // Close to `localeCompare`: letter case does not decide the order.
            rows.sort_by_cached_key(|row| text(row, "id").to_lowercase());
            rows
        }
        _ => nous(models),
    }
}

fn suggested(handle: &Handle, uri: &Uri) -> (u16, Value) {
    // The query is read with the URL type at hand; the host is a placeholder.
    let whole = format!("http://localhost/?{}", uri.query().unwrap_or_default());
    let whole = reqwest::Url::parse(&whole).ok();
    let query = whole.iter().flat_map(|whole| whole.query_pairs());
    let query: Vec<(String, String)> = query
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
    let value = |name: &str| {
        let found = query.iter().find(|(key, _)| key == name);
        found.map_or("", |(_, value)| value.as_str())
    };
    let (url, kind) = (value("url"), value("type"));
    if url.is_empty() || kind.is_empty() {
        return (400, json!({"error": "Missing url or type"}));
    }
    if !LISTS.iter().any(|(_, known)| *known == kind) {
        return (400, json!({"error": "Unknown filter type"}));
    }
    if !LISTS.contains(&(url, kind)) {
        return (400, json!({"error": "Unknown model list address"}));
    }
    let rows = match fetch(handle, url) {
        Ok((200..300, body)) => {
            let raw = known(&[&body["data"], &body["models"], &body]);
            match raw {
                Value::Array(models) => filtered(kind, &models),
                Value::Object(_) => filtered(kind, &[raw]),
                _ => Vec::new(),
            }
        }
        _ => Vec::new(),
    };
    (200, json!({"data": rows}))
}

fn kilo(handle: &Handle) -> (u16, Value) {
    let now = js_now();
    let saved = KILO.lock().map(|saved| saved.clone()).unwrap_or_default();
    if let Some((models, _)) = saved.as_ref().filter(|(_, at)| now - at < KILO_FRESH_MS) {
        return (200, json!({"models": models, "cached": true}));
    }
    let error = match fetch(handle, KILO_URL) {
        Ok((200..300, body)) if !body.is_null() => {
            let all = body["data"].as_array().into_iter().flatten();
            let free = all.filter(|model| model["isFree"] == true);
            let models: Vec<Value> = free
                .map(|model| {
                    let context = first(&[&model["context_length"], &json!(0)]);
                    let mut row = row(&model["id"], model["name"].clone(), &Value::Null);
                    row["isFree"] = json!(true);
                    row["context_length"] = context;
                    row
                })
                .collect();
            if let Ok(mut saved) = KILO.lock() {
                *saved = Some((models.clone(), now));
            }
            return (200, json!({"models": models, "cached": false}));
        }
        Ok((200..300, _)) => "Kilo API sent no JSON".to_owned(),
        Ok((status, _)) => format!("Kilo API returned {status}"),
        Err(error) => error,
    };
    if let Some((models, _)) = saved {
        let answer = json!({"models": models, "cached": true, "warning": error});
        return (200, answer);
    }
    let error = format!("Failed to fetch Kilo models: {error}");
    (502, json!({"models": [], "error": error}))
}

fn run(database: &Database, handle: &Handle, method: &str, uri: &Uri) -> (u16, Value) {
    match (method, uri.path()) {
        (_, "/api/providers/suggested-models") => suggested(handle, uri),
        (_, "/api/providers/kilo/free-models") => kilo(handle),
        ("GET", _) => nr_catalog_sync::status(&database.data_dir()),
        _ => nr_catalog_sync::sync_now(handle, &database.data_dir()),
    }
}

pub async fn handle(req: Request) -> Response {
    let handle = Handle::current();
    serve(req, move |database, method, uri, _body| {
        run(database, &handle, method, uri)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::super::nr_chat_handler::nr_chat_live::tests_redirect::TARGET;
    use super::*;

    fn ids(rows: &[Value]) -> Vec<&str> {
        rows.iter().map(|row| text(row, "id")).collect()
    }

    #[test]
    fn the_filters_choose_like_the_original() {
        let free = json!({"prompt": "0", "completion": "0"});
        let rows = filtered(
            "openrouter-free",
            &[
                json!({"id": "small", "pricing": free, "context_length": 1000}),
                json!({"id": "a", "name": "A", "pricing": free, "context_length": 200_000}),
                json!({"id": "b", "name": "B", "pricing": free, "context_length": 300_000}),
                json!({"id": "paid", "pricing": {"prompt": "1"}, "context_length": 300_000}),
            ],
        );
        assert_eq!(ids(&rows), ["b", "a"]);
        assert_eq!(
            rows[0],
            json!({"id": "b", "name": "B", "contextLength": 300_000})
        );

        let list = ["x-free", "big-pickle", "deepseek-v4-flash-free", "y"];
        let list: Vec<Value> = list.iter().map(|id| json!({"id": id})).collect();
        assert_eq!(
            ids(&filtered("opencode-free", &list)),
            ["x-free", "big-pickle"]
        );
        assert_eq!(filtered("opencode-go", &list).len(), 4);

        let minimax = json!({"providers": [{"providerId": "minimax", "config": {"models": {
            "m1": {"limit": {"context": 10}}, "m2": {"name": "Two", "limit": {"context": 20}}}}}]});
        assert_eq!(ids(&filtered("minimax-code", &[minimax])), ["m2", "m1"]);

        let air = [
            json!({"id": "b:free", "supports_chat": true}),
            json!({"id": "A", "tier": "free", "supports_chat": true, "media_type": "text"}),
            json!({"id": "c:free", "supports_chat": true, "media_type": "image"}),
        ];
        assert_eq!(ids(&filtered("airforce-free", &air)), ["A", "b:free"]);

        let zero = json!({"prompt": "0", "completion": 0});
        let all = [
            json!({"id": "other/x", "pricing": zero, "context_length": 200_000}),
            json!({"id": "nousresearch/y", "pricing": zero, "context_length": 200_000}),
            json!({"id": "image", "pricing": zero, "context_length": 900_000,
                   "architecture": {"output_modalities": ["image"]}}),
        ];
        assert_eq!(
            ids(&filtered("nous-free", &all)),
            ["nousresearch/y", "other/x"]
        );
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "the redirect target is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_known_addresses_are_read_and_kilo_keeps_its_last_list() {
        let _turn = crate::db::take_turn();
        let hits = std::sync::Arc::new(Mutex::new(0));
        let count = std::sync::Arc::clone(&hits);
        let app = axum::Router::new().fallback(move || {
            *count.lock().unwrap() += 1;
            async {
                axum::Json(json!({"data": [{"id": "k", "name": "K", "isFree": true}, {"id": "p"}]}))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *TARGET.lock().unwrap() = Some(format!("http://{address}"));
        let handle = Handle::current();
        let task = tokio::task::spawn_blocking(move || {
            let ask = |query: &str| {
                let uri = format!("/api/providers/suggested-models?{query}");
                suggested(&handle, &uri.parse().unwrap())
            };
            for query in [
                "",
                "url=https://openrouter.ai/api/v1/models&type=openai",
                "url=http://169.254.169.254/&type=opencode-go",
                "url=https://openrouter.ai/api/v1/models&type=opencode-go",
                "url=https://opencode.ai@127.0.0.1/&type=opencode-go",
            ] {
                assert_eq!(ask(query).0, 400, "{query}");
            }
            assert_eq!(*hits.lock().unwrap(), 0);
            let (status, body) =
                ask("url=https://opencode.ai/inference/go/v1/models&type=opencode-go");
            assert_eq!((status, body["data"].as_array().unwrap().len()), (200, 2));

            *KILO.lock().unwrap() = None;
            let (status, body) = kilo(&handle);
            assert_eq!((status, &body["cached"]), (200, &json!(false)));
            assert_eq!(body["models"].as_array().unwrap().len(), 1);
            assert_eq!(kilo(&handle).1["cached"], true);
            assert_eq!(*hits.lock().unwrap(), 2);
            // Old, and the provider cannot be reached: the last list with a warning.
            KILO.lock().unwrap().as_mut().unwrap().1 = 0;
            *TARGET.lock().unwrap() = Some("http://127.0.0.1:1".into());
            let (status, body) = kilo(&handle);
            assert_eq!((status, &body["cached"]), (200, &json!(true)));
            assert!(body["warning"].is_string());
            *KILO.lock().unwrap() = None;
            assert_eq!(kilo(&handle).0, 502);
        });
        task.await.unwrap();
        *TARGET.lock().unwrap() = None;
    }
}
