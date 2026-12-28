//! New models without a release of 9router. Once a day, after the sync of models.dev, each active
//! account is asked which models it may use. The first answer of a provider is only remembered; a
//! model that appears later and is not listed here yet is saved as a custom model, so the pages and
//! `/v1/models` show it. A model the user deletes again stays deleted.
//!
//! Not in the original. Standalone only. `MODEL_CATALOG_SYNC=off` stops this too.
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::*;

/// The lists `provider_probes.json` does not hold. Claude: `models/route.js` of the original.
static LISTS: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "claude": {"method": "GET", "url": "https://api.anthropic.com/v1/models?limit=1000", "headers": [
            ["Authorization", format!("Bearer {KEY}")],
            ["Anthropic-Version", "2023-06-01"],
            ["Anthropic-Beta", "oauth-2025-04-20"],
        ]},
        "glm": {"method": "GET", "url": "https://api.z.ai/api/coding/paas/v4/models", "headers": [
            ["Authorization", format!("Bearer {KEY}")],
        ]},
    })
});
/// OpenRouter resells hundreds of models: its new ones are not news.
const SKIPPED: [&str; 1] = ["openrouter"];
const NOT_CHAT: [&str; 11] = [
    "embed",
    "image",
    "tts",
    "whisper",
    "transcribe",
    "audio",
    "realtime",
    "moderation",
    "rerank",
    "speech",
    "video",
];

type Seen = BTreeMap<String, BTreeSet<String>>;

/// Id and name of every chat model in an answer.
fn chat_models(data: &Value) -> Vec<(String, String)> {
    let rows = model_rows(data).into_iter().filter_map(|row| {
        let first = |names: [&str; 3]| {
            let mut found = names.iter().map(|name| text(&row, name));
            found.find(|value| !value.is_empty()).map(str::to_owned)
        };
        let id = first(["id", "slug", "model"])?;
        let name = first(["display_name", "displayName", "name"]).unwrap_or_else(|| id.clone());
        let lower = id.to_lowercase();
        let chat = !NOT_CHAT.iter().any(|word| lower.contains(word));
        (chat && row["visibility"] != "hide").then_some((id, name))
    });
    rows.collect()
}

/// What one account may use. `Ok(None)`: this provider has no list to ask.
fn ask(context: &Context<'_>, row: &Value) -> Result<Option<Vec<(String, String)>>, String> {
    let provider = text(row, "provider");
    let probe = [&LISTS[provider], &PROBES[provider]["models"]];
    let Some(probe) = probe.into_iter().find(|probe| probe.is_object()) else {
        return Ok(None);
    };
    let login = row["authType"] != "apikey";
    if SKIPPED.contains(&provider) || (login && !context.logins) {
        return Ok(None);
    }
    let fresh = if login {
        renewed(context.database, &context.handle, row, false)?
    } else {
        row.clone()
    };
    let key = text(&fresh, if login { "accessToken" } else { "apiKey" });
    if !usable_key(key) {
        return Ok(None);
    }
    let proxy = &row["providerSpecificData"];
    let answer = send_probe(&context.handle, probe, key, proxy, LIST_TIMEOUT);
    let (status, body) = answer.map_err(|error| match error {
        Fail::Refused(error) | Fail::Network(error) => error,
    })?;
    if !is_ok(status) {
        return Err(format!("HTTP {status}"));
    }
    let data = js::parse(&body).ok_or("the answer is not JSON")?;
    Ok(Some(chat_models(&data)).filter(|models| !models.is_empty()))
}

/// The models to add, and everything seen so far. The first list of a provider adds nothing.
fn news(
    listed: Vec<(String, String)>,
    seen: Option<&BTreeSet<String>>,
    known: &BTreeSet<String>,
) -> (Vec<(String, String)>, BTreeSet<String>) {
    let mut all = seen.cloned().unwrap_or_default();
    let mut added = Vec::new();
    for (id, name) in listed {
        if all.insert(id.clone()) && seen.is_some() && !known.contains(&id) {
            added.push((id, name));
        }
    }
    (added, all)
}

