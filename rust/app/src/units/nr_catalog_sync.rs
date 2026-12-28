//! The model catalog of a running server: the sync of models.dev (src/lib/modelCatalog/sync.js) and
//! the two sources `getCapabilitiesForModel` reads at run time (catalogOverride.js,
//! customCapsOverride.js), installed as src/instrumentation.js does. The rules are in
//! `nr_catalog::{sync, overlay}`. Standalone only: in the hybrid the original owns the file.
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use nr_catalog::Catalog;
use nr_catalog::overlay::{self, Declared, Overlay};
use nr_catalog::sync::{URL, VERSION, build, slim, thinking};
use nr_db::js;
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;

use super::super::nr_manage::js_now;
use super::super::nr_probe::nr_model_discovery;
use super::fetch_raw;
use crate::db::Database;

const FETCH_TIMEOUT: Duration = Duration::from_secs(60);
const INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const STARTUP_DELAY: Duration = Duration::from_secs(60);
const RETRY_DELAY: Duration = Duration::from_secs(30 * 60);
/// How long a ticked box takes at most to reach the next request.
const DECLARED_TTL: Duration = Duration::from_secs(5);

struct State {
    running: bool,
    last_sync: Value,
    last_error: Value,
    last_result: Value,
    etag: Value,
    file_version: Value,
}

static STATE: Mutex<State> = Mutex::new(State {
    running: false,
    last_sync: Value::Null,
    last_error: Value::Null,
    last_result: Value::Null,
    etag: Value::Null,
    file_version: Value::Null,
});

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn catalog_file(data_dir: &str) -> PathBuf {
    Path::new(data_dir).join("model-catalog.json")
}

fn count(value: &Value) -> usize {
    value.as_object().map_or(0, Map::len)
}

/// `GET /api/models/catalog-sync`
pub(super) fn status(data_dir: &str) -> (u16, Value) {
    let path = catalog_file(data_dir);
    let text = std::fs::read_to_string(&path).ok();
    let held = text.and_then(|text| {
        let parsed = js::parse(&text)?;
        let mut held = Map::new();
        if let Some(synced) = parsed.get("syncedAt") {
            held.insert("syncedAt".into(), synced.clone());
        }
        held.insert("models".into(), json!(count(&parsed["models"])));
        held.insert("providers".into(), json!(count(&parsed["providers"])));
        held.insert("bytes".into(), json!(text.len()));
        Some(held)
    });
    let state = state();
    let answer = json!({
        "running": state.running,
        "lastSync": state.last_sync,
        "lastError": state.last_error,
        "lastResult": state.last_result,
        "etag": state.etag,
        "fileVersion": state.file_version,
        "file": path.to_string_lossy(),
        "url": URL,
        "intervalMs": INTERVAL.as_millis() as u64,
        "catalog": held,
    });
    (200, answer)
}

