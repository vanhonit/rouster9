//! codex.js before the upstream call: `transformRequest`, `buildHeaders`, `buildUrl` and helpers.

use std::collections::HashSet;
use std::sync::LazyLock;

use nr_jsw::props::{del, get, opt, set};
use nr_jsw::{is_undefined, to_string, trim, truthy};
use nr_xlate_shared::catalog::Catalog;
use nr_xlate_shared::formats_responses_api::normalize_responses_input;
use nr_xlate_shared::utils_codex_tool_schema::strip_codex_unsupported_patterns;
use nr_xlate_shared::utils_session_manager::resolve_session_id;
use serde_json::{Map, Value, json};

use super::data::{DEFAULT_INSTRUCTIONS, MODELS};
use crate::base::{BaseExecutor, Overrides};
use crate::error::ExecFailure;
use crate::hooks::Hooks;
use crate::transport::Transport;

const LITE_HEADER: &str = "x-openai-internal-codex-responses-lite";
const REVIEW_SUFFIX: &str = "-review";
const MAX_TOOL_NAME: usize = 128;
/// Ids the server made: `/responses` cannot resolve them with `store: false`.
const SERVER_ID_PREFIXES: [&str; 4] = ["rs_", "fc_", "resp_", "msg_"];
const EFFORT_LEVELS: [&str; 6] = ["none", "minimal", "low", "medium", "high", "xhigh"];
/// Tools that OpenAI runs itself.
const HOSTED_TOOLS: [&str; 10] = [
    "image_generation",
    "web_search",
    "web_search_preview",
    "file_search",
    "computer",
    "computer_use_preview",
    "code_interpreter",
    "mcp",
    "local_shell",
    "tool_search",
];
/// The fields the backend accepts. Everything else is dropped.
const ALLOWED_FIELDS: [&str; 14] = [
    "model",
    "input",
    "instructions",
    "tools",
    "tool_choice",
    "stream",
    "store",
    "reasoning",
    "service_tier",
    "include",
    "prompt_cache_key",
    "client_metadata",
    "text",
    "parallel_tool_calls",
];

static CATALOG: LazyLock<Option<Catalog>> = LazyLock::new(|| Catalog::load().ok());

/// The `image_url` parts of `body.input` (codex.js:353).
pub fn count_images(body: &Value) -> Result<usize, String> {
    let mut count = 0;
    for item in body
        .get("input")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let content = get(item, "content")?;
        for part in content.as_array().into_iter().flatten() {
            count += usize::from(get(part, "type")? == "image_url");
        }
    }
    Ok(count)
}

/// `fetchImageAsBase64(url, { timeoutMs: 15000 })` (codex.js:352)
const IMAGE_TIMEOUT_MS: u64 = 15_000;

/// `prefetchImages(body)` (codex.js:342-359): Codex cannot download an image, so a linked one is
/// sent along. When that fails the link itself is sent, as in the original.
pub async fn prefetch_images(
    body: &mut Value,
    transport: &mut dyn Transport,
) -> Result<(), ExecFailure> {
    let items = body.get_mut("input").and_then(Value::as_array_mut);
    for item in items.into_iter().flatten() {
        let Some(parts) = item.get_mut("content").and_then(Value::as_array_mut) else {
            continue;
        };
        let mut linked = Vec::new();
        for (index, part) in parts.iter_mut().enumerate() {
            if let Some(url) = to_input_image(part)?
                && !url.starts_with("data:")
            {
                linked.push((index, url));
            }
        }
        if linked.is_empty() {
            continue;
        }
        let urls = linked.iter().map(|(_, url)| url.clone()).collect();
        let images = transport
            .inline_images(urls, IMAGE_TIMEOUT_MS)
            .await
            .map_err(ExecFailure::Unsupported)?;
        for ((index, _), image) in linked.into_iter().zip(images) {
            if let Some(image) = image {
                parts[index]["image_url"] = Value::String(image);
            }
        }
    }
    Ok(())
}

