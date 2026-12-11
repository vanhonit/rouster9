//! B1 differential probe — runs the ported guard decision core (`nr_auth::guard`) over the
//! same scenario spec the Node harness (`rust/testkit/b1-guard-diff.mjs`) generated, reading
//! the SAME SQLite snapshots the original seeded (via `nr-db` repos) and the same machine
//! identity (via `nr-paths`), and writes canonical per-scenario results for a byte compare.
//!
//! One process per settings state (the DB layer is process-global):
//!   b1_guard_probe <scratch-dir> --state S1
//! with DATA_DIR pointing at <scratch-dir>/S1/data and results landing in
//! <scratch-dir>/rust-results-S1.json.
//!
//! Security: the spec carries only harness-fake identity material (random per run, never
//! printed); results contain statuses/locations/static bodies, never tokens or keys.
use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use nr_db::repos;
use nr_db::{Clock, Deps, EnvSource, RandomSource, SystemClock};

// ---------------------------------------------------------------- deterministic randomness
/// Read-only probe: no transaction draws a savepoint name; the suffix is still deterministic.
struct DetRandom;

impl RandomSource for DetRandom {
    fn savepoint_suffix(&self) -> String {
        "i".to_string()
    }
    fn random_bytes(&self, n: usize) -> Vec<u8> {
        vec![0u8; n]
    }
}

// ---------------------------------------------------------------- fakes for unused services
struct DetUuid;

impl nr_db::services::UuidGen for DetUuid {
    fn uuid_v4(&self) -> String {
        "00000000-0000-4000-8000-000000000000".to_string()
    }
}

struct DetApiKey;

impl nr_db::services::ApiKeyGen for DetApiKey {
    fn generate_api_key_with_machine(&self, machine_id: &str) -> nr_db::Result<Value> {
        Ok(json!({ "key": format!("sk-fake-{machine_id}"), "displayName": "fake" }))
    }
}

struct DetPricing;

impl nr_db::services::PricingSource for DetPricing {
    fn provider_pricing(&self) -> Value {
        json!({})
    }
    fn resolve_pricing(&self, _provider: &Value, _model: &Value) -> Value {
        Value::Null
    }
    fn is_free_model(&self, _model: &Value) -> bool {
        false
    }
    fn catalog_pricing(&self, _provider: &Value, _model: &Value) -> Option<Value> {
        None
    }
    fn calculate_cost_from_tokens(&self, _tokens: &Value, _pricing: &Value) -> f64 {
        0.0
    }
}

struct MapEnv;

impl EnvSource for MapEnv {
    fn var(&self, name: &str) -> Option<String> {
        // HEADROOM_URL must stay unset to match the Node harness env.
        if name == "HEADROOM_URL" {
            None
        } else {
            std::env::var_os(name).map(|v| v.to_string_lossy().into_owned())
        }
    }
}

// ---------------------------------------------------------------- spec/URL helpers
fn parse_path(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let after_authority = rest.find('/').map(|i| &rest[i..]).unwrap_or("/");
    after_authority
        .split(['?', '#'])
        .next()
        .unwrap_or("/")
        .to_string()
}

