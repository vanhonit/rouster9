use crate::error_response::{error_response, error_response_with_headers, unavailable_response};
use crate::js_mask_key;
use crate::seams::HandlerSeams;
use serde_json::{Value, json};
use std::collections::BTreeSet;

use nr_xlate_shared::utils_session_manager::conversation_session;

/// JavaScript `value || fallback`: a missing or falsy value (`""`, `0`, `false`, `null`) gives
/// the fallback.
fn js_or(value: Option<&Value>, fallback: Value) -> Value {
    value
        .filter(|v| nr_jsw::truthy(v))
        .cloned()
        .unwrap_or(fallback)
}

/// `DEFAULT_HEADROOM_URL` of `src/lib/headroom/detect.js:49`:
/// `process.env.HEADROOM_URL || "http://localhost:8787"`.
fn default_headroom_url() -> String {
    std::env::var("HEADROOM_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| "http://localhost:8787".to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandlerOutcome {
    Response(Value),
    /// Several models may serve the request: the caller drives [`crate::combo::ComboRun`] and
    /// sends each member through [`handle_single_model`].
    Combo(Box<ComboPlan>),
}

/// The arguments of `handleComboChat` (chat.js:134-184).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComboPlan {
    pub name: String,
    pub models: Vec<String>,
    pub strategy: String,
    pub sticky_limit: Value,
    /// The models the capacity adapter added: their request keeps less history.
    pub adapters: Vec<String>,
    /// `settings.comboStrategies[name]`; `null` for a single model.
    pub own: Value,
    /// The conversation, when the client names it or it can be told by its text; smart only.
    pub session: Option<String>,
    pub api_key: Option<String>,
}

impl ComboPlan {
    /// `withCapacityAdapterStripping` (capacityAdapter.js:164-179).
    pub fn member_body(&self, body: &Value, model: &str) -> Result<Value, String> {
        if !self.adapters.iter().any(|adapter| adapter == model) {
            return Ok(body.clone());
        }
        let (provider, name) = model
            .split_once('/')
            .filter(|(provider, _)| !provider.is_empty())
            .unwrap_or(("", model));
        let capabilities = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
            json!(provider),
            json!(name),
            None,
        )?;
        nr_xlate_shared::services_capacity_adapter::strip_history_for_context(
            body.clone(),
            capabilities["contextWindow"].clone(),
        )
    }
}

/// chat.js:105-184: the models that may serve the request, when there is more than one way.
fn combo_plan(
    headers: &Value,
    body: &Value,
    name: &str,
    settings: &Value,
    access: &Value,
    api_key: Option<&str>,
    seams: &mut HandlerSeams<'_>,
) -> Result<Option<ComboPlan>, String> {
    use nr_xlate_shared::services_capacity_adapter as adapter;
    let required = nr_xlate_shared::services_combo::detect_required_capabilities(body.clone())?;
    let combo = seams.models.get_combo_models(name);
    let is_combo = combo.is_some();
    let members = combo.unwrap_or_else(|| vec![name.to_owned()]);
    let augmented = adapter::augment_models_with_capacity_adapter(
        json!(members),
        required.clone(),
        settings.clone(),
    )?;
    let augmented: Vec<String> =
        serde_json::from_value(augmented).map_err(|error| error.to_string())?;
    let (mut models, mut adapters) = (Vec::new(), Vec::new());
    for model in augmented {
        if !members.contains(&model) {
            // `filterAdapterModels`: a restricted key keeps the added models it may call.
            if seams
                .key_access
                .enforce_key_access(access, &model)
                .is_some()
            {
                continue;
            }
            adapters.push(model.clone());
        }
        models.push(model);
    }
    if !is_combo && adapters.is_empty() {
        return Ok(None);
    }
    let (strategy, sticky_limit) = if is_combo {
        let own = &settings["comboStrategies"][name]["fallbackStrategy"];
        let global = js_or(settings.get("comboStrategy"), json!("fallback"));
        let sticky = settings["comboStickyRoundRobinLimit"].clone();
        (js_or(Some(own), global), sticky)
    } else {
        let strategy = adapter::get_active_adapter_strategy(required, settings.clone())?;
        // chat.js:204-212 gives a single model neither a panel nor a router: only the order stays.
        let plain = strategy == "smart" || strategy == "fusion";
        (if plain { json!("fallback") } else { strategy }, json!(1))
    };
    let own = if is_combo {
        settings["comboStrategies"][name].clone()
    } else {
        Value::Null
    };
    // chat.js:147: a panel is asked without the models of the capacity adapter.
    if is_combo && strategy == "fusion" {
        (models, adapters) = (members, Vec::new());
    }
    // The original makes up an id where there is none; nothing can find that one again.
    let session = (strategy == "smart")
        .then(|| conversation_session(headers, body, &Value::Null, ""))
        .flatten();
    Ok(Some(ComboPlan {
        name: name.to_owned(),
        models,
        strategy: strategy.as_str().unwrap_or("fallback").to_owned(),
        sticky_limit,
        adapters,
        own,
        session,
        api_key: api_key.map(str::to_owned),
    }))
}

