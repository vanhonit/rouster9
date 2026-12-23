//! Port of src/lib/db/repos/usageRepo.js, part 1: the module state, the pending-request counters
//! and their timers, the stats emitter, the connection-map cache, the recent ring,
//! `saveRequestUsage` and `getActiveRequests`. The readers are in `usage_stats.rs`.
//!
//! The module state lives on `global` in the original (usageRepo.js:19-30), so it is
//! process-wide here too; JS objects keep insertion order, so the counters are JSON objects.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde_json::{Map, Value, json};

use super::Ctx;
use crate::clock::Clock;
use crate::error::{Error, Result};
use crate::{helpers, js, runtime};

// usageRepo.js:14-17
const PENDING_IDLE_TIMEOUT_MS: i64 = 15 * 60 * 1000;
const ERROR_HIGHLIGHT_MS: i64 = 10 * 1000;
const RING_CAP: usize = 50;
const CONN_CACHE_TTL_MS: i64 = 30_000;

/// One unfinished request: the state one `finish` closure captures (usageRepo.js:194-220).
struct PendingRequest {
    key: String,
    generation: u64,
    model_key: String,
    connection_id: Value,
    provider: Value,
    timer: Option<u64>,
}

struct State {
    /// `pendingRequests`: `{ byModel: {}, byAccount: {} }`.
    pending: Value,
    /// `lastErrorProvider`: `{ provider: "", ts: 0 }` plus the source's `timer` field.
    last_error: (String, i64),
    last_error_timer: Option<u64>,
    /// `pendingGroups`: the `JSON.stringify([connectionId, model, provider])` key → the group
    /// `{ provider, generation, requests: [request ids] }` (JS Map keeps insertion order, so
    /// the counters are JSON objects; `generation` is the group object's identity: the handle
    /// of a deleted group never matches a new group created for the same key).
    groups: Map<String, Value>,
    /// Every unfinished request by its request id; finished requests are removed.
    requests: HashMap<u64, PendingRequest>,
    next_request_id: u64,
    next_generation: u64,
    /// The handles handed out as opaque `pending#N` ids (the probe ops and the Rust callers).
    handles: HashMap<u64, u64>,
    next_handle: u64,
    /// `recentRing`: `{ items: [], initialized: false }`.
    ring: Vec<Value>,
    ring_initialized: bool,
    /// `connCache`: `{ map: {}, ts: 0 }`.
    conn_cache: Value,
    conn_cache_ts: i64,
    /// `statsEmitTimers`: `{ pending: null, update: null }`.
    emit_pending: Option<u64>,
    emit_update: Option<u64>,
}

fn state() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(State {
            pending: json!({ "byModel": {}, "byAccount": {} }),
            last_error: (String::new(), 0),
            last_error_timer: None,
            groups: Map::new(),
            requests: HashMap::new(),
            next_request_id: 1,
            next_generation: 1,
            handles: HashMap::new(),
            next_handle: 0,
            ring: Vec::new(),
            ring_initialized: false,
            conn_cache: json!({}),
            conn_cache_ts: 0,
            emit_pending: None,
            emit_update: None,
        })
    })
}

fn lock() -> MutexGuard<'static, State> {
    state()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `console.error(message, error)`: the Node probe records an Error argument by its type.
pub(super) fn console_error(message: &str, e: &Error) {
    let text = match e.code() {
        Some(code) => format!("[object Error:{code}]"),
        None => "[object Error]".to_string(),
    };
    console_error_text(message, &text);
}

/// `console.error(message, text)`.
pub(super) fn console_error_text(message: &str, second: &str) {
    tracing::error!(extra = %js::stringify(&json!(second)), "{}", message);
}

/// A property read as V8 does it: `null` and `undefined` throw, anything else without the
/// property is `undefined`.
pub(super) fn property<'a>(value: &'a Value, key: &str) -> std::result::Result<&'a Value, Error> {
    for (missing, kind) in [
        (value.is_null(), "null"),
        (js::is_undefined(value), "undefined"),
    ] {
        if missing {
            return Err(Error::named(
                "TypeError",
                format!("Cannot read properties of {kind} (reading '{key}')"),
                json!({}),
            ));
        }
    }
    Ok(js::get(value, key))
}

/// `obj.key = value` as V8 does it in a module (strict mode): a primitive throws.
fn assign(target: &mut Value, key: &str, value: Value) -> std::result::Result<(), Error> {
    if let Value::Object(map) = target {
        map.insert(key.to_string(), value);
        return Ok(());
    }
    let message = match target {
        value if value.is_null() => format!("Cannot set properties of null (setting '{key}')"),
        value if js::is_undefined(value) => {
            format!("Cannot set properties of undefined (setting '{key}')")
        }
        Value::Bool(b) => format!("Cannot create property '{key}' on boolean {b}"),
        Value::Number(n) => format!("Cannot create property '{key}' on number {n}"),
        Value::String(text) => format!("Cannot create property '{key}' on string '{text}'"),
        _ => format!("Cannot create property '{key}' on object"),
    };
    Err(Error::named("TypeError", message, json!({})))
}

/// `x || fallback`.
pub(super) fn or_else(value: &Value, fallback: Value) -> Value {
    if js::truthy(value) {
        value.clone()
    } else {
        fallback
    }
}