/// Rewrites an `image_url` part as `input_image` and answers its address.
fn to_input_image(part: &mut Value) -> Result<Option<String>, ExecFailure> {
    if opt(part, "type") != "image_url" {
        return Ok(None);
    }
    let image = opt(part, "image_url");
    let url = if image.is_string() {
        image.clone()
    } else {
        opt(&image, "url")
    };
    if !truthy(&url) {
        return Ok(None);
    }
    let Some(text) = url.as_str().map(str::to_owned) else {
        return Err("TypeError: url.startsWith is not a function"
            .to_owned()
            .into());
    };
    let detail = first_truthy([opt(&image, "detail"), json!("auto")]);
    *part = json!({"type": "input_image", "image_url": url, "detail": detail});
    Ok(Some(text))
}

/// `a || b || c`: the first truthy value, else the last one.
fn first_truthy<const N: usize>(values: [Value; N]) -> Value {
    let mut last = Value::Null;
    for value in values {
        if truthy(&value) {
            return value;
        }
        last = value;
    }
    last
}

/// Where `/\([^()]+\)\s*$/` starts in `text`.
fn level_suffix_start(text: &str) -> Option<usize> {
    let end = text.trim_end_matches(|c: char| trim(c.encode_utf8(&mut [0; 4])).is_empty());
    let inner = end.strip_suffix(')')?;
    let open = inner.rfind(['(', ')'])?;
    (inner.as_bytes()[open] == b'(' && open + 1 < inner.len()).then_some(open)
}

/// `isCodexResponsesLiteModel(model)` (codex.js:42-45).
fn is_lite_model(model: &str) -> bool {
    let base = &model[..level_suffix_start(model).unwrap_or(model.len())];
    MODELS
        .iter()
        .any(|entry| entry.id == base && entry.responses_lite)
}

/// `getModelUpstreamId("cx", modelId)` (providerModels.js:120-157). No Codex model has a tier
/// variant or a preset level: the generator of `data.rs` stops when one appears.
fn upstream_model_id(model: &Value) -> String {
    let model = to_string(model);
    let (base, suffix) = match level_suffix_start(&model) {
        Some(start) => (trim(&model[..start]), &model[start..]),
        None => (model.as_str(), ""),
    };
    let plain = trim(&base[..level_suffix_start(base).unwrap_or(base.len())]);
    if let Some(entry) = MODELS.iter().find(|m| m.id == base || m.id == plain) {
        return format!("{}{suffix}", entry.upstream_id);
    }
    let base = base.strip_suffix(REVIEW_SUFFIX).unwrap_or(base);
    format!("{base}{suffix}")
}

/// `CODEX_PERSISTENT.level` (registry/codex.js): Codex runs the long turn itself and sends no fixed
/// effort.
const PERSISTENT: &str = "persistent";

/// `normalizeReasoningEffort(model, value)` (codex.js:167-174).
fn normalize_effort(model: &str, value: Value) -> Value {
    let levels = CATALOG
        .as_ref()
        .and_then(|catalog| catalog.thinking_levels_for(Some("codex"), Some(model)));
    let supported = |level: &str| levels.iter().flatten().any(|known| known == level);
    match value.as_str() {
        Some(PERSISTENT) if supported(PERSISTENT) => json!("disabled"),
        Some(PERSISTENT) => nr_jsw::undefined(),
        Some(level) if supported(level) => value,
        Some("none" | "minimal") if is_lite_model(model) => json!("low"),
        Some("ultra") if supported("max") => json!("max"),
        Some("max" | "ultra") => json!("xhigh"),
        _ => value,
    }
}

/// `tools?.some?.(tool => tool?.type === "web_search")`
fn has_web_search(tools: Option<&Value>) -> bool {
    let tools = tools.and_then(Value::as_array);
    tools
        .into_iter()
        .flatten()
        .any(|tool| opt(tool, "type") == "web_search")
}

fn is_tools_prefix(item: &Value) -> bool {
    opt(item, "type") == "additional_tools"
}