/// `POST /api/models/catalog-sync`
pub(super) fn sync_now(handle: &Handle, data_dir: &str) -> (u16, Value) {
    match sync(handle, data_dir) {
        Some(result) => (200, json!({"success": true, "result": result})),
        None => {
            let error = state().last_error.clone();
            let error = if js::truthy(&error) {
                error
            } else {
                json!("sync in progress")
            };
            (503, json!({"error": error}))
        }
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let mut draft = path.as_os_str().to_owned();
    draft.push(".tmp");
    let written = std::fs::write(&draft, text).and_then(|()| std::fs::rename(&draft, path));
    written.map_err(|error| error.to_string())
}

/// One sync: its summary, or `None` when it failed or another one is running. Blocking.
fn sync(handle: &Handle, data_dir: &str) -> Option<Value> {
    let known = {
        let mut state = state();
        if state.running {
            return None;
        }
        state.running = true;
        // A file of an older version is built again even when nothing changed upstream.
        let current = state.file_version == json!(VERSION);
        state.etag.as_str().filter(|_| current).map(str::to_owned)
    };
    let done = download(handle, data_dir, known);
    let mut state = state();
    state.running = false;
    match done {
        Ok(result) => {
            if result["status"] == "updated" {
                state.etag = result["etag"].clone();
                state.file_version = json!(VERSION);
            }
            state.last_sync = json!(js_now());
            state.last_error = Value::Null;
            state.last_result = result.clone();
            Some(result)
        }
        Err(error) => {
            eprintln!("[modelCatalog] sync failed: {error}");
            state.last_error = json!(error);
            None
        }
    }
}

fn download(handle: &Handle, data_dir: &str, known: Option<String>) -> Result<Value, String> {
    let etag = known.map(|etag| ("If-None-Match".to_owned(), etag));
    let (status, headers, bytes) = fetch_raw(handle, URL, etag, FETCH_TIMEOUT)?;
    if status == 304 {
        return Ok(json!({"status": "unchanged"}));
    }
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    let upstream: Map<String, Value> =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let etag = headers.into_iter().find(|(name, _)| name == "etag");
    let etag = etag.map(|(_, etag)| etag).filter(|etag| !etag.is_empty());
    let tables = Catalog::load().map_err(|error| error.to_string())?;
    let Value::Object(built) = build(&upstream, &tables) else {
        return Err("the catalog is not an object".into());
    };
    let (models, providers) = (count(&built["models"]), count(&built["providers"]));
    let mut file = Map::new();
    file.insert("v".into(), json!(VERSION));
    file.insert("etag".into(), json!(etag));
    file.insert("syncedAt".into(), json!(js_now()));
    file.extend(built);
    file.insert("thinking".into(), thinking(&upstream, &tables));
    let text = Value::Object(file).to_string();
    write_atomic(&catalog_file(data_dir), &text)?;
    let raw = Path::new(data_dir).join("model-catalog-raw.json");
    write_atomic(&raw, &slim(&upstream).to_string())?;
    eprintln!("[modelCatalog] {models} models, {providers} providers");
    Ok(json!({
        "status": "updated",
        "etag": etag,
        "bytes": text.len(),
        "models": models,
        "providers": providers,
    }))
}

/// The tag is in the written file, so a restart does not download an unchanged catalog again.
fn restore(data_dir: &str) {
    let path = catalog_file(data_dir);
    let text = std::fs::read_to_string(&path).ok();
    let Some(parsed) = text.as_deref().and_then(js::parse) else {
        return;
    };
    let written = std::fs::metadata(&path).and_then(|file| file.modified());
    let written = written.ok();
    let written = written.and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
    let or = |value: &Value, other: Value| match js::truthy(value) {
        true => value.clone(),
        false => other,
    };
    let mut state = state();
    state.etag = or(&parsed["etag"], Value::Null);
    // A file from before the thinking rules is downloaded again, unchanged upstream or not.
    let version = or(&parsed["v"], json!(1));
    state.file_version = if parsed["thinking"].is_object() {
        version
    } else {
        json!(0)
    };
    state.last_sync = json!(written.map(|time| time.as_millis() as u64));
}

/// What the user ticked for custom models. A lookup never waits: it uses the copy at hand, and an
/// old copy is read again in the background.
struct Ticked {
    database: Arc<Database>,
    held: Mutex<(Instant, bool, Arc<Declared>)>,
}

impl Ticked {
    fn read(database: &Database) -> Option<Arc<Declared>> {
        let models = database.call("getCustomModels", &[])?.ok()?;
        let nodes = database.call("getProviderNodes", &[])?.ok()?;
        Some(Arc::new(Declared::from_rows(&models, &nodes)))
    }

    fn held(&self) -> MutexGuard<'_, (Instant, bool, Arc<Declared>)> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn get(self: &Arc<Self>, handle: &Handle) -> Arc<Declared> {
        let mut held = self.held();
        if !held.1 && held.0.elapsed() > DECLARED_TTL {
            held.1 = true;
            let this = Arc::clone(self);
            handle.spawn_blocking(move || {
                let fresh = Self::read(&this.database);
                let mut held = this.held();
                // A failed read keeps the previous copy and waits for the next turn.
                let declared = fresh.unwrap_or_else(|| Arc::clone(&held.2));
                *held = (Instant::now(), false, declared);
            });
        }
        Arc::clone(&held.2)
    }
}