/// `x ?? fallback`.
pub(super) fn nullish(value: &Value, fallback: Value) -> Value {
    if value.is_null() || js::is_undefined(value) {
        fallback
    } else {
        value.clone()
    }
}

/// `tokens.a || tokens.b || 0` (usageRepo.js:251-252, 383-385).
pub(super) fn first_truthy(tokens: &Value, first: &str, second: &str) -> Value {
    for key in [first, second] {
        let value = js::get(tokens, key);
        if js::truthy(value) {
            return value.clone();
        }
    }
    json!(0)
}

/// JS addition: a string on either side concatenates, otherwise it is numeric.
pub(super) fn js_add(left: &Value, right: &Value) -> Value {
    if left.is_string() || right.is_string() {
        return Value::String(format!("{}{}", js::to_string(left), js::to_string(right)));
    }
    js::number(js::to_number(left) + js::to_number(right))
}

/// `obj[key] += addend` on an object that has the key.
pub(super) fn add_field(obj: &mut Value, key: &str, addend: &Value) {
    let current = js::get(obj, key).clone();
    obj[key] = js_add(&current, addend);
}

/// `obj[key] ??= create()`: the entry, created when it is missing or falsy.
pub(super) fn entry_or_insert<'a>(
    obj: &'a mut Value,
    key: &str,
    create: impl FnOnce() -> Value,
) -> &'a mut Value {
    if !js::truthy(&obj[key]) {
        obj[key] = create();
    }
    &mut obj[key]
}

/// `str.slice(start, end)` by UTF-16 code units.
pub(super) fn utf16_slice(text: &str, start: usize, end: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    let slice = &units[start.min(units.len())..end.min(units.len())];
    String::from_utf16_lossy(slice)
}

type StatsListener = Box<dyn Fn(&'static str) + Send + Sync>;
static STATS_LISTENER: std::sync::OnceLock<StatsListener> = std::sync::OnceLock::new();

/// `statsEmitter.on(...)` for all three events, `update`, `pending` and `activity`. One listener
/// for the process, set once; it may run with the repository's lock held, so it must not call back.
pub fn on_stats_event(listener: StatsListener) {
    let _ = STATS_LISTENER.set(listener);
}

/// usageRepo.js:45 `statsEmitter.emit(event)`: a trace line, as the Node probe records it.
fn emit_event(event: &'static str) {
    if let Some(listener) = STATS_LISTENER.get() {
        listener(event);
    }
    tracing::event!(target: "stats_event", tracing::Level::INFO, event = event);
}

/// usageRepo.js:40-48 `scheduleStatsEvent(event, delayMs = 150)`: one timer per event.
fn schedule_stats_event(clock: &Arc<dyn Clock>, pending: bool, delay_ms: i64) {
    {
        let mut s = lock();
        let slot = if pending {
            &mut s.emit_pending
        } else {
            &mut s.emit_update
        };
        if slot.is_some() {
            return;
        }
        let id = runtime::set_timeout(clock, js::to_int32(&json!(delay_ms)) as i64, move || {
            let mut s = lock();
            if pending {
                s.emit_pending = None;
            } else {
                s.emit_update = None;
            }
            drop(s);
            emit_event(if pending { "pending" } else { "update" });
        });
        *slot = Some(id);
    }
}

fn schedule_update(ctx: &Ctx<'_>) {
    schedule_stats_event(&ctx.clock, false, 250);
}

/// usageRepo.js:50-53 `getLocalDateKey(timestamp)`: the local day as `YYYY-MM-DD`.
pub(super) fn local_date_key(timestamp: &Value) -> String {
    match js::parse_iso_ms(&js::to_string(timestamp)) {
        Some(ms) => local_date_key_of(ms),
        // An invalid date: `NaN`, as `getFullYear()` gives it.
        None => "NaN-NaN-NaN".to_string(),
    }
}

/// `${d.getFullYear()}-${MM}-${DD}` of a local instant.
pub(super) fn local_date_key_of(ms: i64) -> String {
    let (year, month_index, day, ..) = js::local_parts(ms);
    format!("{year}-{:02}-{day:02}", month_index + 1)
}

/// usageRepo.js:136-152 `calculateCost(provider, model, tokens)`: the pricing lookup goes
/// through pricingRepo (the custom pricing table first), then the shared cost formula.
fn calculate_cost(ctx: &Ctx<'_>, provider: &Value, model: &Value, tokens: &Value) -> f64 {
    if !js::truthy(tokens) || !js::truthy(provider) || !js::truthy(model) {
        return 0.0;
    }
    let pricing = match super::pricing_repo::get_pricing_for_model(ctx, provider, model) {
        Ok(pricing) => pricing,
        Err(e) => {
            console_error("Error calculating cost:", &e);
            return 0.0;
        }
    };
    if !js::truthy(&pricing) {
        return 0.0;
    }
    ctx.deps
        .pricing
        .calculate_cost_from_tokens(tokens, &pricing)
}

/// usageRepo.js:55-63 `addToCounter(target, key, values)`. Every step is a property read and
/// a store as V8 does them, so a stored day summary that is not made of objects fails the way
/// the original does (`saveRequestUsage` logs the error); nothing here panics.
fn add_to_counter(target: &mut Value, key: &str, values: &Value) -> std::result::Result<(), Error> {
    // An array is an object to V8: the counter is added to it, and `JSON.stringify` drops the
    // property again. The work is done on a copy, which stores the same summary.
    let mut array_scratch;
    let target: &mut Value = if target.is_array() {
        array_scratch = json!({});
        &mut array_scratch
    } else {
        target
    };
    if !js::truthy(property(target, key)?) {
        assign(
            target,
            key,
            json!({
                "requests": 0, "promptTokens": 0, "completionTokens": 0, "cachedTokens": 0, "cost": 0,
            }),
        )?;
    }
    // `target[key]` as a mutable slot; a primitive entry (`5`) is worked on a copy, so its first
    // store fails as in V8 and nothing is kept.
    let mut scratch;
    let counter: &mut Value = 'slot: {
        if let Some(existing) = target.as_object_mut().and_then(|map| map.get_mut(key)) {
            break 'slot existing;
        }
        scratch = property(target, key)?.clone();
        break 'slot &mut scratch;
    };
    // `requests += values.requests || 1`, then the other fields with `|| 0`.
    let increments: [(&str, Value); 5] = [
        ("requests", or_else(js::get(values, "requests"), json!(1))),
        (
            "promptTokens",
            or_else(js::get(values, "promptTokens"), json!(0)),
        ),
        (
            "completionTokens",
            or_else(js::get(values, "completionTokens"), json!(0)),
        ),
        (
            "cachedTokens",
            or_else(js::get(values, "cachedTokens"), json!(0)),
        ),
        ("cost", or_else(js::get(values, "cost"), json!(0))),
    ];
    for (field, increment) in increments {
        let current = property(counter, field)?.clone();
        let sum = js_add(&current, &increment);
        assign(counter, field, sum)?;
    }
    // `if (values.meta) Object.assign(target[key], values.meta)`: a primitive target is boxed
    // and thrown away by V8, so nothing is stored.
    let meta = js::get(values, "meta").clone();
    if js::truthy(&meta)
        && let Value::Object(properties) = &meta
        && let Value::Object(map) = counter
    {
        for (name, value) in properties {
            map.insert(name.clone(), value.clone());
        }
    }
    Ok(())
}