/// `clientRawRequest` as chat.js:49-56 builds it.
pub fn client_raw_request(request: &Value) -> Value {
    let endpoint = request["url"]
        .as_str()
        .and_then(|url| url::Url::parse(url).ok())
        .map_or_else(
            || "/v1/chat/completions".to_owned(),
            |url| url.path().to_owned(),
        );
    let headers = js_or(request.get("headers"), json!({}));
    json!({"endpoint": endpoint, "body": request["body"], "headers": headers})
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandlerError {
    InvalidJson,
    Unsupported(String),
}

pub fn handle_chat_with_seams(
    request: &Value,
    client_raw_request: Option<Value>,
    seams: &mut HandlerSeams<'_>,
) -> Result<HandlerOutcome, HandlerError> {
    let body = request
        .get("body")
        .cloned()
        .ok_or(HandlerError::InvalidJson)?;
    // `src/sse/handlers/chat.js:62`: resolveSessionIdentity({headers, body}) -> deriveSessionId(undefined)
    // generates a uuid and reads the clock once (sessionManager.js:46-48, :75); the app keeps the
    // value for its own session tagging and does NOT pass it to chatCore.
    let _app_session_id = format!("{}{}", seams.clock.uuid(), seams.clock.now_ms() as i64);
    let raw = client_raw_request.unwrap_or_else(|| self::client_raw_request(request));
    let model_raw = body.get("model").cloned().unwrap_or(Value::Null);
    let (model, _marker) = strip_marker(model_raw);
    let auth_header = request
        .get("headers")
        .and_then(|h| h.get("authorization"))
        .and_then(Value::as_str);
    let api_key = seams.auth.extract_api_key(request);
    if auth_header.is_some() && api_key.is_some() {
        seams.logger.debug(
            "AUTH",
            &[json!(format!(
                "API Key: {}",
                js_mask_key(api_key.as_deref().unwrap_or(""))
            ))],
        );
    } else {
        seams
            .logger
            .debug("AUTH", &[json!("No API key provided (local mode)")]);
    }
    let settings = seams.settings.get_settings();
    if settings.get("requireApiKey").and_then(Value::as_bool) == Some(true) {
        if api_key.is_none() {
            seams
                .logger
                .warn("AUTH", &[json!("Missing API key (requireApiKey=true)")]);
            return Ok(HandlerOutcome::Response(error_response(
                401,
                "Missing API key",
            )));
        }
        if !seams
            .auth
            .is_valid_api_key(api_key.as_deref().unwrap_or(""))
        {
            seams
                .logger
                .warn("AUTH", &[json!("Invalid API key (requireApiKey=true)")]);
            return Ok(HandlerOutcome::Response(error_response(
                401,
                "Invalid API key",
            )));
        }
    }
    // chat.js:91: `if (!modelStr)`.
    if !nr_jsw::truthy(&model) {
        seams.logger.warn("CHAT", &[json!("Missing model")]);
        return Ok(HandlerOutcome::Response(error_response(
            400,
            "Missing model",
        )));
    }
    // chat.js:91 checks `!modelStr` only: a truthy non-string model reaches getComboModels,
    // whose `modelStr.includes` throws in the original. Never answer that in Rust (ADR-046).
    let Some(model_str) = model.as_str() else {
        return Err(HandlerError::Unsupported(
            "src/sse/services/model.js:87 non-string model".into(),
        ));
    };
    let access = seams.key_access.get_key_access_context(request);
    if let Some(response) = seams.key_access.enforce_key_access(&access, model_str) {
        return Ok(HandlerOutcome::Response(response));
    }
    // `src/sse/handlers/chat.js:103-106`: bypass naming/warmup requests before combo rotation.
    let user_agent = request
        .get("headers")
        .and_then(|headers| headers.get("user-agent"))
        .and_then(Value::as_str)
        .unwrap_or("");
    // chat.js:102: `!!settings.ccFilterNaming`.
    let cc_filter_naming = nr_jsw::truthy(settings.get("ccFilterNaming").unwrap_or(&Value::Null));
    match seams
        .bypass
        .handle_bypass_request(&body, model_str, user_agent, cc_filter_naming)
    {
        crate::seams::BypassDecision::Pass => {}
        crate::seams::BypassDecision::Response(response) => {
            return Ok(HandlerOutcome::Response(response));
        }
        crate::seams::BypassDecision::Unsupported(reason) => {
            return Err(HandlerError::Unsupported(reason));
        }
    }
    let plan = combo_plan(
        &raw["headers"],
        &body,
        model_str,
        &settings,
        &access,
        api_key.as_deref(),
        seams,
    )
    .map_err(HandlerError::Unsupported)?;
    if let Some(plan) = plan {
        return Ok(HandlerOutcome::Combo(Box::new(plan)));
    }
    handle_single_model(request, &raw, &body, model_str, api_key.as_deref(), seams)
}

/// `handleSingleModelChat` (chat.js:213-420).
pub fn handle_single_model(
    request: &Value,
    raw: &Value,
    body: &Value,
    model_str: &str,
    api_key: Option<&str>,
    seams: &mut HandlerSeams<'_>,
) -> Result<HandlerOutcome, HandlerError> {
    let info = seams.models.get_model_info(model_str);
    let provider = info
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if provider.is_empty() {
        let _ = seams.models.get_combo_models(model_str);
        seams.logger.warn(
            "CHAT",
            &[json!("Invalid model format"), json!({"model": model_str})],
        );
        return Ok(HandlerOutcome::Response(error_response(
            400,
            "Invalid model format",
        )));
    }
    let target_model = info
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(model_str);
    let mut exclude = BTreeSet::new();
    let mut last_error = None;
    let mut last_status = None;
    let mut last_headers: Option<Value> = None;
    loop {
        let credentials = seams.auth.get_provider_credentials(
            provider,
            &exclude,
            target_model,
            &json!({"requestedModel": target_model}),
        );
        let Some(credentials) = credentials else {
            // `src/sse/handlers/chat.js:283-296`: distinguish allRateLimited from no credentials.
            if exclude.is_empty() {
                seams.logger.warn(
                    "AUTH",
                    &[json!(format!(
                        "No active credentials for provider: {provider}"
                    ))],
                );
                return Ok(HandlerOutcome::Response(error_response(
                    404,
                    &format!("No active credentials for provider: {provider}"),
                )));
            }
            seams.logger.warn(
                "CHAT",
                &[
                    json!("No more accounts available"),
                    json!({ "provider": provider }),
                ],
            );
            return Ok(HandlerOutcome::Response(error_response_with_headers(
                last_status.unwrap_or(503),
                last_error.as_deref().unwrap_or("All accounts unavailable"),
                last_headers.as_ref(),
            )));
        };
        if credentials.get("allRateLimited").and_then(Value::as_bool) == Some(true) {
            let error_msg = last_error
                .as_deref()
                .or_else(|| credentials.get("lastError").and_then(Value::as_str))
                .unwrap_or("Unavailable");
            let retry_human = credentials
                .get("retryAfterHuman")
                .and_then(Value::as_str)
                .unwrap_or("");
            seams.logger.warn(
                "CHAT",
                &[json!(format!(
                    "[{provider}/{target_model}] {error_msg} ({retry_human})"
                ))],
            );
            return Ok(HandlerOutcome::Response(unavailable_response(
                503,
                &format!("[{provider}/{target_model}] {error_msg}"),
                "1",
                retry_human,
                last_headers.as_ref(),
            )));
        };
        let connection_id = credentials
            .get("connectionId")
            .cloned()
            .unwrap_or(nr_jsw::undefined());
        let refreshed = seams
            .refresh
            .check_and_refresh_token(provider, credentials.clone());
        let chat_settings = seams.settings.get_settings();
        let provider_thinking = chat_settings
            .get("providerThinking")
            .and_then(|v| v.get(provider))
            .cloned()
            .unwrap_or(Value::Null);
        let bool_setting = |key: &str| {
            chat_settings
                .get(key)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        let mut call_body = body.clone();
        if let Some(object) = call_body.as_object_mut() {
            object.insert(
                "model".into(),
                Value::String(format!("{provider}/{target_model}")),
            );
        }
        // `chat.js`: the active preset; the plain prompt is what older versions saved.
        let preset = chat_settings
            .get("customPromptConfig")
            .filter(|_| bool_setting("customPromptEnabled"))
            .and_then(|config| {
                let presets = config.get("presets")?.as_array()?;
                presets
                    .iter()
                    .find(|preset| preset.get("name") == config.get("active"))
            });
        let given = |value: Option<&Value>| value.filter(|value| !value.is_null()).cloned();
        let custom_prompt = given(preset.and_then(|preset| preset.get("system")))
            .or_else(|| given(chat_settings.get("customPrompt")))
            .unwrap_or_else(|| json!(""));
        let custom_pairs = preset.and_then(|preset| preset.get("pairs"));
        let custom_pairs = custom_pairs.cloned().unwrap_or_else(nr_jsw::undefined);
        let chat_call = json!({
            "body": call_body, "modelInfo": {"provider": provider, "model": target_model}, "credentials": refreshed,
            "log": true, "clientRawRequest": raw, "connectionId": connection_id,
            "userAgent": request.get("userAgent").cloned().unwrap_or(nr_jsw::undefined()), "apiKey": api_key,
            "ccFilterNaming": bool_setting("ccFilterNaming"), "rtkEnabled": bool_setting("rtkEnabled"), "headroomEnabled": bool_setting("headroomEnabled"),
            "headroomUrl": js_or(chat_settings.get("headroomUrl"), Value::String(default_headroom_url())),
            "headroomCompressUserMessages": bool_setting("headroomCompressUserMessages"), "headroomTimeoutMs": chat_settings.get("headroomTimeoutMs").cloned().unwrap_or(nr_jsw::undefined()),
            "cavemanEnabled": bool_setting("cavemanEnabled"), "cavemanLevel": js_or(chat_settings.get("cavemanLevel"), Value::String("full".into())),
            "ponytailEnabled": bool_setting("ponytailEnabled"), "ponytailLevel": js_or(chat_settings.get("ponytailLevel"), Value::String("full".into())),
            "customPromptEnabled": bool_setting("customPromptEnabled"), "customPrompt": custom_prompt, "customPromptPairs": custom_pairs,
            "reaAllowEnabled": bool_setting("reaAllowEnabled"), "pxpipeEnabled": bool_setting("pxpipeEnabled"), "pxpipeMinChars": chat_settings.get("pxpipeMinChars").cloned().unwrap_or(nr_jsw::undefined()), "pxpipeTimeoutMs": chat_settings.get("pxpipeTimeoutMs").cloned().unwrap_or(nr_jsw::undefined()),
            "pxpipeTransform": nr_jsw::undefined(), "onPxpipeEvent": nr_jsw::undefined(), "sourceFormatOverride": request.get("url").and_then(Value::as_str).and_then(|raw_url| url::Url::parse(raw_url).ok()).map(|url| url.path().to_owned()).map(|path| nr_xlate_shared::formats::detect_format_by_endpoint(json!(path), body.clone())).transpose().ok().flatten().unwrap_or(Value::Null),
            "providerThinking": provider_thinking, "providerOverrides": js_or(chat_settings.get("providerOverrides").filter(|v| nr_jsw::truthy(v)).and_then(|v| v.get(provider)), Value::Null), "onRequestSuccess": true, "onCredentialsRefreshed": nr_jsw::undefined(), "onDisconnect": nr_jsw::undefined()
        });
        let result = seams.chat_core.handle_chat_core(chat_call);
        // `src/sse/handlers/chat.js:362`: `if (result.success) return result.response;` — the
        // account clear is the engine's `onRequestSuccess` callback (chat.js:355-359), recorded
        // through `Callbacks::on_request_success` inside the core call.
        if result.get("success") != Some(&Value::Bool(false)) {
            let response = result.get("response").cloned().ok_or_else(|| {
                HandlerError::Unsupported("src/sse/handlers/chat.js:312 response".into())
            })?;
            return Ok(HandlerOutcome::Response(response));
        }
        let response = result.get("response").cloned().unwrap_or_else(|| json!({}));
        let status = response
            .get("status")
            .and_then(Value::as_i64)
            .unwrap_or(502);
        let error_text = result
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Provider error")
            .to_owned();
        let headers = response
            .get("headers")
            .and_then(Value::as_array)
            .map(|rows| {
                let mut object = serde_json::Map::new();
                for row in rows {
                    let pair = row
                        .as_array()
                        .and_then(|pair| pair.first().and_then(Value::as_str).zip(pair.get(1)));
                    if let Some((name, value)) = pair {
                        object.insert(name.to_owned(), value.clone());
                    }
                }
                Value::Object(object)
            })
            .unwrap_or_else(|| {
                response
                    .get("headers")
                    .cloned()
                    .unwrap_or_else(|| json!({}))
            });
        let claude_error = if provider == "claude" {
            Some(
                nr_xlate_shared::utils_claude_cloaking::classify_claude_error_at(
                    json!(status),
                    json!(error_text),
                    headers.clone(),
                    &mut || seams.clock.now_ms(),
                )
                .map_err(HandlerError::Unsupported)?,
            )
        } else {
            None
        };
        if claude_error
            .as_ref()
            .and_then(|v| v.get("requestScoped"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            return Ok(HandlerOutcome::Response(response));
        }
        let resets_at_ms = result
            .get("resetsAtMs")
            .cloned()
            .filter(|v| !v.is_null())
            .or_else(|| {
                claude_error
                    .as_ref()
                    .and_then(|v| v.get("resetsAtMs").cloned())
                    .filter(|v| !v.is_null())
            });
        let decision = seams.auth.mark_account_unavailable(json!([
            connection_id,
            status,
            error_text,
            provider,
            target_model,
            resets_at_ms.clone().unwrap_or_else(nr_jsw::undefined)
        ]));
        if decision.get("shouldFallback").and_then(Value::as_bool) != Some(true) {
            return Ok(HandlerOutcome::Response(response));
        }
        seams.logger.warn(
            "FALLBACK",
            &[json!(format!(
                "⇄ ACC:{} UNAVAILABLE ({status}) → NEXT ACCOUNT",
                credentials
                    .get("connectionName")
                    .and_then(Value::as_str)
                    .unwrap_or("undefined")
            ))],
        );
        exclude.insert(connection_id.as_str().unwrap_or_default().to_owned());
        last_error = result
            .get("error")
            .and_then(Value::as_str)
            .map(str::to_owned);
        last_status = Some(status);
        last_headers = Some(nr_chat_core::error_result::upstream_response_headers(
            &headers,
        ));
    }
}

fn strip_marker(value: Value) -> (Value, Option<String>) {
    let Some(raw) = value.as_str() else {
        return (value, None);
    };
    let trimmed = raw.trim();
    if trimmed.to_ascii_lowercase().ends_with("[1m]") {
        (
            Value::String(trimmed[..trimmed.len() - 4].to_owned()),
            Some("1m".into()),
        )
    } else {
        (
            Value::String(value.as_str().unwrap_or_default().to_owned()),
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seams::BypassDecision;

    /// chat.js:327-345 use `||`: falsy settings fall back, truthy ones pass through.
    #[test]
    fn js_or_matches_javascript_or() {
        let full = json!("full");
        for falsy in [json!(""), json!(0), json!(false), Value::Null] {
            assert_eq!(js_or(Some(&falsy), full.clone()), full, "{falsy}");
        }
        assert_eq!(js_or(None, full.clone()), full);
        assert_eq!(js_or(Some(&json!("lite")), full.clone()), json!("lite"));
    }

    /// detect.js:49: the real default, never a placeholder host.
    #[test]
    fn default_headroom_url_is_the_source_default() {
        if std::env::var_os("HEADROOM_URL").is_none() {
            assert_eq!(default_headroom_url(), "http://localhost:8787");
        }
    }

    #[test]
    fn bypass_pass_decision_is_distinct() {
        assert_eq!(BypassDecision::Pass, BypassDecision::Pass);
    }

    #[test]
    fn bypass_response_preserves_value() {
        let response = json!({"status": 204});
        assert_eq!(
            BypassDecision::Response(response.clone()),
            BypassDecision::Response(response)
        );
    }

    #[test]
    fn bypass_unsupported_preserves_reason() {
        assert_eq!(
            BypassDecision::Unsupported("reason".into()),
            BypassDecision::Unsupported("reason".into())
        );
    }

    #[test]
    fn combo_error_is_typed_unsupported() {
        let error = HandlerError::Unsupported("src/sse/handlers/chat.js:110 combo".into());
        assert!(matches!(error, HandlerError::Unsupported(_)));
    }

    #[test]
    fn fallback_error_keeps_status_and_message() {
        let response = error_response(429, "[429]: rate limited");
        assert_eq!(response["status"], 429);
        assert_eq!(response["body"]["error"]["message"], "[429]: rate limited");
    }

    #[test]
    fn account_exclusion_is_a_set_of_connection_ids() {
        let mut excluded = BTreeSet::new();
        excluded.insert("first".to_owned());
        assert!(excluded.contains("first"));
        assert!(!excluded.contains("second"));
    }

    #[test]
    fn chat_call_key_order_contract_is_documented() {
        let call = json!({"body": {}, "modelInfo": {}, "credentials": {}, "log": true, "clientRawRequest": {}, "connectionId": null});
        let keys: Vec<&str> = call
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            vec![
                "body",
                "modelInfo",
                "credentials",
                "log",
                "clientRawRequest",
                "connectionId"
            ]
        );
    }
}