/// Installs both sources and starts the daily sync; `MODEL_CATALOG_SYNC=off` leaves the sync out.
pub(crate) fn start(database: &Arc<Database>) {
    let handle = Handle::current();
    let data_dir = database.data_dir();
    let first = Ticked::read(database).unwrap_or_default();
    let ticked = Arc::new(Ticked {
        database: Arc::clone(database),
        held: Mutex::new((Instant::now(), false, first)),
    });
    let reader = handle.clone();
    let declared = Box::new(move || ticked.get(&reader));
    overlay::install(Some(Arc::new(Overlay::new(
        catalog_file(&data_dir),
        declared,
    ))));

    let switch = std::env::var("MODEL_CATALOG_SYNC").unwrap_or_default();
    if switch.eq_ignore_ascii_case("off") {
        return;
    }
    restore(&data_dir);
    let database = Arc::clone(database);
    tokio::spawn(async move {
        let mut delay = STARTUP_DELAY;
        loop {
            tokio::time::sleep(delay).await;
            let (handle, data_dir) = (handle.clone(), data_dir.clone());
            let database = Arc::clone(&database);
            let round = move || {
                let done = sync(&handle, &data_dir)?;
                if let Err(error) = nr_model_discovery::run(&database, &handle, &data_dir) {
                    eprintln!("[newModels] {error}");
                }
                Some(done)
            };
            let done = tokio::task::spawn_blocking(round).await;
            delay = match done {
                Ok(Some(_)) => INTERVAL,
                _ => RETRY_DELAY,
            };
        }
    });
}

#[cfg(test)]
mod tests {
    use super::super::super::nr_chat_handler::nr_chat_live::tests_redirect::TARGET;
    use super::*;
    use axum::http::{HeaderMap, StatusCode, header};
    use axum::response::IntoResponse;

    #[expect(
        clippy::await_holding_lock,
        reason = "the redirect target is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_sync_writes_both_files_then_keeps_them_when_nothing_changed_or_upstream_fails() {
        let _turn = crate::db::take_turn();
        let app = axum::Router::new().fallback(|headers: HeaderMap| async move {
            if headers
                .get("if-none-match")
                .is_some_and(|tag| tag == "\"one\"")
            {
                return StatusCode::NOT_MODIFIED.into_response();
            }
            let body = json!({"mygate": {"models": {"org/M-1": {
                "limit": {"context": 5000, "output": 70},
                "modalities": {"input": ["text", "image"]},
                "cost": {"input": 0.1, "output": 0.2},
            }}}});
            ([(header::ETAG, "\"one\"")], axum::Json(body)).into_response()
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *TARGET.lock().unwrap() = Some(format!("http://{address}"));
        let folder = std::env::temp_dir().join(format!("catalog-sync-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let data_dir = folder.to_string_lossy().into_owned();
        let handle = Handle::current();
        let task = tokio::task::spawn_blocking(move || {
            let (code, answer) = sync_now(&handle, &data_dir);
            assert_eq!(
                (code, &answer["result"]["status"]),
                (200, &json!("updated"))
            );
            let read = |name: &str| {
                let text = std::fs::read_to_string(Path::new(&data_dir).join(name)).unwrap();
                serde_json::from_str::<Value>(&text).unwrap()
            };
            let file = read("model-catalog.json");
            assert_eq!((&file["v"], &file["etag"]), (&json!(3), &json!("\"one\"")));
            assert_eq!(file["models"]["mygate:m-1"], json!({"vision": true}));
            assert_eq!(
                file["providers"]["mygate"]["org/M-1"],
                json!({"contextWindow": 5000, "maxOutput": 70})
            );
            assert_eq!(file["prices"]["mygate:m-1"]["reasoning"], 0.2);
            assert_eq!(
                read("model-catalog-raw.json")["mygate"]["org/M-1"],
                json!({"i": ["image"], "c": 5000, "o": 70})
            );
            assert!(!Path::new(&data_dir).join("model-catalog.json.tmp").exists());

            // The same tag: nothing is written.
            let (code, answer) = sync_now(&handle, &data_dir);
            assert_eq!(
                (code, &answer["result"]),
                (200, &json!({"status": "unchanged"}))
            );
            assert_eq!(read("model-catalog.json"), file);

            // Upstream is gone: the old file stays and the status names the error.
            *TARGET.lock().unwrap() = Some("http://127.0.0.1:1".into());
            assert_eq!(sync_now(&handle, &data_dir).0, 503);
            assert_eq!(read("model-catalog.json"), file);
            let shown = status(&data_dir).1;
            assert!(shown["lastError"].is_string());
            assert_eq!(shown["running"], false);
            assert_eq!(shown["catalog"]["models"], 1);
            std::fs::remove_dir_all(&data_dir).unwrap();
        });
        let done = task.await;
        *TARGET.lock().unwrap() = None;
        done.unwrap();
    }
}