/// `{ ...vals, meta }`.
fn with_meta(values: &Value, meta: Value) -> Value {
    let mut spread = values.clone();
    spread["meta"] = meta;
    spread
}

/// usageRepo.js:65-100 `aggregateEntryToDay(day, entry)`.
fn aggregate_entry_to_day(day: &mut Value, entry: &Value) -> std::result::Result<(), Error> {
    // An array is an object to V8: the summary is updated on it and `JSON.stringify` drops every
    // property, so the work is done on a copy and the stored summary stays the array.
    let mut array_scratch;
    let day: &mut Value = if day.is_array() {
        array_scratch = json!({});
        &mut array_scratch
    } else {
        day
    };
    let tokens = js::get(entry, "tokens").clone();
    let prompt = first_truthy(&tokens, "prompt_tokens", "input_tokens");
    let completion = first_truthy(&tokens, "completion_tokens", "output_tokens");
    let cached = first_truthy(&tokens, "cached_tokens", "cache_read_input_tokens");
    let cost = or_else(js::get(entry, "cost"), json!(0));
    let values = json!({
        "promptTokens": prompt, "completionTokens": completion, "cachedTokens": cached, "cost": cost,
    });
    let increments: [(&str, Value); 5] = [
        ("requests", json!(1)),
        ("promptTokens", prompt.clone()),
        ("completionTokens", completion.clone()),
        ("cachedTokens", cached.clone()),
        ("cost", cost.clone()),
    ];
    for (field, increment) in increments {
        let base = or_else(property(day, field)?, json!(0));
        let sum = js_add(&base, &increment);
        assign(day, field, sum)?;
    }
    for bucket in [
        "byProvider",
        "byModel",
        "byAccount",
        "byApiKey",
        "byEndpoint",
    ] {
        if !js::truthy(property(day, bucket)?) {
            assign(day, bucket, json!({}))?;
        }
    }
    let provider = js::get(entry, "provider").clone();
    let model = js::get(entry, "model").clone();
    let provider_or_unknown = or_else(&provider, json!("unknown"));
    if js::truthy(&provider) {
        let key = js::to_string(&provider);
        add_to_counter(&mut day["byProvider"], &key, &values)?;
    }
    let model_key = if js::truthy(&provider) {
        format!("{}|{}", js::to_string(&model), js::to_string(&provider))
    } else {
        js::to_string(&model)
    };
    let by_model = with_meta(&values, json!({ "rawModel": model, "provider": provider }));
    add_to_counter(&mut day["byModel"], &model_key, &by_model)?;
    let connection = js::get(entry, "connectionId").clone();
    if js::truthy(&connection) {
        let key = js::to_string(&connection);
        let by_account = with_meta(&values, json!({ "rawModel": model, "provider": provider }));
        add_to_counter(&mut day["byAccount"], &key, &by_account)?;
    }
    // usageRepo.js:92-95
    let api_key = js::get(entry, "apiKey").clone();
    let api_key_val = if js::truthy(&api_key) && api_key.is_string() {
        js::to_string(&api_key)
    } else {
        "local-no-key".to_string()
    };
    let ak_key = format!(
        "{api_key_val}|{}|{}",
        js::to_string(&model),
        js::to_string(&provider_or_unknown)
    );
    let by_api_key = with_meta(
        &values,
        json!({ "rawModel": model, "provider": provider, "apiKey": or_else(&api_key, Value::Null) }),
    );
    add_to_counter(&mut day["byApiKey"], &ak_key, &by_api_key)?;
    // usageRepo.js:97-100
    let endpoint = or_else(js::get(entry, "endpoint"), json!("Unknown"));
    let ep_key = format!(
        "{}|{}|{}",
        js::to_string(&endpoint),
        js::to_string(&model),
        js::to_string(&provider_or_unknown)
    );
    let by_endpoint = with_meta(
        &values,
        json!({ "endpoint": endpoint, "rawModel": model, "provider": provider }),
    );
    add_to_counter(&mut day["byEndpoint"], &ep_key, &by_endpoint)?;
    Ok(())
}