/// One round over all accounts: how many models were added. Blocking.
pub(in crate::units) fn run(
    database: &Database,
    handle: &Handle,
    data_dir: &str,
) -> Result<usize, String> {
    let switch = std::env::var("NR_RUST_LOGINS").ok();
    let context = Context {
        database,
        handle: handle.clone(),
        logins: owns_logins(true, switch.as_deref()),
        local: true,
    };
    let read = |name: &str, args: &[Value]| {
        let answer = database.call(name, args).ok_or("the database is closed")?;
        answer.map_err(|error| format!("{name}: {error}"))
    };
    let file = Path::new(data_dir).join("model-discovery.json");
    let mut seen: Seen = match std::fs::read_to_string(&file) {
        // A damaged file must not turn every old model into a new one: start over.
        Ok(text) => serde_json::from_str(&text).unwrap_or_default(),
        Err(_) => Seen::new(),
    };
    let accounts = read("getProviderConnections", &[json!({"isActive": true})])?;
    let mut lists: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for row in accounts.as_array().into_iter().flatten() {
        let provider = text(row, "provider");
        match ask(&context, row) {
            Ok(Some(models)) => lists.entry(provider.to_owned()).or_default().extend(models),
            Ok(None) => {}
            Err(error) => eprintln!("[newModels] {provider}: {error}"),
        }
    }

    let catalog = Catalog::load().map_err(|error| error.to_string())?;
    let custom = read("getCustomModels", &[])?;
    let mut day = js::iso_string(js_now());
    day.truncate("2026-12-28".len());
    let mut count = 0;
    for (provider, listed) in lists {
        let ui = catalog.ui_provider(&provider);
        let alias = ui.and_then(|ui| ui.alias.as_deref()).unwrap_or(&provider);
        let own = catalog.provider_by_id_or_alias(&provider);
        let own = own.into_iter().flat_map(|own| &own.models);
        let mut known: BTreeSet<String> = own.map(|model| model.id.clone()).collect();
        let mine = custom.as_array().into_iter().flatten();
        let mine =
            mine.filter(|row| [alias, provider.as_str()].contains(&text(row, "providerAlias")));
        known.extend(mine.map(|row| text(row, "id").to_owned()));

        let (added, all) = news(listed, seen.get(&provider), &known);
        for (id, name) in added {
            let name = format!("{name} (new, {day})");
            let row = json!({"providerAlias": alias, "id": id, "type": "llm", "name": name});
            read("addCustomModel", &[row])?;
            eprintln!("[newModels] added {alias}/{id}");
            count += 1;
        }
        seen.insert(provider, all);
    }
    let text = serde_json::to_string(&seen).map_err(|error| error.to_string())?;
    std::fs::write(&file, text).map_err(|error| error.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::super::super::nr_chat_handler::nr_chat_live::tests_redirect::TARGET;
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_visible_chat_models_count() {
        let data = json!({"models": [
            {"slug": "gpt-9", "display_name": "GPT-9"}, {"slug": "gpt-hidden", "visibility": "hide"},
            {"id": "gpt-image-9"}, {"id": "text-embedding-9"}, {"name": "no id"},
        ]});
        assert_eq!(
            chat_models(&data),
            [("gpt-9".to_owned(), "GPT-9".to_owned())]
        );
    }

    #[expect(
        clippy::await_holding_lock,
        reason = "nr_db runtime state is process-wide"
    )]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_model_that_appears_later_is_added_once_and_stays_deleted() {
        let _turn = crate::db::take_turn();
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_string_lossy().into_owned();
        let database = Arc::new(Database::start_standalone(dir.clone()).unwrap());
        let account = json!({"provider": "deepseek", "authType": "apikey", "name": "one",
            "apiKey": "made-up-key", "isActive": true});
        database
            .call("createProviderConnection", &[account])
            .unwrap()
            .unwrap();

        let listed = Arc::new(Mutex::new(vec!["deepseek-old-9"]));
        let answer = Arc::clone(&listed);
        let app = axum::Router::new().fallback(move || {
            let ids = answer.lock().unwrap().clone();
            let rows: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
            async move { axum::Json(json!({"data": rows})) }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        *TARGET.lock().unwrap() = Some(format!("http://{address}"));

        let round = || {
            let (database, dir, handle) = (Arc::clone(&database), dir.clone(), Handle::current());
            tokio::task::spawn_blocking(move || run(&database, &handle, &dir))
        };
        let first = round().await.unwrap();
        listed
            .lock()
            .unwrap()
            .extend(["deepseek-new-9", "deepseek-v4-pro"]);
        let second = round().await.unwrap();
        let custom = database.call("getCustomModels", &[]).unwrap().unwrap();
        let args = [
            json!({"providerAlias": custom[0]["providerAlias"], "id": "deepseek-new-9", "type": "llm"}),
        ];
        database.call("deleteCustomModel", &args).unwrap().unwrap();
        let third = round().await.unwrap();
        let left = database.call("getCustomModels", &[]).unwrap().unwrap();
        // A provider that stops answering changes nothing.
        *TARGET.lock().unwrap() = Some("http://127.0.0.1:1".into());
        let down = round().await.unwrap();
        *TARGET.lock().unwrap() = None;
        server.abort();
        nr_db::runtime::reset();

        assert_eq!([first, second, third, down], [Ok(0), Ok(1), Ok(0), Ok(0)]);
        assert_eq!(custom.as_array().unwrap().len(), 1, "{custom}");
        assert_eq!(custom[0]["id"], "deepseek-new-9");
        assert!(
            custom[0]["name"].as_str().unwrap().contains("(new, 20"),
            "{custom}"
        );
        assert_eq!(left, json!([]));
    }
}