/// codex.js:571-577: hosted search the caller asked for with a private flag.
fn add_web_search(body: &mut Value) -> Result<(), String> {
    let wanted = opt(body, "_autoCodexWebSearch") == true;
    del(body, "_autoCodexWebSearch")?;
    if !wanted || has_web_search(body.get("tools")) {
        return Ok(());
    }
    let mut tools = body
        .get("tools")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    tools.push(json!({"type": "web_search"}));
    set(body, "tools", Value::Array(tools))
}

/// The identity of a tool when the prefix is merged (codex.js:586, 590).
fn tool_key(tool: &Value) -> String {
    let nested = opt(&opt(tool, "function"), "name");
    let name = first_truthy([opt(tool, "name"), nested, json!("")]);
    format!("{}:{}", to_string(&opt(tool, "type")), to_string(&name))
}

/// codex.js:578-597: hosted search cannot run from a Lite prefix, so its tools move to
/// `body.tools`. Answers whether the input had a prefix.
fn convert_lite_prefix(body: &mut Value, upstream_model: &str) -> Result<bool, String> {
    let Some(input) = body.get("input").and_then(Value::as_array) else {
        return Ok(false);
    };
    let prefix_searches = input
        .iter()
        .any(|item| is_tools_prefix(item) && has_web_search(item.get("tools")));
    if !is_lite_model(upstream_model) || !(has_web_search(body.get("tools")) || prefix_searches) {
        return Ok(false);
    }
    let own = body.get("tools").and_then(Value::as_array);
    let mut tools = own.cloned().unwrap_or_default();
    let mut seen: HashSet<String> = tools.iter().map(tool_key).collect();
    let (prefixes, rest): (Vec<Value>, Vec<Value>) =
        input.iter().cloned().partition(is_tools_prefix);
    for prefix in &prefixes {
        let added = prefix.get("tools").and_then(Value::as_array);
        for tool in added.into_iter().flatten() {
            if seen.insert(tool_key(tool)) {
                tools.push(tool.clone());
            }
        }
    }
    set(body, "tools", Value::Array(tools))?;
    set(body, "input", Value::Array(rest))?;
    Ok(!prefixes.is_empty())
}

/// `convertSystemToDeveloperRole(body)` (codex.js:69-76).
fn system_to_developer(body: &mut Value) {
    let items = body.get_mut("input").and_then(Value::as_array_mut);
    for item in items.into_iter().flatten() {
        let kind = opt(item, "type");
        if opt(item, "role") == "system" && (!truthy(&kind) || kind == "message") {
            item["role"] = json!("developer");
        }
    }
}

fn is_server_id(id: &str) -> bool {
    SERVER_ID_PREFIXES
        .iter()
        .any(|prefix| id.starts_with(prefix))
}

/// `stripStoredItemReferences(body, preserveLitePrefix)` (codex.js:79-91).
fn strip_stored_references(body: &mut Value, preserve_lite_prefix: bool) {
    let Some(items) = body.get_mut("input").and_then(Value::as_array_mut) else {
        return;
    };
    items.retain_mut(|item| {
        if item.as_str().is_some_and(is_server_id) || opt(item, "type") == "item_reference" {
            return false;
        }
        let id = opt(item, "id");
        let id = id.as_str().unwrap_or("");
        let native =
            preserve_lite_prefix && opt(item, "role") == "developer" && id.starts_with("msg_");
        if is_server_id(id) && !native {
            nr_jsw::delete(item, "id");
        }
        true
    });
}

/// `name.slice(0, 128)`: UTF-16 units.
fn cut_name(name: &str) -> Value {
    let units: Vec<u16> = name.encode_utf16().take(MAX_TOOL_NAME).collect();
    nr_xlate_shared::js::utf16_string(&units)
}

/// A value that is an object and not an array.
fn plain_object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object().filter(|_| !is_undefined(value))
}

/// `normalizeCodexTools` over one request (codex.js:94-149).
struct Tools {
    valid_names: HashSet<String>,
    stats: Value,
}

impl Tools {
    fn strip(&mut self, schema: Value) -> Result<Value, String> {
        strip_codex_unsupported_patterns(schema, &mut self.stats)
    }