/// usageRepo.js:102-107 `pushToRing(entry)`: the ring keeps the last `RING_CAP` (50) entries.
fn push_to_ring(entry: &Value) {
    let mut s = lock();
    s.ring.push(entry.clone());
    if s.ring.len() > RING_CAP {
        let excess = s.ring.len() - RING_CAP;
        s.ring.drain(0..excess);
    }
}

/// `saveRequestUsage(entry)` as the callers see it: the body runs inside a `try`
/// (usageRepo.js:243-316), an error is logged and never returned.
pub fn save_request_usage_logged(ctx: &Ctx<'_>, entry: Option<&Value>) -> Result<Value> {
    let mut entry = entry.cloned().unwrap_or_else(js::undefined);
    if let Err(e) = save_request_usage(ctx, &mut entry) {
        console_error("Failed to save usage stats:", &e);
    }
    Ok(js::undefined())
}

/// The body of `saveRequestUsage`: every statement up to the ring push and the `update` event.
fn save_request_usage(ctx: &Ctx<'_>, entry: &mut Value) -> std::result::Result<(), Error> {
    // usageRepo.js:247
    if !js::truthy(property(entry, "timestamp")?) {
        let now = js::iso_string(ctx.clock.new_date());
        assign(entry, "timestamp", Value::String(now))?;
    }
    // usageRepo.js:248
    let provider = property(entry, "provider")?.clone();
    let model = property(entry, "model")?.clone();
    let entry_tokens = property(entry, "tokens")?.clone();
    let amount = calculate_cost(ctx, &provider, &model, &entry_tokens);
    assign(entry, "cost", js::number(amount))?;
    // usageRepo.js:250-252
    let tokens = if js::truthy(&entry_tokens) {
        entry_tokens
    } else {
        json!({})
    };
    let prompt_tokens = first_truthy(&tokens, "prompt_tokens", "input_tokens");
    let completion_tokens = first_truthy(&tokens, "completion_tokens", "output_tokens");
    let mut inserted = false;
    let value_of = |key: &str| or_else(js::get(entry, key), Value::Null);
    ctx.adapter.transaction(|db| {
        // usageRepo.js:259-274: the statement as written, line breaks included.
        let existing = db.get(
            "SELECT id, endpoint FROM usageHistory\n         WHERE timestamp = ?\n           AND COALESCE(provider, '') = COALESCE(?, '')\n           AND COALESCE(model, '') = COALESCE(?, '')\n           AND COALESCE(connectionId, '') = COALESCE(?, '')\n           AND COALESCE(apiKey, '') = COALESCE(?, '')\n           AND promptTokens = ?\n           AND completionTokens = ?\n         ORDER BY id DESC LIMIT 1",
            &[
                js::get(entry, "timestamp").clone(),
                value_of("provider"),
                value_of("model"),
                value_of("connectionId"),
                value_of("apiKey"),
                prompt_tokens.clone(),
                completion_tokens.clone(),
            ],
        )?;
        if let Some(row) = existing {
            // usageRepo.js:276-281: a duplicate is not written twice; its endpoint is filled in.
            let endpoint = js::get(entry, "endpoint");
            if !js::truthy(js::get(&row, "endpoint")) && js::truthy(endpoint) {
                db.run(
                    "UPDATE usageHistory SET endpoint = ? WHERE id = ?",
                    &[endpoint.clone(), js::get(&row, "id").clone()],
                )?;
            }
            return Ok(());
        }
        // usageRepo.js:283-291
        db.run(
            "INSERT INTO usageHistory(timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, status, tokens, meta) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            &[
                js::get(entry, "timestamp").clone(),
                value_of("provider"),
                value_of("model"),
                value_of("connectionId"),
                value_of("apiKey"),
                value_of("endpoint"),
                prompt_tokens.clone(),
                completion_tokens.clone(),
                or_else(js::get(entry, "cost"), json!(0)),
                or_else(js::get(entry, "status"), json!("ok")),
                helpers::stringify_json(&tokens),
                helpers::stringify_json(&json!({})),
            ],
        )?;
        // usageRepo.js:293-300
        let date_key = local_date_key(js::get(entry, "timestamp"));
        let day = match db.get("SELECT data FROM usageDaily WHERE dateKey = ?", &[json!(date_key)])? {
            Some(row) => helpers::parse_json(js::get(&row, "data"), &json!({})),
            None => json!({
                "requests": 0, "promptTokens": 0, "completionTokens": 0, "cost": 0,
                "byProvider": {}, "byModel": {}, "byAccount": {}, "byApiKey": {}, "byEndpoint": {},
            }),
        };
        let mut day = day;
        aggregate_entry_to_day(&mut day, entry)?;
        db.run(
            "INSERT INTO usageDaily(dateKey, data) VALUES(?, ?) ON CONFLICT(dateKey) DO UPDATE SET data = excluded.data",
            &[json!(date_key), helpers::stringify_json(&day)],
        )?;
        // usageRepo.js:302-306
        let current = db.get("SELECT value FROM _meta WHERE key = 'totalRequestsLifetime'", &[])?;
        let next = match &current {
            Some(row) => js::parse_int(&js::to_string(js::get(row, "value"))) + 1.0,
            None => 1.0,
        };
        db.run(
            "INSERT INTO _meta(key, value) VALUES('totalRequestsLifetime', ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            &[json!(js::number_to_string(next))],
        )?;
        inserted = true;
        Ok(())
    })?;
    // usageRepo.js:309-312
    if inserted {
        push_to_ring(entry);
        schedule_update(ctx);
    }
    Ok(())
}

