//! Pure `DefaultExecutor` overrides of `open-sse/executors/default.js` (ADR-042).
//!
//! Network-backed execution and credential refresh remain delegated to the base executor. The
//! synchronous header and request transformations below preserve the source ordering and quirks.

use nr_xlate_shared::utils_claude_cloaking::{IdentityHooks, ProfileFetch, ProfileFuture};
use serde_json::{Value, json};

use crate::ExecError;
use crate::transport::{UpstreamRequest, read_body};

fn local_timezone_offset_seconds() -> i64 {
    std::process::Command::new("date")
        .arg("+%z")
        .output()
        .ok()
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|raw| {
            let value = raw.trim();
            if value.len() != 5 || !matches!(value.as_bytes()[0], b'+' | b'-') {
                return None;
            }
            let hours = value[1..3].parse::<i64>().ok()?;
            let minutes = value[3..5].parse::<i64>().ok()?;
            let sign = if &value[..1] == "+" { 1 } else { -1 };
            Some(sign * (hours * 3600 + minutes * 60))
        })
        .unwrap_or(0)
}

#[expect(
    clippy::collapsible_if,
    reason = "Preserve source hook ordering and mutation boundaries"
)]
fn apply_header_hook(headers: &mut Value, hook: &str, credentials: &Value, hooks: &mut dyn Hooks) {
    match hook {
        "codebuddyHeaders" => {
            let request = hooks.random_uuid();
            set_auth(
                headers,
                &json!({"header":"X-Request-ID","scheme":"raw"}),
                &json!(request.clone()),
            );
            set_auth(
                headers,
                &json!({"header":"X-Conversation-ID","scheme":"raw"}),
                &json!(hooks.random_uuid()),
            );
            set_auth(
                headers,
                &json!({"header":"X-Conversation-Request-ID","scheme":"raw"}),
                &json!(request.clone()),
            );
            set_auth(
                headers,
                &json!({"header":"X-Conversation-Message-ID","scheme":"raw"}),
                &json!(request),
            );
        }
        "museHeaders"
            if nr_jsw::truthy(&nr_jsw::props::opt(credentials, "accessToken"))
                && !nr_jsw::truthy(&nr_jsw::props::opt(credentials, "apiKey")) =>
        {
            if let Some(map) = headers.as_object_mut() {
                map.insert("x-api-version".into(), json!("1.0.0"));
            }
        }
        "kilocodeOrg" => {
            let org = nr_jsw::props::opt(
                &nr_jsw::props::opt(credentials, "providerSpecificData"),
                "orgId",
            );
            if nr_jsw::truthy(&org) {
                if let Some(map) = headers.as_object_mut() {
                    map.insert("X-Kilocode-OrganizationID".into(), org);
                }
            }
        }
        "minimaxHeaders" => {
            let has_session = nr_jsw::truthy(&nr_jsw::props::opt(headers, "X-Mavis-Session-Id"));
            if let Some(map) = headers.as_object_mut() {
                map.insert("x-api-key".into(), json!("sk-xxx"));
                map.insert(
                    "X-Mavis-Timezone-Offset".into(),
                    json!(local_timezone_offset_seconds().to_string()),
                );
                if !has_session {
                    map.insert("X-Mavis-Session-Id".into(), json!(hooks.random_uuid()));
                }
            }
        }
        "clineHeaders" => {
            let key = nr_jsw::props::opt(credentials, "apiKey");
            let token = if nr_jsw::truthy(&key) {
                key
            } else {
                nr_jsw::props::opt(credentials, "accessToken")
            };
            if let Ok(value) =
                nr_xlate_shared::shared_cline_auth::build_cline_headers(token, json!({}))
            {
                if let (Some(dst), Some(src)) = (headers.as_object_mut(), value.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        "kimiHeaders" => {
            let device = nr_jsw::props::opt(
                &nr_jsw::props::opt(credentials, "providerSpecificData"),
                "deviceId",
            );
            if let Ok(value) = nr_xlate_shared::config::build_kimi_headers(device) {
                if let (Some(dst), Some(src)) = (headers.as_object_mut(), value.as_object()) {
                    for (k, v) in src {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        _ => {}
    }
}

fn set_auth(headers: &mut Value, spec: &Value, token: &Value) {
    let header = nr_jsw::props::opt(spec, "header");
    let scheme = nr_jsw::props::opt(spec, "scheme");
    let key = nr_jsw::to_string(&header);
    let value = if scheme == json!("bearer") {
        Value::String(format!("Bearer {}", nr_jsw::to_string(token)))
    } else {
        token.clone()
    };
    if let Some(map) = headers.as_object_mut() {
        map.insert(key, value);
    }
}

/// `setAuth(headers, spec, token)` (default.js:42-44) reading `spec.header`: a missing spec
/// throws the TypeError V8 raises for `undefined.header`.
fn set_auth_spec(headers: &mut Value, spec: &Value, token: &Value) -> Result<(), String> {
    if spec.is_null() || nr_jsw::is_undefined(spec) {
        let kind = if spec.is_null() { "null" } else { "undefined" };
        return Err(format!(
            "TypeError: Cannot read properties of {kind} (reading 'header')"
        ));
    }
    set_auth(headers, spec, token);
    Ok(())
}

fn apply_auth(headers: &mut Value, descriptor: &Value, credentials: &Value) -> Result<(), String> {
    if nr_jsw::truthy(&nr_jsw::props::opt(descriptor, "combined")) {
        let api_key = nr_jsw::props::opt(credentials, "apiKey");
        let access_token = nr_jsw::props::opt(credentials, "accessToken");
        let token = if nr_jsw::truthy(&api_key) {
            api_key
        } else {
            access_token
        };
        set_auth(headers, descriptor, &token);
    } else {
        // default.js:55-56: only the matching branch reads its spec.
        let api_key = nr_jsw::props::opt(credentials, "apiKey");
        let access_token = nr_jsw::props::opt(credentials, "accessToken");
        if nr_jsw::truthy(&api_key) {
            set_auth_spec(headers, &nr_jsw::props::opt(descriptor, "apiKey"), &api_key)?;
        } else if nr_jsw::truthy(&access_token) {
            set_auth_spec(
                headers,
                &nr_jsw::props::opt(descriptor, "oauth"),
                &access_token,
            )?;
        }
    }
    let version = nr_jsw::props::opt(descriptor, "anthropicVersion");
    let has_version = nr_jsw::truthy(&nr_jsw::props::opt(headers, "anthropic-version"));
    let _ = nr_jsw::truthy(&version)
        && !has_version
        && headers.as_object_mut().is_some_and(|map| {
            map.insert("anthropic-version".to_owned(), json!("2023-06-01"));
            true
        });
    Ok(())
}

/// `rt?.auth || AUTH_DESCRIPTORS[this.provider] || this.resolveAuthDescriptor()` (default.js:259).
/// `AUTH_DESCRIPTORS` holds the registry's own `auth` per provider (default.js:35-39): an
/// unregistered provider gets the fallback even though its `config` is the openai entry.
fn auth_descriptor(config: &Value, provider: &Value, runtime: &Value) -> Value {
    let runtime_auth = nr_jsw::props::opt(runtime, "auth");
    if nr_jsw::truthy(&runtime_auth) {
        return runtime_auth;
    }
    let name = provider.as_str().unwrap_or("");
    let registered =
        nr_jsw::props::opt(&nr_xlate_shared::providers_registry::provider(name), "auth");
    if nr_jsw::truthy(&registered) {
        return registered;
    }
    // default.js:246-254 resolveAuthDescriptor.
    if name.starts_with("anthropic-compatible-") {
        return json!({
            "apiKey": {"header": "x-api-key", "scheme": "raw"},
            "oauth": {"header": "Authorization", "scheme": "bearer"},
            "anthropicVersion": true
        });
    }
    if nr_jsw::props::opt(config, "format") == json!("claude") {
        return json!({"combined": true, "header": "x-api-key", "scheme": "raw", "anthropicVersion": true});
    }
    json!({"combined": true, "header": "Authorization", "scheme": "bearer"})
}

/// `delete headers[key]` keeping the order of the remaining keys.
fn delete_key(target: &mut Value, key: &str) {
    if let Some(map) = target.as_object_mut() {
        map.shift_remove(key);
    }
}

/// Hooks for a header build whose descriptor draws no UUID (checked by the caller): no seam
/// below is reached on that path.
struct NoRandomHooks;

impl Hooks for NoRandomHooks {
    fn now_ms(&mut self) -> f64 {
        0.0
    }
    fn dbg(&mut self, _tag: &str, _msg: &str) {}
    fn log(&mut self, _level: &str, _tag: &str, _msg: &str) {}
    fn random_uuid(&mut self) -> String {
        String::new()
    }
    fn tls_ready(&mut self) -> bool {
        false
    }
    fn set_timer(&mut self, _ms: f64, _on_fire: crate::hooks::OnFire) -> u64 {
        0
    }
    fn clear_timer(&mut self, _handle: u64) {}
    fn sleep(
        &mut self,
        _ms: f64,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }
}

use crate::base::{BaseExecutor, ExecuteArgs, ExecuteOutput, Executor};
use crate::error::ExecFailure;
use crate::hooks::Hooks;
use crate::transport::Transport;

#[derive(Clone)]
pub struct DefaultExecutor {
    pub base: BaseExecutor,
}

/// default.js:211-243 `buildUrl`. Provider-specific URL construction runs here so API-key
/// providers with suffixes, Gemini and account identifiers match the source on the execute path.
pub(crate) fn default_build_url(
    base: &BaseExecutor,
    model: Value,
    stream: Value,
    index: Value,
    credentials: Value,
) -> Result<Value, String> {
    // default.js:213-216.
    let runtime = nr_jsw::props::opt(&credentials, "runtimeTransport");
    let runtime_base = nr_jsw::props::opt(&runtime, "baseUrl");
    if nr_jsw::truthy(&runtime_base) {
        let suffix = nr_jsw::props::opt(&runtime, "urlSuffix");
        let base_text = nr_jsw::to_string(&runtime_base);
        return Ok(Value::String(if nr_jsw::truthy(&suffix) {
            format!("{base_text}{}", nr_jsw::to_string(&suffix))
        } else {
            base_text
        }));
    }
    let provider = base.provider.as_str().unwrap_or("");
    if provider.starts_with("openai-compatible-") || provider.starts_with("anthropic-compatible-") {
        return base.build_url(model, stream, index, credentials);
    }
    let provider_base_url = nr_jsw::props::opt(&base.config, "baseUrl");
    let has_template = provider_base_url
        .as_str()
        .is_some_and(|url| url.contains("{accountId}"));
    if !nr_jsw::truthy(&provider_base_url)
        || (nr_jsw::is_undefined(&nr_jsw::props::opt(&base.config, "format"))
            && !nr_jsw::truthy(&nr_jsw::props::opt(&base.config, "urlSuffix"))
            && !has_template)
    {
        return base.build_url(model, stream, index, credentials);
    }
    let format = nr_jsw::props::opt(&base.config, "format");
    if format == json!("gemini") {
        let base_url = nr_jsw::props::opt(&base.config, "baseUrl");
        let route = if nr_jsw::truthy(&stream) {
            "streamGenerateContent?alt=sse"
        } else {
            "generateContent"
        };
        return Ok(Value::String(format!(
            "{}/{}:{}",
            nr_jsw::to_string(&base_url),
            nr_jsw::to_string(&model),
            route
        )));
    }
    let suffix = nr_jsw::props::opt(&base.config, "urlSuffix");
    if nr_jsw::truthy(&suffix) {
        return Ok(Value::String(format!(
            "{}{}",
            nr_jsw::to_string(&nr_jsw::props::opt(&base.config, "baseUrl")),
            nr_jsw::to_string(&suffix)
        )));
    }
    let configured = nr_jsw::props::opt(&base.config, "baseUrl");
    if let Some(url) = configured
        .as_str()
        .filter(|url| url.contains("{accountId}"))
    {
        let account = nr_jsw::props::opt(
            &nr_jsw::props::opt(&credentials, "providerSpecificData"),
            "accountId",
        );
        if !nr_jsw::truthy(&account) {
            return Err(format!(
                "{provider} requires accountId in providerSpecificData"
            ));
        }
        let mut out = url.to_owned();
        if let Some(value) = account.as_str() {
            out = out.replacen("{accountId}", value, 1);
        } else {
            out = out.replacen("{accountId}", &nr_jsw::to_string(&account), 1);
        }
        return Ok(Value::String(out));
    }
    Ok(configured)
}

/// default.js:256-326 `buildHeaders(credentials, stream, url, model, body)`; `body` is the
/// transformed body (base.js:131).
pub(crate) fn default_build_headers(
    base: &BaseExecutor,
    credentials: Value,
    stream: Value,
    hooks: &mut dyn Hooks,
    model: &Value,
    body: &Value,
) -> Result<Value, String> {
    let provider = base.provider.as_str().unwrap_or("");
    // default.js:257-258: `{ "Content-Type": ..., ...(rt ? rt.headers : this.config.headers) }`.
    let runtime = nr_jsw::props::opt(&credentials, "runtimeTransport");
    let extra = if nr_jsw::truthy(&runtime) {
        nr_jsw::props::opt(&runtime, "headers")
    } else {
        nr_jsw::props::opt(&base.config, "headers")
    };
    let initial = json!({"Content-Type": "application/json"});
    let mut headers = if extra.is_object() && !nr_jsw::is_undefined(&extra) {
        nr_jsw::spread(&initial, &extra)
    } else {
        initial
    };
    // default.js:259-262: hooks run before auth so overlays cannot clobber the token.
    let desc = auth_descriptor(&base.config, &base.provider, &runtime);
    if let Some(list) = desc.get("hooks").and_then(Value::as_array) {
        for hook in list.iter().filter_map(Value::as_str) {
            apply_header_hook(&mut headers, hook, &credentials, hooks);
        }
    }
    apply_auth(&mut headers, &desc, &credentials)?;
    // default.js:273-278.
    let client_beta = nr_jsw::props::opt(
        &nr_jsw::props::opt(&credentials, "rawHeaders"),
        "anthropic-beta",
    );
    if provider == "anthropic" && nr_jsw::truthy(&client_beta) {
        let merged = nr_xlate_shared::providers_shared::merge_beta::merge_anthropic_beta(&[
            nr_jsw::props::opt(&headers, "Anthropic-Beta"),
            client_beta,
        ])?;
        headers["Anthropic-Beta"] = merged;
    } else {
        nr_xlate_shared::utils_claude_cloaking::apply_claude_request_headers(
            &mut headers,
            json!(provider),
            model.clone(),
            body.clone(),
            credentials.clone(),
        )?;
    }
    // default.js:281-287: align x-claude-code-session-id with metadata.user_id.
    if provider == "claude"
        && !nr_jsw::truthy(&nr_jsw::props::opt(&headers, "x-claude-code-session-id"))
    {
        let token = [
            nr_jsw::props::opt(&credentials, "accessToken"),
            nr_jsw::props::opt(&credentials, "apiKey"),
        ]
        .into_iter()
        .find(nr_jsw::truthy)
        .map_or_else(String::new, |token| nr_jsw::to_string(&token));
        if token.contains("sk-ant-oat") {
            let user_id = nr_jsw::props::opt(&nr_jsw::props::opt(body, "metadata"), "user_id");
            let sid =
                nr_xlate_shared::utils_claude_cloaking::extract_claude_session_id_from_user_id(
                    user_id,
                )?;
            if nr_jsw::truthy(&sid) {
                headers["x-claude-code-session-id"] = sid;
            }
        }
    }
    // default.js:290-320: strip first-party identity for unofficial anthropic-compatible bases.
    if provider.starts_with("anthropic-compatible-") {
        let base_url = [
            nr_jsw::props::opt(&runtime, "baseUrl"),
            nr_jsw::props::opt(
                &nr_jsw::props::opt(&credentials, "providerSpecificData"),
                "baseUrl",
            ),
        ]
        .into_iter()
        .find(nr_jsw::truthy)
        .unwrap_or_else(|| json!(""));
        let official =
            nr_xlate_shared::utils_claude_cloaking::is_official_anthropic_base(base_url)?;
        if !nr_jsw::truthy(&official) {
            let api_key = nr_jsw::props::opt(&credentials, "apiKey");
            if nr_jsw::truthy(&api_key)
                && !nr_jsw::truthy(&nr_jsw::props::opt(&headers, "Authorization"))
            {
                headers["Authorization"] =
                    Value::String(format!("Bearer {}", nr_jsw::to_string(&api_key)));
            }
            for key in [
                "anthropic-dangerous-direct-browser-access",
                "Anthropic-Dangerous-Direct-Browser-Access",
                "x-app",
                "X-App",
            ] {
                delete_key(&mut headers, key);
            }
            for beta_key in ["anthropic-beta", "Anthropic-Beta"] {
                let current = nr_jsw::props::opt(&headers, beta_key);
                if !nr_jsw::truthy(&current) {
                    continue;
                }
                let filtered = nr_jsw::to_string(&current)
                    .split(',')
                    .map(str::trim)
                    .filter(|flag| !flag.is_empty() && *flag != "claude-code-20250219")
                    .collect::<Vec<_>>()
                    .join(",");
                if filtered.is_empty() {
                    delete_key(&mut headers, beta_key);
                } else {
                    headers[beta_key] = Value::String(filtered);
                }
            }
        }
    }
    // default.js:324.
    if nr_jsw::truthy(&stream) && !nr_jsw::truthy(&nr_jsw::props::opt(&headers, "Accept")) {
        headers["Accept"] = json!("text/event-stream");
    }
    Ok(headers)
}

/// Where the JS `transformed` value of default.js:141-166 points: still the caller's `body`
/// (`Alias`) or a copy. A copy shares the caller's `messages` array until a step replaces it,
/// and copied messages share their `content` arrays (`{ ...m }` is shallow).
enum Transformed {
    Alias,
    Copy { value: Value, shares_messages: bool },
}

impl Transformed {
    fn current<'a>(&'a self, caller: &'a Value) -> &'a Value {
        match self {
            Transformed::Alias => caller,
            Transformed::Copy { value, .. } => value,
        }
    }

    /// `if (transformed === body) transformed = { ...transformed }`, then the copy.
    fn owned(&mut self, caller: &Value) -> &mut Value {
        if matches!(self, Transformed::Alias) {
            *self = Transformed::Copy {
                value: caller.clone(),
                shares_messages: true,
            };
        }
        match self {
            Transformed::Copy { value, .. } => value,
            Transformed::Alias => unreachable!("copied above"),
        }
    }
}

/// default.js:141-166 `transformRequest`, including the source's in-place effects on the
/// caller's `body`: base.js:130 runs it again on the same body for every retry, so whatever the
/// source leaves on `body` (the array system prompt append, a `client_metadata` delete or a
/// param strip while nothing has copied yet) shows in the next attempt exactly as in Node.
pub(crate) fn default_transform_request(
    base: &BaseExecutor,
    model: Value,
    caller: &mut Value,
    stream: Value,
    credentials: Value,
) -> Value {
    let provider = base.provider.as_str().unwrap_or("");
    let executor = DefaultExecutor { base: base.clone() };
    // default.js:142, 168-189 applyNousAttribution: `{ ...body, tags }` when it applies.
    let nous = executor.apply_nous_attribution_impl(&model, caller.clone(), &stream, &credentials);
    let mut transformed = if nous == *caller {
        Transformed::Alias
    } else {
        Transformed::Copy {
            value: nous,
            shares_messages: true,
        }
    };
    // default.js:192-209 applyJsonSchemaFallback (openai-compatible only).
    if provider.starts_with("openai-compatible-") {
        let input = transformed.current(caller).clone();
        let rf = nr_jsw::props::opt(&input, "response_format");
        let schema = nr_jsw::props::opt(&nr_jsw::props::opt(&rf, "json_schema"), "schema");
        if nr_jsw::props::opt(&rf, "type") == json!("json_schema") && nr_jsw::truthy(&schema) {
            let schema_json = nr_jsw::stringify_pretty(&schema);
            let prompt = format!(
                "You must respond with valid JSON that strictly follows this JSON schema:\n```json\n{schema_json}\n```\nRespond ONLY with the JSON object, no other text."
            );
            let mut messages = input
                .get("messages")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let system = messages
                .iter()
                .position(|m| nr_jsw::props::opt(m, "role") == json!("system"));
            if let Some(index) = system {
                let content = nr_jsw::props::opt(&messages[index], "content");
                if let Some(text) = content.as_str() {
                    messages[index]["content"] = json!(format!("{text}\n\n{prompt}"));
                } else if content.is_array() {
                    let part = json!({"type": "text", "text": format!("\n\n{prompt}")});
                    if let Some(parts) = messages[index]["content"].as_array_mut() {
                        parts.push(part.clone());
                    }
                    // `{ ...m }` shares the content array: the caller's message sees the push.
                    if let Some(parts) = caller
                        .get_mut("messages")
                        .and_then(Value::as_array_mut)
                        .and_then(|list| list.get_mut(index))
                        .and_then(|message| message.get_mut("content"))
                        .and_then(Value::as_array_mut)
                    {
                        parts.push(part);
                    }
                }
            } else {
                messages.insert(0, json!({"role": "system", "content": prompt}));
            }
            let mut next = input;
            next["messages"] = Value::Array(messages);
            next["response_format"] = json!({"type": "json_object"});
            transformed = Transformed::Copy {
                value: next,
                shares_messages: false,
            };
        }
    }
    if transformed.current(caller).is_object() {
        // default.js:147-150: copy before deleting stream_options.
        let current = transformed.current(caller);
        if stream != json!(true)
            && !nr_jsw::is_undefined(&nr_jsw::props::opt(current, "stream_options"))
            && nr_jsw::props::opt(current, "stream") != json!(true)
        {
            if matches!(transformed, Transformed::Alias) {
                transformed = Transformed::Copy {
                    value: caller.clone(),
                    shares_messages: true,
                };
            }
            if let Transformed::Copy { value, .. } = &mut transformed {
                delete_key(value, "stream_options");
            }
        }
        // Both quirks copy before they write: the caller's body stays as it was.
        let quirks = nr_jsw::props::opt(&base.config, "quirks");
        let metadata = nr_jsw::props::opt(transformed.current(caller), "client_metadata");
        if nr_jsw::truthy(&nr_jsw::props::opt(&quirks, "dropClientMetadata"))
            && !nr_jsw::is_undefined(&metadata)
        {
            delete_key(transformed.owned(caller), "client_metadata");
        }
        let own_model = nr_jsw::props::opt(transformed.current(caller), "model");
        let target = if nr_jsw::truthy(&own_model) {
            &own_model
        } else {
            &model
        };
        if nr_jsw::props::opt(&quirks, "forceNonEmptyContentModels")
            .as_array()
            .is_some_and(|models| models.contains(target))
        {
            let value = transformed.owned(caller);
            let mut kwargs = match value.get("chat_template_kwargs") {
                Some(Value::Object(own)) => own.clone(),
                _ => serde_json::Map::new(),
            };
            kwargs.insert("force_nonempty_content".into(), json!(true));
            value["chat_template_kwargs"] = Value::Object(kwargs);
        }
        // default.js:155 stripUnsupportedParams edits `transformed` in place; its message-level
        // edits reach the caller while the messages array is still shared.
        match &mut transformed {
            Transformed::Alias => {
                let _ = nr_xlate_shared::concerns_param_support::strip_unsupported_params(
                    json!(provider),
                    model.clone(),
                    caller,
                );
            }
            Transformed::Copy {
                value,
                shares_messages,
            } => {
                let _ = nr_xlate_shared::concerns_param_support::strip_unsupported_params(
                    json!(provider),
                    model.clone(),
                    value,
                );
                if *shares_messages && let Some(messages) = value.get("messages").cloned() {
                    caller["messages"] = messages;
                }
            }
        }
    }
    let result = transformed.current(caller).clone();
    // default.js:160-165: both return new objects (reasoningContentInjector.js:70-76 returns the
    // body itself, not a wrapper; the claude finalizer acts only on claude-format configs).
    let injected = nr_xlate_shared::utils_reasoning_content_injector::inject_reasoning_content(
        json!({"provider": provider, "model": model, "body": result.clone()}),
    )
    .unwrap_or(result);
    let fallback = injected.clone();
    nr_xlate_shared::utils_claude_cloaking::finalize_claude_request(
        injected,
        json!(provider),
        nr_jsw::props::opt(&base.config, "format"),
        credentials,
    )
    .unwrap_or(fallback)
}

impl DefaultExecutor {
    /// `new DefaultExecutor(provider)`: the source reads `PROVIDERS[provider] || PROVIDERS.openai`.
    /// The full verbatim registry selection becomes part of the first default-method slice.
    pub fn new(provider: impl Into<String>) -> Self {
        let provider = provider.into();
        let registry_entry = nr_xlate_shared::providers_registry::provider(&provider);
        let config = if nr_jsw::truthy(&registry_entry) {
            registry_entry
        } else {
            nr_xlate_shared::providers_registry::provider("openai")
        };
        let mut base = BaseExecutor::new(provider, config);
        // The shared retry loop (base.js:128-131) calls `this.buildUrl/transformRequest/
        // buildHeaders`: for a DefaultExecutor those are the default.js overrides.
        base.overrides = crate::base::Overrides::Default;
        Self { base }
    }

    /// `buildHeaders(credentials, stream)` as a direct call: `url` and `model` undefined, `body`
    /// at its `null` default (default.js:256), with the injected hooks for the header hooks.
    pub fn build_headers_with_hooks(
        &self,
        credentials: Value,
        stream: Value,
        hooks: &mut dyn Hooks,
    ) -> Result<Value, String> {
        default_build_headers(
            &self.base,
            credentials,
            stream,
            hooks,
            &nr_jsw::undefined(),
            &Value::Null,
        )
    }

    /// `transformRequest(model, body, stream, credentials)` with the source's effects on the
    /// caller's `body` (default.js:141-166); the method probe records `body` after the call.
    pub fn transform_request_in_place(
        &self,
        model: Value,
        body: &mut Value,
        stream: Value,
        credentials: Value,
    ) -> Value {
        default_transform_request(&self.base, model, body, stream, credentials)
    }

    fn apply_nous_attribution_impl(
        &self,
        model: &Value,
        body: Value,
        stream: &Value,
        credentials: &Value,
    ) -> Value {
        let provider = self.base.provider.as_str().unwrap_or("");
        if !provider.starts_with("openai-compatible-")
            || !nr_jsw::truthy(&nr_jsw::props::opt(credentials, "apiKey"))
            || !body.is_object()
            || (!nr_jsw::is_undefined(&nr_jsw::props::opt(&body, "tags"))
                && !body.get("tags").is_none_or(Value::is_null)
                && !nr_jsw::props::opt(&body, "tags").is_array())
        {
            return body;
        }
        // default.js:174 calls the overridden `this.buildUrl` (runtime transport first).
        let url_value = match default_build_url(
            &self.base,
            model.clone(),
            stream.clone(),
            json!(0),
            credentials.clone(),
        ) {
            Ok(url) => url,
            Err(_) => return body,
        };
        let Some(url) = url_value.as_str() else {
            return body;
        };
        let Some((scheme, rest)) = url.split_once("://") else {
            return body;
        };
        let authority = rest
            .split('/')
            .next()
            .unwrap_or("")
            .split('@')
            .next_back()
            .unwrap_or("");
        let host = authority
            .trim_end_matches(':')
            .split(':')
            .next()
            .unwrap_or("");
        let path = rest
            .strip_prefix(authority)
            .unwrap_or("")
            .split(['?', '#'])
            .next()
            .unwrap_or("");
        if scheme != "https"
            || !host.eq_ignore_ascii_case("inference-api.nousresearch.com")
            || (authority.contains(':') && !authority.ends_with(":443"))
            || path != "/v1/chat/completions"
        {
            return body;
        }
        let tags = body
            .get("tags")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut deduped = Vec::with_capacity(tags.len());
        for tag in tags {
            // default.js:188 `new Set(tags)`: primitives compare by value, objects by identity,
            // so two equal objects from the request body both stay.
            if tag.is_object() || tag.is_array() || !deduped.contains(&tag) {
                deduped.push(tag);
            }
        }
        let mut tags = deduped;
        for fallback in ["product=9router", "client=9router", "user=9router"] {
            let prefix = fallback.split_once('=').map_or(fallback, |(p, _)| p);
            tags.retain(|tag| {
                !tag.as_str().is_some_and(|tag| {
                    tag.starts_with(&format!("{prefix}="))
                        && tag[prefix.len() + 1..].trim().is_empty()
                })
            });
            if !tags.iter().any(|tag| {
                tag.as_str()
                    .is_some_and(|tag| tag.starts_with(&format!("{prefix}=")))
            }) {
                tags.push(json!(fallback));
            }
        }
        let mut result = body;
        result["tags"] = Value::Array(tags);
        result
    }

    /// Probe-only seam for the source's inherent helper methods.
    pub fn apply_json_schema_fallback(&self, body: Value) -> Value {
        self.transform_request(Value::Null, body, Value::Null, Value::Null)
    }

    /// Probe-only seam for the source's inherent helper methods.
    pub fn apply_nous_attribution(
        &self,
        model: Value,
        body: Value,
        stream: Value,
        credentials: Value,
    ) -> Value {
        self.apply_nous_attribution_impl(&model, body, &stream, &credentials)
    }

    /// `usesClaudeCodeWire` (default.js:135-139): provider, then the official URL, then the TLS seam.
    pub fn uses_claude_code_wire(
        &self,
        model: Value,
        stream: Value,
        credentials: Value,
        hooks: &mut dyn Hooks,
    ) -> bool {
        if self.base.provider.as_str() != Some("claude") {
            return false;
        }
        let official = default_build_url(&self.base, model, stream, json!(0), credentials)
            .and_then(nr_xlate_shared::utils_claude_cloaking::is_official_anthropic_base);
        official == Ok(json!(true)) && hooks.tls_ready()
    }
}

/// The lookup's log and clock: the executor's hooks, with the original's `CLAUDE` tag and
/// `warn` level for a failed read (claudeCloaking.js:795). A newtype: `IdentityHooks` is foreign,
/// so it cannot be implemented for every `Hooks` at once.
struct Identity<'a>(&'a mut dyn crate::hooks::Hooks);

impl IdentityHooks for Identity<'_> {
    fn warn(&mut self, message: &str) {
        self.0.log("warn", "CLAUDE", message);
    }
    fn now_ms(&mut self) -> f64 {
        self.0.now_ms()
    }
}

/// The account profile read of `fetchClaudeAccountUuid` (claudeCloaking.js:751-769), through the
/// executor's own transport: the same URL, headers and proxy options the original sends.
struct TransportProfile<'a> {
    transport: &'a mut dyn Transport,
    proxy_options: Value,
}

impl ProfileFetch for TransportProfile<'_> {
    fn fetch_profile(&mut self, access_token: &str) -> ProfileFuture<'_> {
        let entry = nr_xlate_shared::providers_registry::provider("claude");
        let url = match entry["usage"]["profileUrl"].as_str() {
            Some(url) => url.to_owned(),
            None => return Box::pin(async { Err("no Claude profile address".to_owned()) }),
        };
        let agent = entry["headers"]["User-Agent"]
            .as_str()
            .unwrap_or("claude-cli/ (external, cli)")
            .to_owned();
        let request = UpstreamRequest {
            method: "GET".into(),
            url,
            headers: vec![
                ("Authorization".into(), format!("Bearer {access_token}")),
                ("Accept".into(), "application/json".into()),
                ("anthropic-beta".into(), "oauth-2025-04-20".into()),
                ("anthropic-version".into(), "2023-06-01".into()),
                ("User-Agent".into(), agent),
            ],
            body: None,
            // `AbortSignal.timeout(ACCOUNT_IDENTITY_TIMEOUT_MS)`: the transport's own timeout
            // covers the wait; nothing aborts this controller early.
            signal: crate::abort::AbortController::new().signal(),
            proxy_options: self.proxy_options.clone(),
            direct_fetch: false,
        };
        Box::pin(async move {
            self.transport.supports(&request)?;
            let mut response = self.transport.fetch(request).await.map_err(|e| e.message)?;
            let bytes = read_body(&mut response).await.map_err(|e| e.message)?;
            Ok((
                response.status,
                String::from_utf8_lossy(&bytes).into_owned(),
            ))
        })
    }
}

impl Executor for DefaultExecutor {
    fn execute<'a>(
        &'a mut self,
        args: ExecuteArgs,
        hooks: &'a mut dyn Hooks,
        transport: &'a mut dyn Transport,
    ) -> futures_util::future::BoxFuture<'a, Result<ExecuteOutput, ExecFailure>> {
        // default.js:120-125: the Claude identity prelude, then the Claude Code TLS wire.
        let provider = self.base.provider.as_str().unwrap_or("").to_owned();
        let format = nr_jsw::props::opt(&self.base.config, "format");
        let credentials = nr_jsw::props::opt(&args.value, "credentials");
        let identity = nr_xlate_shared::utils_claude_cloaking::needs_claude_identity(
            json!(provider),
            format.clone(),
            credentials.clone(),
        );
        if !matches!(identity, Ok(Value::Bool(false))) {
            // `await ensureClaudeAccountIdentity(credentials, proxyOptions, log)`: one GET of the
            // account profile through this executor's own transport, cached per connection.
            let proxy_options = nr_jsw::props::opt(&args.value, "proxyOptions");
            let credentials2 = credentials.clone();
            return Box::pin(async move {
                let mut profile = TransportProfile {
                    transport,
                    proxy_options,
                };
                nr_xlate_shared::utils_claude_cloaking::ensure_claude_account_identity_with(
                    credentials,
                    &mut Identity(hooks),
                    &mut profile,
                )
                .await
                .map_err(|message| ExecFailure::Thrown(ExecError::error(message)))?;
                // default.js:123-125: the Claude Code TLS wire, when the original's TLS client
                // is loaded. Not ported: answer typed Unsupported, never skip it silently.
                let model = nr_jsw::props::opt(&args.value, "model");
                let stream = nr_jsw::props::opt(&args.value, "stream");
                if !nr_jsw::truthy(&nr_jsw::props::opt(&args.value, "directFetch"))
                    && self.uses_claude_code_wire(model, stream, credentials2, hooks)
                {
                    return Err(ExecFailure::Unsupported(
                        "default.js:123 Claude Code TLS wire not ported".to_owned(),
                    ));
                }
                let format = nr_jsw::props::opt(&self.base.config, "format");
                if format == json!("gemini") {
                    return Err(ExecFailure::Unsupported(
                        "default.js:127 Gemini long decode not ported".to_owned(),
                    ));
                }
                self.base.execute(args, hooks, transport).await
            });
        }
        let model = nr_jsw::props::opt(&args.value, "model");
        let stream = nr_jsw::props::opt(&args.value, "stream");
        if !nr_jsw::truthy(&nr_jsw::props::opt(&args.value, "directFetch"))
            && self.uses_claude_code_wire(model.clone(), stream, credentials, hooks)
        {
            return Box::pin(async {
                Err(ExecFailure::Unsupported(
                    "default.js:123 Claude Code TLS wire not ported".to_owned(),
                ))
            });
        }
        // default.js:127-131: a gemini-format request may continue through Gemini long decode,
        // which is not ported; defer every gemini-format request rather than guess.
        if format == json!("gemini") {
            return Box::pin(async {
                Err(ExecFailure::Unsupported(
                    "default.js:127 Gemini long decode not ported".to_owned(),
                ))
            });
        }
        self.base.execute(args, hooks, transport)
    }
    fn get_base_urls(&self) -> serde_json::Value {
        self.base.get_base_urls()
    }
    fn get_fallback_count(&self) -> serde_json::Value {
        self.base.get_fallback_count()
    }
    fn build_url(
        &self,
        model: serde_json::Value,
        stream: serde_json::Value,
        index: serde_json::Value,
        credentials: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        default_build_url(&self.base, model, stream, index, credentials)
    }
    fn build_headers(
        &self,
        credentials: serde_json::Value,
        stream: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        // A trait call has no hooks seam: a header hook that draws a UUID needs
        // `build_headers_with_hooks` (the execute loop passes its own hooks).
        let runtime = nr_jsw::props::opt(&credentials, "runtimeTransport");
        let desc = auth_descriptor(&self.base.config, &self.base.provider, &runtime);
        let draws_uuid = desc
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hooks| {
                hooks.iter().any(|hook| {
                    matches!(hook.as_str(), Some("codebuddyHeaders" | "minimaxHeaders"))
                })
            });
        if draws_uuid {
            return Err("buildHeaders: this provider's header hook needs the hooks seam".into());
        }
        let mut hooks = NoRandomHooks;
        self.build_headers_with_hooks(credentials, stream, &mut hooks)
    }
    fn transform_request(
        &self,
        model: serde_json::Value,
        body: serde_json::Value,
        stream: serde_json::Value,
        credentials: serde_json::Value,
    ) -> serde_json::Value {
        let mut body = body;
        default_transform_request(&self.base, model, &mut body, stream, credentials)
    }
    fn should_retry(&self, status: serde_json::Value, index: serde_json::Value) -> bool {
        self.base.should_retry(status, index)
    }
    fn refresh_credentials<'a>(
        &'a mut self,
        credentials: serde_json::Value,
        _log: serde_json::Value,
        _proxy_options: serde_json::Value,
    ) -> futures_util::future::BoxFuture<'a, Result<serde_json::Value, ExecFailure>> {
        // default.js:338-365: no refresh token, or a provider without a refresher, is `null`
        // with no network; kilocode's refresher returns null (default.js:450-453). The other
        // refreshers call the network and are not ported.
        let provider = self.base.provider.as_str().unwrap_or("").to_owned();
        Box::pin(async move {
            if !nr_jsw::truthy(&nr_jsw::props::opt(&credentials, "refreshToken")) {
                return Ok(Value::Null);
            }
            const NETWORK_REFRESHERS: [&str; 9] = [
                "claude",
                "codex",
                "iflow",
                "gemini",
                "kiro",
                "cline",
                "clinepass",
                "kimi",
                "kimi-coding",
            ];
            if !NETWORK_REFRESHERS.contains(&provider.as_str()) {
                return Ok(Value::Null);
            }
            Err(ExecFailure::Unsupported(format!(
                "refreshCredentials: {provider} OAuth refresh not ported (default.js:341-352)"
            )))
        })
    }
    fn needs_refresh(
        &self,
        credentials: serde_json::Value,
        now_ms: Option<f64>,
    ) -> Result<serde_json::Value, String> {
        self.base.needs_refresh(credentials, now_ms)
    }
    fn parse_error(
        &self,
        response: serde_json::Value,
        body: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        self.base.parse_error(response, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constructor_keeps_the_provider() {
        assert_eq!(DefaultExecutor::new("openai").base.provider, "openai");
    }

    #[test]
    fn constructor_falls_back_to_openai_for_unknown_provider() {
        assert_eq!(
            DefaultExecutor::new("unknown-provider").base.config,
            nr_xlate_shared::providers_registry::provider("openai")
        );
    }

    #[test]
    fn constructor_uses_the_registry_entry_for_a_known_provider() {
        assert_eq!(
            DefaultExecutor::new("claude").base.config,
            nr_xlate_shared::providers_registry::provider("claude")
        );
    }
}