    /// The tool as Codex takes it, or `None` when it is dropped.
    fn normalize(&mut self, mut tool: Value) -> Result<Option<Value>, String> {
        if plain_object(&tool).is_none() {
            return Ok(None);
        }
        let kind = opt(&tool, "type");
        match kind.as_str().unwrap_or("") {
            "function" => self.function(&tool),
            "namespace" => {
                let members = tool.get_mut("tools").and_then(Value::as_array_mut);
                for member in members.into_iter().flatten() {
                    self.namespace_member(member)?;
                }
                Ok(Some(tool))
            }
            // A freeform tool carries a name and a format, and passes as it is.
            "custom" => Ok(Some(tool)),
            kind => {
                let shaped = truthy(&opt(&tool, "function")) || opt(&tool, "name").is_string();
                Ok((!shaped && HOSTED_TOOLS.contains(&kind)).then_some(tool))
            }
        }
    }

    fn namespace_member(&mut self, member: &mut Value) -> Result<(), String> {
        let name = opt(member, "name");
        let name = to_string(&cut_name(trim(name.as_str().unwrap_or(""))));
        if !name.is_empty() {
            self.valid_names.insert(name);
        }
        let parameters = opt(member, "parameters");
        if nr_jsw::is_object(&parameters) {
            member["parameters"] = self.strip(parameters)?;
        }
        Ok(())
    }

    /// The Chat Completions shape (`tool.function`) becomes the flat Responses shape.
    fn function(&mut self, tool: &Value) -> Result<Option<Value>, String> {
        let nested = opt(tool, "function");
        let either = |key: &str, fits: fn(&Value) -> bool| {
            [opt(tool, key), opt(&nested, key)].into_iter().find(fits)
        };
        let name = either("name", Value::is_string).unwrap_or_default();
        let name = trim(name.as_str().unwrap_or(""));
        if name.is_empty() {
            return Ok(None);
        }
        let mut flat = Map::new();
        flat.insert("type".into(), json!("function"));
        flat.insert("name".into(), cut_name(name));
        if let Some(text) = either("description", Value::is_string).filter(truthy) {
            flat.insert("description".into(), text);
        }
        let parameters = either("parameters", |value| plain_object(value).is_some())
            .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
        flat.insert("parameters".into(), self.strip(parameters)?);
        if let Some(strict) = either("strict", Value::is_boolean) {
            flat.insert("strict".into(), strict);
        }
        self.valid_names.insert(name.to_owned());
        Ok(Some(Value::Object(flat)))
    }
}

fn normalize_tools(body: &mut Value, hooks: &mut dyn Hooks) -> Result<(), String> {
    let Some(list) = body.get("tools").and_then(Value::as_array).cloned() else {
        return Ok(());
    };
    let mut tools = Tools {
        valid_names: HashSet::new(),
        stats: json!({"removed": 0}),
    };
    let mut kept = Vec::new();
    for tool in list {
        kept.extend(tools.normalize(tool)?);
    }
    set(body, "tools", Value::Array(kept))?;
    let removed = opt(&tools.stats, "removed");
    if truthy(&removed) {
        let count = to_string(&removed);
        let text = format!("stripped {count} unsupported tool schema constraint(s)");
        hooks.dbg("CODEX", &text);
    }
    let choice = opt(body, "tool_choice");
    if opt(&choice, "type") == "function" {
        let name = opt(&choice, "name");
        if !tools
            .valid_names
            .contains(trim(name.as_str().unwrap_or("")))
        {
            del(body, "tool_choice")?;
        }
    }
    Ok(())
}

/// `resolveCacheSessionId(body, credentials)` (codex.js:152-160).
fn cache_session_id(body: &Value, credentials: &Value) -> Result<String, String> {
    let workspace = opt(&opt(credentials, "providerSpecificData"), "workspaceId");
    let id = resolve_session_id(json!({
        "headers": opt(credentials, "rawHeaders"),
        "body": body,
        "connectionId": opt(credentials, "connectionId"),
        "workspaceId": workspace,
        "scope": "codex",
    }))?;
    Ok(to_string(&id))
}