/// usageRepo.js:109-120 `getConnectionMapCached()`, refreshed every 30 s.
fn get_connection_map_cached(ctx: &Ctx<'_>) -> Value {
    let now = ctx.clock.date_now();
    if now - lock().conn_cache_ts < CONN_CACHE_TTL_MS {
        return lock().conn_cache.clone();
    }
    let refreshed = connections_repo_map(ctx);
    if let Ok(map) = refreshed {
        let ts = ctx.clock.date_now();
        let mut s = lock();
        s.conn_cache = map;
        s.conn_cache_ts = ts;
    }
    lock().conn_cache.clone()
}

/// `for (const c of connections) map[c.id] = c.name || c.email || c.id;`
fn connections_repo_map(ctx: &Ctx<'_>) -> Result<Value> {
    let connections = super::connections_repo::get_provider_connections(ctx, None)?;
    let mut map = Map::new();
    for c in js::for_of_value(&connections)? {
        let id = property(&c, "id")?;
        let name = or_else(
            property(&c, "name")?,
            or_else(property(&c, "email")?, id.clone()),
        );
        map.insert(js::to_string(id), name);
    }
    Ok(Value::Object(map))
}

/// usageRepo.js:122-134 `ensureRingInitialized()`: the ring starts as the last 50 history rows.
fn ensure_ring_initialized(ctx: &Ctx<'_>) {
    {
        let mut s = lock();
        if s.ring_initialized {
            return;
        }
        s.ring_initialized = true;
    }
    let Ok(rows) = ctx.adapter.all(
        "SELECT timestamp, provider, model, connectionId, apiKey, endpoint, cost, status, tokens FROM usageHistory ORDER BY id DESC LIMIT ?",
        &[json!(RING_CAP)],
    ) else {
        return;
    };
    let items: Vec<Value> = rows
        .into_iter()
        .rev()
        .map(|r| {
            json!({
                "timestamp": r.get("timestamp"), "provider": r.get("provider"),
                "model": r.get("model"), "connectionId": r.get("connectionId"),
                "apiKey": r.get("apiKey"), "endpoint": r.get("endpoint"),
                "cost": r.get("cost"), "status": r.get("status"),
                "tokens": helpers::parse_json(r.get("tokens").unwrap_or(&Value::Null), &json!({})),
            })
        })
        .collect();
    lock().ring = items;
}

/// usageRepo.js:215-217 `modelKey.match(/^(.*) \((.*)\)$/)`: the greedy groups.
pub(super) fn split_model_key(model_key: &str) -> Option<(String, String)> {
    let inner = model_key.strip_suffix(')')?;
    let at = inner.rfind(" (")?;
    Some((inner[..at].to_string(), inner[at + 2..].to_string()))
}

/// usageRepo.js:411-423: the pending requests that count, as `activeRequests` entries.
pub(super) fn active_requests_of(connection_map: &Value) -> Vec<Value> {
    let pending = lock().pending.clone();
    let mut active = Vec::new();
    if let Some(accounts) = js::get(&pending, "byAccount").as_object() {
        for (connection_id, models) in accounts {
            let Some(models) = models.as_object() else {
                continue;
            };
            for (model_key, count) in models {
                if js::to_number(count) <= 0.0 {
                    continue;
                }
                let account_name = or_else(
                    connection_map.get(connection_id).unwrap_or(&Value::Null),
                    Value::String(format!("Account {}...", utf16_slice(connection_id, 0, 8))),
                );
                let (model, provider) = match split_model_key(model_key) {
                    Some((model, provider)) => (Value::String(model), Value::String(provider)),
                    None => (
                        Value::String(model_key.clone()),
                        Value::String("unknown".into()),
                    ),
                };
                active.push(json!({ "model": model, "provider": provider, "account": account_name, "count": count }));
            }
        }
    }
    active
}