/// `request.nextUrl.searchParams.get("key")`: first `key` pair, URL-decoded. The harness
/// only uses plain hex/base64url key values, so raw percent-decoding agrees with the JS.
fn parse_query_key(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let query = rest.split_once('?')?.1.split('#').next()?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == "key" {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `request.cookies` as NextRequest parses the Cookie header: `a=b; c=d`, trimmed, first `=`
/// splits name and value. Harness cookie values (JWTs, words) never contain `;` or spaces.
fn parse_cookies(header: Option<&String>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(h) = header else {
        return out;
    };
    for part in h.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let (name, value) = part.split_once('=').unwrap_or((part, ""));
        out.insert(name.to_string(), value.to_string());
    }
    out
}

fn guard_settings(v: &Value) -> nr_auth::guard::GuardSettings {
    nr_auth::guard::GuardSettings {
        require_login: v.get("requireLogin").and_then(|x| x.as_bool()),
        tunnel_dashboard_access: v.get("tunnelDashboardAccess").and_then(|x| x.as_bool()),
        tunnel_url: v
            .get("tunnelUrl")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
        tailscale_url: v
            .get("tailscaleUrl")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

/// The canonical record, property order matching the Node harness (body, id, kind, location,
/// status). Missing optional fields are absent on both sides.
fn record(id: &str, d: nr_auth::guard::Decision) -> Value {
    use nr_auth::guard::Decision;
    let mut o = Map::new();
    match d {
        Decision::Next => {
            o.insert("id".into(), json!(id));
            o.insert("kind".into(), json!("next"));
            o.insert("status".into(), json!(nr_auth::guard::NEXT_STATUS));
        }
        Decision::Json { status, body } => {
            o.insert("body".into(), json!(body));
            o.insert("id".into(), json!(id));
            o.insert("kind".into(), json!("json"));
            o.insert("status".into(), json!(status));
        }
        Decision::Redirect { status, location } => {
            o.insert("id".into(), json!(id));
            o.insert("kind".into(), json!("redirect"));
            o.insert("location".into(), json!(location));
            o.insert("status".into(), json!(status));
        }
    }
    Value::Object(o)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let scratch = args
        .next()
        .expect("usage: b1_guard_probe <scratch-dir> --state S1");
    let state = args
        .next()
        .and_then(|a| {
            a.strip_prefix("--state=")
                .map(str::to_owned)
                .or_else(|| if a == "--state" { args.next() } else { None })
        })
        .expect("--state S<N> required");

    let spec_text = std::fs::read_to_string(format!("{scratch}/spec.json")).expect("spec.json");
    let spec: Value = serde_json::from_str(&spec_text).expect("spec.json parse");
    let jwt_secret = spec["jwt_secret"].as_str().expect("jwt_secret").to_owned();
    let expected_cli = spec["cli_token"].as_str().expect("cli_token").to_owned();

    // DB open over the state snapshot; migrations are _meta-version-gated, so re-opening a
    // DB the Node original already migrated is a no-op.
    let host = nr_paths::Host::current();
    let data_dir = nr_paths::get_data_dir(&host).expect("get_data_dir");
    let driver = nr_db::init(
        &host,
        &data_dir,
        nr_db::InitOptions {
            clock: Arc::new(SystemClock),
            random: Arc::new(DetRandom),
            deps: Arc::new(Deps {
                uuid: Box::new(DetUuid),
                api_key: Box::new(DetApiKey),
                pricing: Box::new(DetPricing),
                env: Box::new(MapEnv),
            }),
            app_version: nr_db::backup::get_app_version(),
            utc_offset_secs: 0,
            recorder: None,
        },
    )
    .expect("nr_db::init");

    let ctx = driver.ctx();
    let settings = repos::call(&ctx, "getSettings", &[])
        .expect("getSettings is a known repo call")
        .expect("getSettings");
    let guard_settings = guard_settings(&settings);

    // Machine identity from the same files the Node side seeded.
    let identity = nr_paths::MachineIdentity::new(host.clone(), &data_dir);
    let cli_token = identity
        .get_consistent_machine_id(Some(nr_paths::machine_id::CLI_AUTH_SALT))
        .expect("cli token");
    if cli_token != expected_cli {
        panic!(
            "cli token drift: nr-paths computed {} chars, spec says {} chars",
            cli_token.len(),
            expected_cli.len()
        );
    }

    let now_sec = SystemClock
        .date_now()
        .checked_div(1000)
        .expect("epoch seconds") as u64;

    let lookup = |key: &str| -> bool {
        match repos::call(&ctx, "validateApiKey", &[Value::String(key.to_owned())]) {
            Some(Ok(v)) => v.as_bool().unwrap_or(false),
            _ => false,
        }
    };
    let env = nr_auth::guard::GuardEnv {
        cli_token: &cli_token,
        jwt_secret: &jwt_secret,
        now_sec,
        api_key_lookup: &lookup,
    };

    let scenarios = spec["scenarios"].as_array().expect("scenarios");
    let mut records = Vec::new();
    for sc in scenarios {
        if sc["state"].as_str() != Some(state.as_str()) {
            continue;
        }
        let id = sc["id"].as_str().expect("scenario id");
        // The effective url is what the original's guard actually saw (NextRequest/NextURL
        // rewrites loopback IP hosts to "localhost"); fall back to the spec url.
        let url = sc["url_effective"]
            .as_str()
            .unwrap_or_else(|| sc["url"].as_str().expect("url"));
        let headers: HashMap<String, String> = sc["headers"]
            .as_object()
            .map(|o| {
                o.iter()
                    .map(|(k, v)| {
                        // The fetch Headers API strips outer HTTP whitespace from values; the
                        // source only ever sees the trimmed form (e.g. "Bearer " -> "Bearer").
                        let value = v.as_str().unwrap_or_default();
                        let value =
                            value.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r'));
                        (k.to_lowercase(), value.to_string())
                    })
                    .collect()
            })
            .unwrap_or_default();
        let cookies = parse_cookies(headers.get("cookie"));
        let query_key = parse_query_key(url);
        let req = nr_auth::guard::GuardRequest {
            method: sc["method"].as_str().unwrap_or("GET"),
            path: &parse_path(url),
            url,
            query_key: query_key.as_deref(),
            headers: &headers,
            cookies: &cookies,
            node_env_development: sc["node_env"].as_str() == Some("development"),
            peer_token_env: sc["peer_env"].as_str(),
        };
        records.push(record(
            id,
            nr_auth::guard::decide(&req, Some(&guard_settings), &env),
        ));
    }

    let out = format!("{scratch}/rust-results-{state}.json");
    std::fs::write(
        &out,
        format!("{}\n", serde_json::to_string(&records).expect("encode")),
    )
    .expect("write results");
    eprintln!(
        "B1_PROBE state={state} scenarios={} out={out}",
        records.len()
    );
}