/// `!text || text.trim() === ""`, with the TypeError of a truthy value that is no string.
fn is_blank_instructions(value: &Value) -> Result<bool, String> {
    match value {
        Value::String(text) => Ok(trim(text).is_empty()),
        other if truthy(other) => {
            Err("TypeError: body.instructions.trim is not a function".to_owned())
        }
        _ => Ok(true),
    }
}

/// codex.js:638-659: a Lite request carries tools and instructions as input items.
fn apply_lite_shape(body: &mut Value) -> Result<(), String> {
    let mut input = match opt(body, "input") {
        Value::Array(items) => items,
        single => vec![single],
    };
    if !input.iter().any(is_tools_prefix) {
        let own = opt(body, "instructions");
        let own = own.as_str().filter(|text| !trim(text).is_empty());
        let text = own.unwrap_or(DEFAULT_INSTRUCTIONS);
        let tools = opt(body, "tools");
        let tools = if tools.is_array() { tools } else { json!([]) };
        let content = json!([{"type": "input_text", "text": text}]);
        let prefix = [
            json!({"type": "additional_tools", "role": "developer", "tools": tools}),
            json!({"type": "message", "role": "developer", "content": content}),
        ];
        input.splice(0..0, prefix);
    }
    set(body, "input", Value::Array(input))?;
    set(body, "instructions", json!(""))?;
    set(body, "tools", Value::Null)?;
    if !truthy(&opt(body, "tool_choice")) {
        set(body, "tool_choice", json!("auto"))?;
    }
    set(body, "parallel_tool_calls", json!(false))
}

/// codex.js:664-689: `reasoning.effort`, then `reasoning_effort`, the model suffix, the default.
fn apply_reasoning(body: &mut Value, upstream_model: String, lite: bool) -> Result<(), String> {
    let named = EFFORT_LEVELS
        .iter()
        .find(|level| upstream_model.ends_with(&format!("-{level}")));
    // `replace` with a string removes the first occurrence, not the one at the end.
    let model = named.map_or(upstream_model.clone(), |level| {
        upstream_model.replacen(&format!("-{level}"), "", 1)
    });
    set(body, "model", json!(model))?;
    let mut reasoning = opt(body, "reasoning");
    if truthy(&reasoning) {
        let effort = normalize_effort(&model, opt(&reasoning, "effort"));
        set(&mut reasoning, "effort", effort)?;
        if !lite && !truthy(&opt(&reasoning, "summary")) {
            set(&mut reasoning, "summary", json!("auto"))?;
        }
    } else {
        let default = if lite { "medium" } else { "low" };
        let suffix = named.map_or(Value::Null, |level| json!(level));
        let asked = first_truthy([opt(body, "reasoning_effort"), suffix, json!(default)]);
        reasoning = json!({"effort": normalize_effort(&model, asked)});
        if !lite {
            reasoning["summary"] = json!("auto");
        }
    }
    if lite {
        set(&mut reasoning, "context", json!("all_turns"))?;
    }
    let effort = opt(&reasoning, "effort");
    set(body, "reasoning", reasoning)?;
    if truthy(&effort) && effort != "none" {
        set(body, "include", json!(["reasoning.encrypted_content"]))?;
    }
    Ok(())
}