/// usageRepo.js:198-241
pub fn get_active_requests(ctx: &Ctx<'_>) -> Result<Value> {
    let connection_map = get_connection_map_cached(ctx);
    let active_requests = active_requests_of(&connection_map);
    ensure_ring_initialized(ctx);
    // `[...items].sort((a, b) => new Date(b.timestamp) - new Date(a.timestamp))`: stable.
    let instant = |e: &Value| -> f64 {
        match js::parse_iso_ms(&js::to_string(js::get(e, "timestamp"))) {
            Some(ms) => ms as f64,
            None => f64::NAN,
        }
    };
    let mut sorted = lock().ring.clone();
    sorted.sort_by(|a, b| {
        (instant(b) - instant(a))
            .partial_cmp(&0.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut recent: Vec<Value> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for e in &sorted {
        let t = or_else(js::get(e, "tokens"), json!({}));
        let prompt = first_truthy(&t, "prompt_tokens", "input_tokens");
        let completion = first_truthy(&t, "completion_tokens", "output_tokens");
        let mapped = json!({
            "timestamp": js::get(e, "timestamp"),
            "model": js::get(e, "model"),
            "provider": or_else(js::get(e, "provider"), json!("")),
            "promptTokens": prompt,
            "completionTokens": completion,
            "status": or_else(js::get(e, "status"), json!("ok")),
        });
        // usageRepo.js:229-236
        let p = js::get(&mapped, "promptTokens");
        let c = js::get(&mapped, "completionTokens");
        if (p.is_number() && p.as_f64() == Some(0.0)) && (c.is_number() && c.as_f64() == Some(0.0))
        {
            continue;
        }
        let timestamp = js::get(&mapped, "timestamp").clone();
        let minute = if js::truthy(&timestamp) {
            let Some(text) = timestamp.as_str() else {
                return Err(Error::named(
                    "TypeError",
                    "e.timestamp.slice is not a function",
                    json!({}),
                ));
            };
            utf16_slice(text, 0, 16)
        } else {
            String::new()
        };
        let key = format!(
            "{}|{}|{}|{}|{minute}",
            js::to_string(js::get(&mapped, "model")),
            js::to_string(js::get(&mapped, "provider")),
            js::to_string(p),
            js::to_string(c),
        );
        if seen.insert(key) {
            recent.push(mapped);
        }
        if recent.len() == 20 {
            break;
        }
    }
    // usageRepo.js:239
    let (provider, ts) = lock().last_error.clone();
    let error_provider = if ctx.clock.date_now() - ts < 10_000 {
        provider
    } else {
        String::new()
    };
    Ok(json!({
        "activeRequests": active_requests,
        "recentRequests": recent,
        "errorProvider": error_provider,
    }))
}

/// `JSON.stringify([connectionId, model, provider])` (usageRepo.js:170): the group key,
/// `undefined` becoming null inside the array.
fn group_key(connection_id: &Value, model: &Value, provider: &Value) -> String {
    js::stringify(&json!([connection_id, model, provider]))
}

/// usageRepo.js:155-159 `adjustPending(counts, key, delta)`.
fn adjust_pending(counts: &mut Value, key: &str, delta: f64) {
    let count = js::to_number(&counts[key]) + delta;
    if count > 0.0 {
        counts[key] = js::number(count);
    } else {
        js::delete(counts, key);
    }
}

/// usageRepo.js:184-192 `updateCounts(delta)`: the model counter and, for a connection, the
/// account's counter (the account key is deleted when its object empties).
fn update_counts(s: &mut State, model_key: &str, connection_id: &Value, delta: f64) {
    adjust_pending(&mut s.pending["byModel"], model_key, delta);
    if js::truthy(connection_id) {
        let account_key = js::to_string(connection_id);
        {
            let account = entry_or_insert(&mut s.pending["byAccount"], &account_key, || json!({}));
            adjust_pending(account, model_key, delta);
        }
        let empty = match s.pending["byAccount"].get(&account_key) {
            Some(Value::Object(map)) => map.is_empty(),
            _ => true,
        };
        if empty && let Value::Object(accounts) = &mut s.pending["byAccount"] {
            accounts.remove(&account_key);
        }
    }
}

/// usageRepo.js:161-167 `getActiveProviders()`: the distinct providers of the groups.
pub fn get_active_providers() -> Result<Value> {
    let s = lock();
    let mut providers: Vec<Value> = Vec::new();
    for group in s.groups.values() {
        let provider = &group["provider"];
        if js::truthy(provider) && !providers.contains(provider) {
            providers.push(provider.clone());
        }
    }
    Ok(Value::Array(providers))
}

/// The handle the original returns as `{ finish, touch }` (usageRepo.js:215-220). A Rust
/// caller holds this opaque value and passes it back to [`pending_finish`] / [`pending_touch`];
/// through the probe ops it shows as the `pending#N` string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingHandle {
    request_id: u64,
}

/// usageRepo.js:179-220: the `started` path. Returns the new request's id. The idle timer is
/// armed per request, `updateCounts(1)` schedules the `pending` stats event, and the group's
/// first request emits `activity`.
fn start_pending(
    clock: &Arc<dyn Clock>,
    model: &Value,
    provider: &Value,
    connection_id: &Value,
) -> u64 {
    let key = group_key(connection_id, model, provider);
    // usageRepo.js:183
    let model_key = if js::truthy(provider) {
        format!("{} ({})", js::to_string(model), js::to_string(provider))
    } else {
        js::to_string(model)
    };
    let (request_id, first) = {
        let mut s = lock();
        // usageRepo.js:179-182
        let generation = match s.groups.get(&key) {
            Some(group) => group["generation"].as_u64().unwrap_or(0),
            None => {
                let generation = s.next_generation;
                s.next_generation += 1;
                s.groups.insert(
                    key.clone(),
                    json!({
                        "provider": provider.clone(),
                        "generation": generation,
                        "requests": [],
                    }),
                );
                generation
            }
        };
        let request_id = s.next_request_id;
        s.next_request_id += 1;
        // usageRepo.js:210-211: ONE timer per request, not per (connection, model).
        let timer_clock = Arc::clone(clock);
        let cb_clock = Arc::clone(clock);
        let timer = runtime::set_timeout(&timer_clock, PENDING_IDLE_TIMEOUT_MS, move || {
            let _ = finish(&cb_clock, request_id, &Value::Bool(false));
        });
        s.requests.insert(
            request_id,
            PendingRequest {
                key: key.clone(),
                generation,
                model_key: model_key.clone(),
                connection_id: connection_id.clone(),
                provider: provider.clone(),
                timer: Some(timer),
            },
        );
        if let Some(requests) = s
            .groups
            .get_mut(&key)
            .and_then(|group| group["requests"].as_array_mut())
        {
            requests.push(json!(request_id));
        }
        // usageRepo.js:213
        update_counts(&mut s, &model_key, connection_id, 1.0);
        // usageRepo.js:214
        let first = s
            .groups
            .get(&key)
            .and_then(|group| group["requests"].as_array())
            .is_some_and(|requests| requests.len() == 1);
        (request_id, first)
    };
    schedule_stats_event(clock, true, 150);
    if first {
        emit_event("activity");
    }
    request_id
}

/// usageRepo.js:194-208: the `finish` closure of one request, run by `pendingFinish`, the
/// legacy call and the idle timer alike. `failed` is the raw argument; an unfinished request
/// that is already finished (or whose group was deleted and recreated) does nothing.
fn finish(clock: &Arc<dyn Clock>, request_id: u64, failed: &Value) -> Result<()> {
    let emptied = {
        let mut s = lock();
        // usageRepo.js:195: `group.requests.delete(finish)` is false for a finished request.
        let Some(mut request) = s.requests.remove(&request_id) else {
            return Ok(());
        };
        let Some(group) = s.groups.get_mut(&request.key) else {
            return Ok(());
        };
        if group["generation"].as_u64() != Some(request.generation) {
            return Ok(());
        }
        let at = group["requests"].as_array().and_then(|requests| {
            requests
                .iter()
                .position(|id| id.as_u64() == Some(request_id))
        });
        let Some(at) = at else {
            return Ok(());
        };
        if let Some(requests) = group["requests"].as_array_mut() {
            requests.remove(at);
        }
        let emptied = group["requests"]
            .as_array()
            .is_some_and(|requests| requests.is_empty());
        // usageRepo.js:196
        runtime::clear_timeout(request.timer.take());
        // usageRepo.js:197-203: the assignment runs only after `toLowerCase` succeeded, so a
        // non-string truthy provider throws before any of the counts below move.
        if js::truthy(failed) && js::truthy(&request.provider) {
            let Some(provider) = request.provider.as_str() else {
                return Err(Error::named(
                    "TypeError",
                    "provider.toLowerCase is not a function",
                    json!({}),
                ));
            };
            let lowered = js::to_lower(provider);
            // usageRepo.js:199-202
            let now = clock.date_now();
            runtime::clear_timeout(s.last_error_timer.take());
            let timer_clock = Arc::clone(clock);
            let cb_clock = Arc::clone(clock);
            s.last_error = (lowered, now);
            s.last_error_timer = Some(runtime::set_timeout(
                &timer_clock,
                ERROR_HIGHLIGHT_MS,
                move || {
                    schedule_stats_event(&cb_clock, true, 150);
                },
            ));
        }
        // usageRepo.js:204
        update_counts(&mut s, &request.model_key, &request.connection_id, -1.0);
        // usageRepo.js:205-208
        if emptied {
            s.groups.remove(&request.key);
        }
        emptied
    };
    // usageRepo.js:191 (inside updateCounts), then 207.
    schedule_stats_event(clock, true, 150);
    if emptied {
        emit_event("activity");
    }
    Ok(())
}

/// usageRepo.js:217-219 `touch()`: the idle deadline moves to now + the idle timeout while the
/// request is unfinished (a refreshed timer is cleared and armed again with the same delay).
fn touch(clock: &Arc<dyn Clock>, request_id: u64) {
    let mut s = lock();
    let Some(request) = s.requests.get(&request_id) else {
        return;
    };
    // usageRepo.js:218: `group.requests.has(finish)` on the handle's own group.
    let armed = match s.groups.get(&request.key) {
        Some(group) => {
            group["generation"].as_u64() == Some(request.generation)
                && group["requests"]
                    .as_array()
                    .is_some_and(|requests| requests.contains(&json!(request_id)))
        }
        None => false,
    };
    if !armed {
        return;
    }
    let Some(request) = s.requests.get_mut(&request_id) else {
        return;
    };
    runtime::clear_timeout(request.timer.take());
    let timer_clock = Arc::clone(clock);
    let cb_clock = Arc::clone(clock);
    let timer = runtime::set_timeout(&timer_clock, PENDING_IDLE_TIMEOUT_MS, move || {
        let _ = finish(&cb_clock, request_id, &Value::Bool(false));
    });
    request.timer = Some(timer);
}

/// usageRepo.js:169-221 `trackPendingRequest(model, provider, connectionId, started,
/// error = false)`. A falsy `started` is the legacy pairing: it finishes the FIRST request of
/// the group with `error` and returns `undefined`. Otherwise the handle is returned; through
/// the JSON boundary the functions are gone, so it reads as `{}` (as `JSON.stringify` prints).
pub fn track_pending_request(ctx: &Ctx<'_>, args: &[Value]) -> Result<Value> {
    let arg = |index: usize| args.get(index).cloned().unwrap_or_else(js::undefined);
    let model = arg(0);
    let provider = arg(1);
    let connection_id = arg(2);
    let started = args.get(3).map(js::truthy).unwrap_or(false);
    if !started {
        // usageRepo.js:172-177: `finish?.(error)` on the group's first request.
        let error = arg(4);
        let key = group_key(&connection_id, &model, &provider);
        let first = lock()
            .groups
            .get(&key)
            .and_then(|group| group["requests"].as_array())
            .and_then(|requests| requests.first())
            .and_then(Value::as_u64);
        if let Some(request_id) = first {
            finish(&ctx.clock, request_id, &error)?;
        }
        return Ok(js::undefined());
    }
    pending_start(&ctx.clock, &model, &provider, &connection_id);
    Ok(json!({ "finish": { "$fn": true }, "touch": { "$fn": true } }))
}

/// The handle API for a Rust caller (the F7c wiring): `trackPendingRequest(..., true)`.
pub fn pending_start(
    clock: &Arc<dyn Clock>,
    model: &Value,
    provider: &Value,
    connection_id: &Value,
) -> PendingHandle {
    PendingHandle {
        request_id: start_pending(clock, model, provider, connection_id),
    }
}

/// `handle.finish(failed)` (usageRepo.js:194-208).
pub fn pending_finish(clock: &Arc<dyn Clock>, handle: &PendingHandle, failed: bool) -> Result<()> {
    finish(clock, handle.request_id, &json!(failed))
}

/// `handle.touch()` (usageRepo.js:217-219).
pub fn pending_touch(clock: &Arc<dyn Clock>, handle: &PendingHandle) {
    touch(clock, handle.request_id);
}

/// The `trackPendingStart` probe op: the started path, the handle as the opaque `pending#N`
/// id. Only successful starts consume a number, on both probes.
fn pending_start_op(ctx: &Ctx<'_>, args: &[Value]) -> Result<Value> {
    let model = args.first().cloned().unwrap_or_else(js::undefined);
    let provider = args.get(1).cloned().unwrap_or_else(js::undefined);
    let connection_id = args.get(2).cloned().unwrap_or_else(js::undefined);
    let handle = pending_start(&ctx.clock, &model, &provider, &connection_id);
    let number = {
        let mut s = lock();
        s.next_handle += 1;
        let number = s.next_handle;
        s.handles.insert(number, handle.request_id);
        number
    };
    Ok(json!(format!("pending#{number}")))
}

/// `pending#N` → the request id still holding that handle.
fn handle_request_id(number: u64) -> Option<u64> {
    lock().handles.get(&number).copied()
}

fn parse_pending_id(text: &str) -> Option<u64> {
    text.strip_prefix("pending#")?.parse().ok()
}

fn handle_arg_error(args: &[Value]) -> Error {
    let text = args
        .first()
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    Error::plain(format!("unknown handle {text}"))
}

/// The `pendingFinish` probe op: `handle.finish(failed)`.
fn pending_finish_op(ctx: &Ctx<'_>, args: &[Value]) -> Result<Value> {
    let request_id = args
        .first()
        .and_then(Value::as_str)
        .and_then(parse_pending_id)
        .and_then(handle_request_id);
    let Some(request_id) = request_id else {
        return Err(handle_arg_error(args));
    };
    let failed = args.get(1).cloned().unwrap_or_else(js::undefined);
    finish(&ctx.clock, request_id, &failed)?;
    Ok(js::undefined())
}

/// The `pendingTouch` probe op: `handle.touch()`.
fn pending_touch_op(ctx: &Ctx<'_>, args: &[Value]) -> Result<Value> {
    let request_id = args
        .first()
        .and_then(Value::as_str)
        .and_then(parse_pending_id)
        .and_then(handle_request_id);
    let Some(request_id) = request_id else {
        return Err(handle_arg_error(args));
    };
    touch(&ctx.clock, request_id);
    Ok(js::undefined())
}

/// The pending requests as `pendingRequests` (usageRepo.js:404) and `lastErrorProvider.ts`.
pub(super) fn pending_requests() -> Value {
    lock().pending.clone()
}

pub(super) fn last_error_provider() -> (String, i64) {
    lock().last_error.clone()
}

/// Call a function of this module by its original name; `None` when it is not one of ours.
pub fn call(ctx: &Ctx<'_>, name: &str, args: &[Value]) -> Option<Result<Value>> {
    match name {
        "trackPendingRequest" => Some(track_pending_request(ctx, args)),
        "trackPendingStart" => Some(pending_start_op(ctx, args)),
        "pendingFinish" => Some(pending_finish_op(ctx, args)),
        "pendingTouch" => Some(pending_touch_op(ctx, args)),
        "activeProviders" => Some(get_active_providers()),
        "getActiveRequests" => Some(get_active_requests(ctx)),
        "saveRequestUsage" => Some(save_request_usage_logged(ctx, args.first())),
        _ => None,
    }
}