/// `transformRequest(model, body, stream, credentials)` (codex.js:562-709): edits `body` in place
/// and sets `this._isCompact` and `this._currentSessionId` on the executor.
pub fn transform_request(
    base: &mut BaseExecutor,
    model: &Value,
    body: &mut Value,
    credentials: &Value,
    hooks: &mut dyn Hooks,
) -> Result<(), String> {
    let compact = truthy(&get(body, "_compact")?);
    if !body.is_object() {
        return Err("TypeError: the Codex request body is not an object".to_owned());
    }
    del(body, "_compact")?;
    let session_id = cache_session_id(body, credentials)?;
    if let Overrides::Codex(turn) = &mut base.overrides {
        turn.is_compact = compact;
        turn.session_id = Some(session_id.clone());
    }
    if let Some(input) = normalize_responses_input(opt(body, "input"))? {
        set(body, "input", input)?;
    }
    let upstream_model = upstream_model_id(&first_truthy([opt(body, "model"), model.clone()]));
    add_web_search(body)?;
    let converted_prefix = convert_lite_prefix(body, &upstream_model)?;
    let lite = is_lite_model(&upstream_model) && !has_web_search(body.get("tools"));

    let input = opt(body, "input");
    if !truthy(&input) || input.as_array().is_some_and(Vec::is_empty) {
        let content = json!([{"type": "input_text", "text": "..."}]);
        let item = json!({"type": "message", "role": "user", "content": content});
        set(body, "input", json!([item]))?;
    }
    system_to_developer(body);
    strip_stored_references(body, lite);
    normalize_tools(body, hooks)?;
    set(body, "stream", json!(true))?;
    if !lite && !converted_prefix && is_blank_instructions(&opt(body, "instructions"))? {
        set(body, "instructions", json!(DEFAULT_INSTRUCTIONS))?;
    }
    set(body, "store", json!(false))?;
    if !truthy(&opt(body, "prompt_cache_key")) && !session_id.is_empty() {
        set(body, "prompt_cache_key", json!(session_id))?;
    }
    set(body, "model", json!(upstream_model))?;
    if lite {
        apply_lite_shape(body)?;
    } else {
        del(body, "parallel_tool_calls")?;
    }
    apply_reasoning(body, upstream_model, lite)?;

    let tier = opt(body, "service_tier");
    if tier == "fast" {
        set(body, "service_tier", json!("priority"))?;
    } else if truthy(&tier) && tier != "priority" {
        del(body, "service_tier")?;
    }
    // The fields the source deletes one by one before this are all outside the allowlist.
    if let Some(fields) = body.as_object_mut() {
        fields.retain(|key, _| ALLOWED_FIELDS.contains(&key.as_str()));
    }
    Ok(())
}

/// `buildHeaders(credentials, stream, url, model, body)` (codex.js:297-321).
pub fn build_headers(
    base: &BaseExecutor,
    credentials: Value,
    stream: Value,
    model: &Value,
    body: &Value,
) -> Result<Value, String> {
    let mut headers = base.build_headers(credentials.clone(), stream)?;
    let lite = truthy(model) && is_lite_model(&upstream_model_id(model));
    if lite && !has_web_search(body.get("tools")) {
        set(&mut headers, LITE_HEADER, json!("true"))?;
    }
    let session = match &base.overrides {
        Overrides::Codex(turn) => json!(turn.session_id),
        _ => Value::Null,
    };
    let connection = opt(&credentials, "connectionId");
    let session = first_truthy([session, connection, json!("default")]);
    set(&mut headers, "session_id", session)?;
    if !truthy(&opt(&headers, "originator")) {
        set(&mut headers, "originator", json!("codex_cli_rs"))?;
    }
    // Several Codex accounts: names the one this token belongs to.
    let data = opt(&credentials, "providerSpecificData");
    let account = first_truthy([
        opt(&data, "workspaceId"),
        opt(&data, "chatgptAccountId"),
        opt(&data, "accountId"),
    ]);
    let free = !truthy(&opt(&headers, "ChatGPT-Account-ID"));
    if free && account.as_str().is_some_and(|id| !id.is_empty()) {
        set(&mut headers, "ChatGPT-Account-ID", account)?;
    }
    Ok(headers)
}

/// `buildUrl(model, stream, urlIndex, credentials)` (codex.js:323-326). The retry loop calls it
/// before `transformRequest`, so the flag is the previous call's, as in the original.
pub fn build_url(
    base: &BaseExecutor,
    model: Value,
    stream: Value,
    index: Value,
    credentials: Value,
) -> Result<Value, String> {
    let url = base.build_url(model, stream, index, credentials)?;
    match &base.overrides {
        Overrides::Codex(turn) if turn.is_compact => {
            Ok(json!(format!("{}/compact", to_string(&url))))
        }
        _ => Ok(url),
    }
}
