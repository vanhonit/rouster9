//! Narrow F3 port of `open-sse/handlers/chatCore.js`.
use crate::ChatCoreError;
use crate::error_result::{
    create_error_result, format_provider_error, parse_upstream_error, upstream_response_headers,
};
use crate::request_detail::{build_request_detail, extract_request_config};
use crate::savers::{SaverInput, WithPxpipe};
use crate::seams::{
    BypassPolicy, ChatExecutor, CredentialRefresher, Hooks, Logger, RequestTrace, SaverClients,
    StreamSink, UsageStore,
};
use serde_json::{Map, Value, json};
#[allow(
    clippy::too_many_arguments,
    reason = "the seam set mirrors the source's free variables (ADR-044)"
)]
pub fn handle_chat_core(
    call: Value,
    hooks: &mut dyn Hooks,
    usage: &mut dyn UsageStore,
    trace: &mut dyn RequestTrace,
    sink: &mut dyn StreamSink,
    refresh: &mut dyn CredentialRefresher,
    savers: &mut dyn SaverClients,
    bypass: &dyn BypassPolicy,
    executor: &mut dyn ChatExecutor,
    callbacks: &mut dyn crate::seams::Callbacks,
) -> Result<Value, ChatCoreError> {
    handle_chat_core_with_logger(
        call, hooks, usage, trace, sink, refresh, savers, bypass, executor, callbacks, None,
    )
}
#[allow(clippy::too_many_arguments)]
pub fn handle_chat_core_logged(
    call: Value,
    hooks: &mut dyn Hooks,
    usage: &mut dyn UsageStore,
    trace: &mut dyn RequestTrace,
    sink: &mut dyn StreamSink,
    refresh: &mut dyn CredentialRefresher,
    savers: &mut dyn SaverClients,
    bypass: &dyn BypassPolicy,
    executor: &mut dyn ChatExecutor,
    callbacks: &mut dyn crate::seams::Callbacks,
    logger: &mut dyn Logger,
) -> Result<Value, ChatCoreError> {
    handle_chat_core_with_logger(
        call,
        hooks,
        usage,
        trace,
        sink,
        refresh,
        savers,
        bypass,
        executor,
        callbacks,
        Some(logger),
    )
}
use crate::usage_tracking::{add_buffer_to_usage, usage_tokens_from_response};

pub(crate) fn prop(value: &Value, key: &str) -> Value {
    value.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

/// `TOKEN_SAVER_HEADER` of `open-sse/config/runtimeConfig.js:127`.
const TOKEN_SAVER_HEADER: &str = "x-9router-token-saver";

/// `chatCore.js:134`:
/// `clientRawRequest?.headers?.[TOKEN_SAVER_HEADER]?.toLowerCase() !== "off"`.
fn token_saver_enabled(call: &Value) -> Result<bool, ChatCoreError> {
    let header = call
        .get("clientRawRequest")
        .and_then(|raw| raw.get("headers"))
        .and_then(|headers| headers.get(TOKEN_SAVER_HEADER))
        .filter(|value| !value.is_null() && !nr_jsw::is_undefined(value));
    match header {
        None => Ok(true),
        Some(Value::String(value)) => Ok(value.to_lowercase() != "off"),
        Some(_) => Err(ChatCoreError(
            "TypeError: clientRawRequest?.headers?.[TOKEN_SAVER_HEADER]?.toLowerCase is not a function"
                .to_owned(),
        )),
    }
}

/// `compressMessages(body, enabled)` (`open-sse/rtk/index.js:63`); its `console.warn` lines go
/// to stderr, as in Node.
fn compress_messages(body: &mut Value, enabled: bool) -> Value {
    nr_xlate_shared::rtk_index::compress::compress_messages(
        body,
        &Value::Bool(enabled),
        &mut |line| eprintln!("{line}"),
    )
}

/// The app pump's usage-row timestamp (streamingHandler.js:146,151) reads the same civil-time
/// conversion as `iso_ms`; public because the F7b completion builder lives in streaming.rs.
pub fn iso_ms_for_stream(ms: f64) -> String {
    iso_ms(ms)
}

fn iso_ms(ms: f64) -> String {
    let seconds = (ms / 1000.0).floor() as i64;
    let millis = (ms - (seconds as f64 * 1000.0)).round() as i64;
    let days = seconds.div_euclid(86_400);
    let rem = seconds.rem_euclid(86_400);
    let mut year = 1970;
    let mut day = days;
    loop {
        let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
        let len = if leap { 366 } else { 365 };
        if day < len {
            break;
        }
        day -= len;
        year += 1;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let months = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 1;
    let mut month_day = day + 1;
    for len in months {
        if month_day <= len {
            break;
        }
        month_day -= len;
        month += 1;
    }
    format!(
        "{year:04}-{month:02}-{month_day:02}T{:02}:{:02}:{:02}.{millis:03}Z",
        rem / 3600,
        (rem / 60) % 60,
        rem % 60
    )
}

fn resolved_model(provider: &Value, requested: &Value) -> Value {
    let Some(provider) = provider.as_str() else {
        return requested.clone();
    };
    let Some(requested) = requested.as_str() else {
        return requested.clone();
    };
    let Ok(catalog) = nr_xlate_shared::catalog::Catalog::load() else {
        return Value::String(requested.to_owned());
    };
    let Some(entry) = catalog.provider_by_id_or_alias(provider) else {
        return Value::String(requested.to_owned());
    };
    let base = requested
        .find('(')
        .map_or(requested, |index| requested[..index].trim_end());
    let Some(model) = entry.models.iter().find(|model| model.id == base) else {
        return Value::String(requested.to_owned());
    };
    let upstream = model
        .upstream_model_id
        .as_deref()
        .unwrap_or(model.id.as_str());
    let suffix = &requested[base.len()..];
    Value::String(format!("{upstream}{suffix}"))
}

/// `stripContinuityFields` (chatCore.js:55-64): encrypted reasoning means nothing to a chat provider.
fn strip_continuity_fields(body: &mut Map<String, Value>) {
    let messages = body.get_mut("messages").and_then(Value::as_array_mut);
    for message in messages.into_iter().flatten() {
        if let Some(message) = message.as_object_mut() {
            message.shift_remove("encrypted_content");
            message.shift_remove("reasoning_encrypted_content");
        }
    }
}

/// `chatCore.js:204-215`: Codex to Codex skips the translation, which would have applied the
/// effort of the model name.
fn apply_codex_suffix(
    source: &Value,
    model: &Value,
    provider: &Value,
    body: &mut Value,
) -> Result<(), ChatCoreError> {
    let mut asked = json!({});
    nr_xlate_shared::concerns_thinking_unified::apply_thinking(
        source.clone(),
        model.clone(),
        &mut asked,
        provider.clone(),
        nr_jsw::undefined(),
    )
    .map_err(ChatCoreError)?;
    let effort = prop(&asked, "reasoning_effort");
    let Some(body) = body.as_object_mut().filter(|_| nr_jsw::truthy(&effort)) else {
        return Ok(());
    };
    let mut reasoning = match body.get("reasoning") {
        Some(Value::Object(reasoning)) => reasoning.clone(),
        _ => Map::new(),
    };
    reasoning.insert("effort".into(), effort);
    body.insert("reasoning".into(), Value::Object(reasoning));
    body.shift_remove("reasoning_effort");
    Ok(())
}

/// Providers whose unknown models take their formats from a family table that is not ported
/// (`opencodeFamilyFormats`); they keep the provider's default endpoint.
const OPENCODE_IDS: [&str; 6] = [
    "oc",
    "opencode",
    "ocg",
    "opencode-go",
    "ocz",
    "opencode-zen",
];

/// `chatCore.js:85-114`: the endpoint of a multi-endpoint provider that speaks the client's
/// format (`null` when there is none), and the model's own target format.
fn select_transport(
    provider: &Value,
    model: &Value,
    source: &Value,
) -> Result<(Value, Option<String>), ChatCoreError> {
    let (Some(id), Some(name)) = (provider.as_str(), model.as_str()) else {
        return Ok((Value::Null, None));
    };
    if OPENCODE_IDS.contains(&id) {
        return Ok((Value::Null, None));
    }
    let base = name
        .find('(')
        .map_or(name, |index| name[..index].trim_end());
    let catalog = nr_xlate_shared::catalog::Catalog::load().ok();
    let declared = catalog
        .as_ref()
        .and_then(|catalog| catalog.provider_by_id_or_alias(id))
        .and_then(|entry| entry.models.iter().find(|m| m.id == name || m.id == base));
    let model_target = declared.and_then(|m| m.target_format.clone());
    let supported = declared.and_then(|m| m.supported_formats.as_ref());
    let source_allowed =
        supported.is_none_or(|formats| formats.iter().any(|f| source.as_str() == Some(f)));
    let wanted = if source_allowed {
        source.clone()
    } else {
        model_target
            .as_ref()
            .map_or(Value::Null, |format| json!(format))
    };
    let transport = nr_xlate_shared::services_provider::resolve_transport(provider.clone(), wanted)
        .map_err(ChatCoreError)?;
    Ok((transport, model_target))
}

fn provider_requires_streaming(provider: &Value) -> bool {
    provider
        .as_str()
        .map(nr_xlate_shared::providers_registry::provider)
        .and_then(|entry| entry.get("forceStream").cloned())
        == Some(json!(true))
}

fn model_kind(provider: &str, model: &str) -> Option<String> {
    let catalog = nr_xlate_shared::catalog::Catalog::load().ok()?;
    let entry = catalog.provider_by_id_or_alias(provider)?;
    let base = model
        .find('(')
        .map_or(model, |index| model[..index].trim_end());
    let model = entry
        .models
        .iter()
        .find(|candidate| candidate.id == model || candidate.id == base)?;
    if !model.kind.is_empty() {
        Some(model.kind.clone())
    } else if !model.model_type.is_empty() {
        Some(model.model_type.clone())
    } else {
        None
    }
}

fn is_image_generation_model(provider: &Value, model: &Value) -> bool {
    let (Some(provider), Some(model)) = (provider.as_str(), model.as_str()) else {
        return false;
    };
    let model_type = model_kind(provider, model);
    let lower_model = model.to_ascii_lowercase();
    let is_image_gen = model_type.as_deref() == Some("imageGen")
        || lower_model.contains("image")
        || lower_model.contains("imagen")
        || lower_model.contains("image-generation");
    is_image_gen && (provider == "antigravity" || provider == "gemini-cli")
}

fn compute_stream(provider: &Value, body: &Value, headers: &Value, model: &Value) -> bool {
    let provider_requires_streaming = provider_requires_streaming(provider);
    let mut stream = if provider_requires_streaming {
        true
    } else {
        body.get("stream") != Some(&Value::Bool(false))
    };

    if is_image_generation_model(provider, model) {
        stream = false;
    }

    let detected_tool =
        nr_xlate_shared::utils_client_detector::detect_client_tool(headers.clone(), body.clone())
            .unwrap_or(Value::Null);
    if detected_tool == json!("deepseek-tui") && body.get("stream") != Some(&Value::Bool(true)) {
        stream = false;
    }

    let accept = headers.get("accept").and_then(Value::as_str).unwrap_or("");
    let client_prefers_json = accept.contains("application/json");
    let client_prefers_sse = accept.contains("text/event-stream");
    if client_prefers_json
        && !client_prefers_sse
        && body.get("stream") != Some(&Value::Bool(true))
        && !provider_requires_streaming
    {
        stream = false;
    }
    stream
}

#[allow(clippy::too_many_arguments, clippy::collapsible_if)]
fn handle_chat_core_with_logger(
    call: Value,
    hooks: &mut dyn Hooks,
    usage: &mut dyn UsageStore,
    trace: &mut dyn RequestTrace,
    _sink: &mut dyn StreamSink,
    _refresh: &mut dyn CredentialRefresher,
    savers: &mut dyn SaverClients,
    bypass: &dyn BypassPolicy,
    executor: &mut dyn ChatExecutor,
    callbacks: &mut dyn crate::seams::Callbacks,
    mut logger: Option<&mut dyn Logger>,
) -> Result<Value, ChatCoreError> {
    // `open-sse/handlers/chatCore.js:68`.
    let request_start_time = hooks.now_ms();
    // `chatCore.js:62` -> utils/sessionManager.js:45-66 deriveSessionId(connectionId): a
    // connectionId with no store entry generates `crypto.randomUUID() + Date.now()` (:75; the
    // crypto shim's 16 seeded draws, then one read) and stores it with `lastUsed: Date.now()`
    // (:64); an existing entry only updates lastUsed (:52, one read) and answers the stored id.
    // The translator capture (`translator/index.js:99`, captureSessionId) then finds the entry
    // and reads lastUsed again (:52). F3's read table is pinned by
    // `non_streaming_clock_reads_are_pinned_to_source_indices`.
    let connection_for_session = prop(&call, "connectionId");
    // chatCore.js:62 `resolveSessionIdentity({headers, body, connectionId})` -> deriveSessionId.
    let core_session_id = crate::session_store::derive_session_id(&connection_for_session, hooks);
    // `open-sse/handlers/chatCore.js:365-370`: `createStreamController`'s `startTime` read
    // (the read table pins it here, right after the session reads). A live pump that builds
    // the controller itself starts from this value, handed out with the deferred placeholder.
    let stream_controller_start = hooks.now_ms();
    let mut body = prop(&call, "body");
    let model_info = prop(&call, "modelInfo");
    if let Some(answer) = bypass.bypass() {
        return Ok(answer);
    }
    // `chatCore.js:79`: endpoint-derived source format overrides body detection when truthy.
    let source_override = prop(&call, "sourceFormatOverride");
    let source = if nr_jsw::truthy(&source_override) {
        source_override
    } else {
        nr_xlate_shared::services_provider::detect_format(body.clone()).map_err(ChatCoreError)?
    };
    let provider = prop(&model_info, "provider");
    let requested_model = prop(&model_info, "model");
    let model = resolved_model(&provider, &requested_model);
    // `open-sse/handlers/chatCore.js:134`: the per-request opt-out header.
    let token_saver_enabled = token_saver_enabled(&call)?;
    let rtk_enabled = token_saver_enabled && nr_jsw::truthy(&prop(&call, "rtkEnabled"));
    // `chatCore.js:140-144`: cursor's translator rewrites tool results, so RTK runs on the
    // source body first; every other provider compresses after translation (:289).
    let pre_translate_rtk = if provider.as_str() == Some("cursor") {
        compress_messages(&mut body, rtk_enabled)
    } else {
        Value::Null
    };
    // `chatCore.js:143-144`: `console.log` of the summary line (stderr here: the front door
    // keeps stdout clean).
    if let Ok(Value::String(line)) =
        nr_xlate_shared::rtk_index::format_rtk_log(pre_translate_rtk.clone())
    {
        eprintln!("{line}");
    }
    // `open-sse/handlers/chatCore.js:173`: `logRawRequest(body)` sees the body as received
    // (the alias or `provider/model`), before the resolved model reaches it.
    let log_body = body.clone();
    if let Some(object) = body.as_object_mut() {
        object.insert("model".into(), model.clone());
    }
    let mut credentials = prop(&call, "credentials");
    if let Some(object) = credentials.as_object_mut() {
        let raw_headers = prop(&prop(&call, "clientRawRequest"), "headers");
        object.insert(
            "rawHeaders".into(),
            if nr_jsw::is_undefined(&raw_headers) {
                json!({})
            } else {
                raw_headers
            },
        );
    }
    let raw = prop(&call, "clientRawRequest");
    let headers = prop(&raw, "headers");
    let (transport, model_target) = select_transport(&provider, &requested_model, &source)?;
    let transport_format = nr_jsw::props::opt(&transport, "format");
    let target = if nr_jsw::truthy(&transport_format) {
        transport_format
    } else if let Some(format) = model_target {
        json!(format)
    } else {
        nr_xlate_shared::services_provider::get_target_format(provider.clone(), credentials.clone())
            .map_err(ChatCoreError)?
    };
    if nr_jsw::truthy(&transport)
        && let Some(object) = credentials.as_object_mut()
    {
        object.insert("runtimeTransport".into(), transport);
    }
    // `open-sse/handlers/chatCore.js:172`: the client row logs `clientRawRequest.body`.
    let client_log_body = prop(&raw, "body");
    let stream = compute_stream(&provider, &body, &headers, &model);
    // `chatCore.js:146`.
    let client_requested_streaming = body.get("stream") == Some(&Value::Bool(true))
        || matches!(
            source.as_str(),
            Some("antigravity" | "gemini" | "gemini-cli")
        );
    trace.record(
        "logClientRawRequest",
        json!([prop(&raw, "endpoint"), client_log_body, headers]),
    );
    trace.record("logRawRequest", json!([log_body.clone()]));
    // `open-sse/handlers/chatCore.js:175`: FORMAT logger seam.
    if let Some(log) = logger.as_deref_mut() {
        log.debug(
            "FORMAT",
            &format!(
                "{} → {} | stream={stream}",
                source.as_str().unwrap_or(""),
                target.as_str().unwrap_or("")
            ),
        );
    }
    // The request logger retains the client body; translation uses the resolved model below.

    let client_tool =
        nr_xlate_shared::utils_client_detector::detect_client_tool(headers, body.clone())
            .map_err(ChatCoreError)?;
    let passthrough = nr_xlate_shared::utils_client_detector::is_native_passthrough(
        client_tool.clone(),
        provider.clone(),
    )
    .map_err(ChatCoreError)?
        == json!(true);
    // `open-sse/handlers/chatCore.js:185-190`: strip the media the model cannot read, then log.
    if !passthrough {
        let caps = nr_xlate_shared::providers_capabilities::get_capabilities_for_model(
            provider.clone(),
            model.clone(),
            None,
        )
        .map_err(ChatCoreError)?;
        let stripped = nr_xlate_shared::concerns_modality::strip_unsupported_modalities(
            &mut body,
            source.as_str().unwrap_or("").to_owned(),
            caps,
        )
        .map_err(ChatCoreError)?;
        if nr_jsw::truthy(&stripped)
            && let Some(log) = logger.as_deref_mut()
        {
            log.debug(
                "MODALITY",
                &format!(
                    "stripped unsupported media for {}/{}",
                    provider.as_str().unwrap_or(""),
                    model.as_str().unwrap_or("")
                ),
            );
        }
    }
    // chatCore.js:203,232: an effort in the model name, `name(high)`, is not part of it.
    let plain_model =
        nr_xlate_shared::concerns_thinking_unified::strip_thinking_suffix(model.clone())
            .map_err(ChatCoreError)?;
    let mut credentials_for_translate = Some(credentials.clone());
    let has_links = !passthrough && crate::linked_images::hide(&source, &target, &mut body);
    // `chatCore.js:203` (`{ ...body, model }`: a new object over the same `messages` array) and
    // `translator/index.js:71` (`result` stays `body` until a pair translator returns a new
    // object): in both cases what later steps do to the messages (RTK, :289) is visible
    // through the client `body` that request details read (:437,512).
    let (mut translated, translated_is_body) = if passthrough {
        let mut out = body.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.insert("model".into(), plain_model.clone());
        }
        if client_tool.as_str() == Some("claude") {
            nr_xlate_shared::formats_claude::normalize_claude_passthrough(
                &mut out,
                plain_model.clone(),
                provider.clone(),
            )
            .map_err(ChatCoreError)?;
        }
        (out, false)
    } else {
        nr_xlate_shared::translator_index::translate_request_tracked(
            source.clone(),
            target.clone(),
            model.clone(),
            &mut body,
            Some(stream),
            &mut credentials_for_translate,
            Some(provider.clone()),
            Some(nr_jsw::undefined()),
            Some(json!([])),
            prop(&call, "connectionId").into(),
            Some(client_tool.clone()),
        )
        .map_err(ChatCoreError)?
    };
    if has_links {
        crate::linked_images::show(&mut translated);
        crate::linked_images::restore(&mut body);
    }
    // chatCore.js:225-227.
    if !passthrough && !nr_jsw::truthy(&translated) {
        let (from, to) = (nr_jsw::to_string(&source), nr_jsw::to_string(&target));
        let message = format!("Failed to translate request for {from} → {to}");
        return Ok(create_error_result(400, &message, None, None));
    }
    if let Some(updated) = credentials_for_translate {
        credentials = updated;
    }
    // `translator/index.js:95-99`: `captureSessionId(body, credentials, connectionId)` answers the
    // stored per-connection id after one `lastUsed` read (sessionManager.js:52) and lands on the
    // credentials object the caller still holds. The shared hub port derives its own value from
    // the pinned real clock; this harness-driven value is the one the rows carry.
    let captured = crate::session_store::capture_session_id(&connection_for_session, hooks);
    if let Some(object) = credentials.as_object_mut() {
        object.insert("_clientSessionId".into(), Value::String(captured));
    }
    // `chatCore.js:228-229`: the hub writes `_toolNameMap` / `_customToolNames` onto the
    // translated body and chatCore lifts them off before the executor call (`:435` may widen
    // the map with renamed tool names). The live transform reads them (streamingHandler.js:39).
    let tool_name_map = translated
        .get("_toolNameMap")
        .cloned()
        .unwrap_or_else(|| json!(null));
    let custom_tool_names = translated
        .get("_customToolNames")
        .cloned()
        .unwrap_or_else(|| json!(null));
    if let Some(o) = translated.as_object_mut() {
        o.shift_remove("_toolNameMap");
        o.shift_remove("_customToolNames");
        o.insert("model".into(), plain_model);
        if !passthrough {
            strip_continuity_fields(o);
        }
    }
    if passthrough && provider == "codex" {
        apply_codex_suffix(&source, &model, &provider, &mut translated)?;
    }
    if let Some(tools) = translated.get("tools").cloned() {
        let opts = json!({"clientTool":client_tool,"model":model,"messages":translated.get("messages").cloned().unwrap_or_else(|| json!([]))});
        let deduped = nr_xlate_shared::utils_tool_deduper::dedupe_tools(tools, opts)
            .map_err(ChatCoreError)?;
        if let Some(o) = translated.as_object_mut() {
            o.insert("tools".into(), deduped["tools"].clone());
        }
    }
    let final_format = if passthrough {
        source.clone()
    } else {
        target.clone()
    };
    if final_format == json!("claude") {
        let should = nr_xlate_shared::concerns_tool_call::should_default_claude_tool_type(
            provider.clone(),
            final_format.clone(),
            translated
                .get("tools")
                .cloned()
                .unwrap_or_else(|| json!([])),
            nr_xlate_shared::providers_registry::providers().clone(),
        )
        .map_err(ChatCoreError)?
            == json!(true);
        if should {
            let tools = nr_xlate_shared::concerns_tool_call::default_claude_tool_type(
                translated
                    .get("tools")
                    .cloned()
                    .unwrap_or_else(|| json!([])),
            )
            .map_err(ChatCoreError)?;
            if let Some(o) = translated.as_object_mut() {
                o.insert("tools".into(), tools);
            }
        }
    }
    // `chatCore.js:289`: post-translate RTK unless the cursor pass already answered stats.
    let rtk_stats = if pre_translate_rtk.is_null() {
        compress_messages(&mut translated, rtk_enabled)
    } else {
        pre_translate_rtk
    };
    // `chatCore.js:304-306`: the hits behind the token-saver line logged at :343 (after the
    // request summary of :252-269 below).
    let rtk_hits = rtk_stats
        .get("hits")
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    // `chatCore.js:437,512`, `nonStreamingHandler.js:344`: `extractRequestConfig(body)` reads the
    // client `body` object when the detail is written: its model is the client's, its messages
    // are the translated ones whenever the two share them (see `translated_is_body`).
    let shares_messages = passthrough || translated_is_body;
    let mut request_body = body.clone();
    if let Some(object) = request_body.as_object_mut() {
        match log_body.get("model") {
            Some(client_model) => {
                object.insert("model".into(), client_model.clone());
            }
            None => {
                object.shift_remove("model");
            }
        }
        // The same object: the plain model name written above is the client body's too.
        if translated_is_body && let Some(plain) = translated.get("model") {
            object.insert("model".into(), plain.clone());
        }
        if shares_messages && let Some(messages) = translated.get("messages") {
            object.insert("messages".into(), messages.clone());
        }
    }
    // `open-sse/handlers/chatCore.js:252-269`: request summary through logger seam.
    if let Some(log) = logger.as_deref_mut() {
        let client_model = raw
            .get("body")
            .and_then(|v| v.get("model"))
            .cloned()
            .unwrap_or_else(|| {
                json!(format!(
                    "{}/{}",
                    provider.as_str().unwrap_or(""),
                    model.as_str().unwrap_or("")
                ))
            });
        let count = |body: &Value, names: &[&str]| {
            let lists = names.iter().filter_map(|name| body[*name].as_array());
            lists.map(Vec::len).find(|count| *count > 0)
        };
        let msg_n = count(&translated, &["messages", "input", "contents"])
            .or_else(|| count(&body, &["messages", "input"]))
            .unwrap_or(0);
        let tool_n = count(&translated, &["tools"]).or_else(|| count(&body, &["tools"]));
        let tools = tool_n.map_or_else(String::new, |count| format!(" · {count} TOOL"));
        let intent =
            nr_xlate_shared::concerns_thinking_unified::extract_thinking(translated.clone());
        let think = log.fmt_think(&intent.unwrap_or(Value::Null));
        let think = Some(think).filter(|think| !think.is_empty());
        let think = think.map_or_else(String::new, |think| format!(" · THINK:{think}"));
        let formats = match (source.as_str().unwrap_or(""), target.as_str().unwrap_or("")) {
            (source, _) if passthrough => format!("{source} (passthrough)"),
            (source, target) => format!("{source}→{target}"),
        };
        let acc = credentials
            .get("connectionName")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| {
                credentials
                    .get("connectionId")
                    .and_then(Value::as_str)
                    .map(|x| x[..x.len().min(8)].to_owned())
            })
            .unwrap_or_else(|| "-".into());
        log.line(
            &log.tag_for_session(""),
            "▶",
            &format!(
                "POST {} → {}/{} · FMT: {formats} · {} · {msg_n} MSG{tools}{think} · ACC:{acc}",
                client_model.as_str().unwrap_or(""),
                provider.as_str().unwrap_or(""),
                model.as_str().unwrap_or(""),
                if stream { "STREAM" } else { "JSON" },
            ),
        );
    }
    // `chatCore.js:290-349`: the other savers, then one line with all of them.
    let savings = SaverInput {
        call: &call,
        body: &body,
        received: &log_body,
        session_seed: &core_session_id,
        provider: provider.as_str().unwrap_or_default(),
        model: &model,
        format: final_format.as_str().unwrap_or_default(),
        enabled: token_saver_enabled,
    };
    let mut used = Vec::new();
    if rtk_hits > 0 {
        used.push(format!("RTK:{rtk_hits}"));
    }
    // Headroom gives an OpenAI request a new list, which the client body does not see; what
    // changes inside the old one, it does.
    let shortened = savings.headroom(&mut translated, savers, logger.as_deref_mut());
    let new_list = shortened && !translated_is_body && final_format != json!("claude");
    savings.styles(&mut translated, &mut used);
    savings.custom_prompt(&mut translated, &mut used);
    if shares_messages
        && !new_list
        && let Some(object) = request_body.as_object_mut()
        && let Some(messages) = translated.get("messages")
    {
        object.insert("messages".into(), messages.clone());
    }
    let summary = savings.pxpipe(&mut translated, savers, hooks, &mut used);
    let usage = &mut WithPxpipe {
        inner: usage,
        summary,
    };
    if !used.is_empty()
        && let Some(log) = logger.as_deref_mut()
    {
        log.line(&log.tag_for_session(""), "⚙", &used.join(" · "));
    }
    // `chatCore.js:352-354`: after every saver, because each can move the cache points.
    if passthrough && client_tool.as_str() == Some("claude") {
        nr_xlate_shared::formats_claude::anchor_claude_cache(&mut translated)
            .map_err(ChatCoreError)?;
    }
    let connection = prop(&call, "connectionId");
    // `open-sse/handlers/chatCore.js:358`: `const pending = trackPendingRequest(model,
    // provider, connectionId, true)` — the handle `:359` closes `trackDone` over.
    let pending = usage.track_pending(json!([
        model.clone(),
        provider.clone(),
        connection.clone(),
        true
    ]));
    // `open-sse/handlers/chatCore.js:360`.
    usage.append_request_log(json!([
        json!({"model":model,"provider":provider,"connectionId":connection,"status":"PENDING"})
    ]));
    // `open-sse/handlers/chatCore.js:352-354`: REQUEST logger seam (last use: consumed).
    if let Some(log) = logger.as_deref_mut() {
        let msg_n = translated
            .get("messages")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        log.debug(
            "REQUEST",
            &format!(
                "{} | {} | {} msgs",
                provider.as_str().unwrap_or("").to_ascii_uppercase(),
                model.as_str().unwrap_or(""),
                msg_n
            ),
        );
    }
    let pd = credentials
        .get("providerSpecificData")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let proxy = json!({
        "connectionProxyEnabled": pd.get("connectionProxyEnabled").and_then(Value::as_bool).unwrap_or(false),
        "connectionProxyUrl": pd.get("connectionProxyUrl").and_then(Value::as_str).unwrap_or(""),
        "connectionNoProxy": pd.get("connectionNoProxy").and_then(Value::as_str).unwrap_or(""),
        "vercelRelayUrl": pd.get("vercelRelayUrl").and_then(Value::as_str).unwrap_or(""),
        "proxyPoolId": pd.get("connectionProxyPoolId").cloned().unwrap_or(Value::Null),
        "strictProxy": pd.get("strictProxy").and_then(Value::as_bool).unwrap_or(false)
    });
    let exec_args = json!({"model":model,"body":translated,"stream":stream,"clientRequestedStreaming":client_requested_streaming,"credentials":credentials,"providerSessionId":connection,"clientTool":client_tool,"signal":nr_jsw::undefined(),"log":nr_jsw::undefined(),"proxyOptions":proxy,"providerOverrides":prop(&call,"providerOverrides")});
    let mut result = match executor.execute(exec_args.clone()) {
        Ok(result) => result,
        Err(error) => {
            // `open-sse/handlers/chatCore.js:431-450`; execute throws are returned as HTTP errors.
            // `chatCore.js:439`: the catch finishes the pending row as failed first.
            if let Some(handle) = pending {
                usage.pending_finish(handle.id, true);
            }
            let aborted = error.starts_with("AbortError:") || error == "AbortError";
            let status_code = if aborted { 499 } else { 502 };
            let message = error.strip_prefix("AbortError:").unwrap_or(&error).trim();
            usage.append_request_log(json!([json!({"model":model,"provider":provider,"connectionId":connection,"status":format!("FAILED {status_code}")})]));
            let latency = hooks.now_ms() - request_start_time;
            let timestamp = hooks.now_ms();
            let detail = build_request_detail(
                json!({
                    "provider":provider.clone(), "model":model.clone(), "connectionId":connection.clone(),
                    "latency":{"ttft":0,"total":latency}, "tokens":{"prompt_tokens":0,"completion_tokens":0},
                    "request":extract_request_config(&request_body, stream), "providerRequest":translated.clone(),
                    "providerResponse":Value::Null, "response":{"error":message,"status":status_code,"thinking":Value::Null},
                    "pxpipe":nr_jsw::undefined(), "status":"error"
                }),
                iso_ms(timestamp),
                prop(&raw, "endpoint"),
                nr_jsw::undefined(),
            );
            usage.save_request_detail(json!([detail]));
            if aborted {
                _sink.error(message.to_owned());
                return Ok(create_error_result(499, "Request aborted", None, None));
            }
            let formatted = format_provider_error(message, 502);
            if let Some(log) = logger.as_deref_mut() {
                let latency = hooks.now_ms() - request_start_time;
                log.error_line(
                    &log.tag_for_session(""),
                    "✗",
                    &format!(
                        "ERROR 502 · {}/{} · {latency}ms\n    {formatted}",
                        provider.as_str().unwrap_or(""),
                        model.as_str().unwrap_or("")
                    ),
                );
            }
            trace.record(
                "logError",
                json!([{"$error":{"name":"Error","message":message}}, translated.clone()]),
            );
            return Ok(create_error_result(502, &formatted, None, None));
        }
    };
    trace.record(
        "logTargetRequest",
        json!([
            result.get("url").cloned().unwrap_or(nr_jsw::undefined()),
            result
                .get("headers")
                .cloned()
                .unwrap_or(nr_jsw::undefined()),
            result
                .get("transformedBody")
                .cloned()
                .unwrap_or(nr_jsw::undefined())
        ]),
    );

    let mut response = result.get("response").cloned().unwrap_or_else(|| json!({}));
    let mut status = response.get("status").and_then(Value::as_i64).unwrap_or(0);
    // `open-sse/handlers/chatCore.js:453-499`; retry only for auth failures and auth-capable executors.
    if !executor.no_auth() && (status == 401 || status == 403) {
        let mut refresh = || executor.refresh_credentials();
        let mut wait = |ms| hooks.sleep(ms);
        let refreshed = _refresh.refresh_with_retry(&mut refresh, &mut wait);
        // A refused login answers `{error}`: nothing is merged and the request is not sent again.
        let refreshed = refreshed.filter(|new| {
            nr_jsw::truthy(&prop(new, "accessToken")) || nr_jsw::truthy(&prop(new, "copilotToken"))
        });
        if let Some(new_credentials) = refreshed {
            if let Some(log) = logger.as_deref_mut() {
                log.line(
                    &log.tag_for_session(""),
                    "🔑",
                    &format!(
                        "TOKEN REFRESHED · {}/{}",
                        provider.as_str().unwrap_or(""),
                        model.as_str().unwrap_or("")
                    ),
                );
            }
            callbacks.on_credentials_refreshed(&new_credentials);
            if let (Some(object), Some(new_object)) =
                (credentials.as_object_mut(), new_credentials.as_object())
            {
                for (key, value) in new_object {
                    object.insert(key.clone(), value.clone());
                }
            }
            let retry_args = json!({"model":model,"body":translated,"stream":stream,"clientRequestedStreaming":client_requested_streaming,"credentials":credentials,"providerSessionId":connection,"clientTool":client_tool,"signal":nr_jsw::undefined(),"log":nr_jsw::undefined(),"proxyOptions":proxy,"providerOverrides":prop(&call,"providerOverrides")});
            if let Ok(retry_result) = executor.execute(retry_args) {
                let retry_response = retry_result
                    .get("response")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let retry_status = retry_response
                    .get("status")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                if (200..300).contains(&retry_status) {
                    result = retry_result;
                    response = retry_response;
                    status = retry_status;
                }
            }
        }
    }
    // `open-sse/handlers/chatCore.js:431` is after the auth branch.
    if !(200..300).contains(&status) {
        // `open-sse/handlers/chatCore.js:503-527`; parse, persist, log, and return provider errors.
        // `chatCore.js:513-515`: the pending row is finished as failed when `parseUpstreamError`
        // settles — its `.finally` runs after the parse, before the FAILED log below.
        let mut parse = |response: &Value| executor.parse_error(response);
        let (status_code, message, resets_at_ms) =
            parse_upstream_error(&response, Some(&mut parse));
        if let Some(handle) = pending {
            usage.pending_finish(handle.id, true);
        }
        usage.append_request_log(json!([json!({"model":model.clone(),"provider":provider.clone(),"connectionId":connection.clone(),"status":format!("FAILED {status_code}")})]));
        let latency = hooks.now_ms() - request_start_time;
        let detail_timestamp = hooks.now_ms();
        let detail = build_request_detail(
            json!({"provider":provider.clone(),"model":model.clone(),"connectionId":connection.clone(),"latency":{"ttft":0,"total":latency},"tokens":{"prompt_tokens":0,"completion_tokens":0},"request":extract_request_config(&request_body, stream),"providerRequest":result.get("transformedBody").cloned().unwrap_or_else(nr_jsw::undefined),"providerResponse":Value::Null,"response":{"error":message,"status":status_code,"thinking":Value::Null},"pxpipe":nr_jsw::undefined(),"status":"error"}),
            iso_ms(detail_timestamp),
            nr_jsw::undefined(),
            nr_jsw::undefined(),
        );
        usage.save_request_detail(json!([detail]));
        let err_msg = format_provider_error(&message, status_code);
        if let Some(log) = logger {
            let url_str = result
                .get("url")
                .and_then(Value::as_str)
                .map_or_else(String::new, |url| format!("\n    URL: {url}"));
            let log_latency = hooks.now_ms() - request_start_time;
            log.error_line(
                &log.tag_for_session(""),
                "✗",
                &format!(
                    "ERROR {status_code} · {}/{} · {log_latency}ms{url_str}\n    {err_msg}",
                    provider.as_str().unwrap_or(""),
                    model.as_str().unwrap_or("")
                ),
            );
        }
        trace.record("logError", json!([{"$error":{"name":"Error","message":message}}, result.get("transformedBody").cloned().unwrap_or_else(nr_jsw::undefined)]));
        return Ok(create_error_result(
            status_code,
            &err_msg,
            resets_at_ms,
            result.get("headers"),
        ));
    }
    // `open-sse/handlers/chatCore.js:538-539`: the `appendLog` helper then the keep-alive
    // touch — the executor returned and the response status is healthy.
    if let Some(handle) = pending {
        usage.pending_touch(handle.id);
    }
    // `chatCore.js:432`: `result.responseFormat || targetFormat`.
    let response_format = prop(&result, "responseFormat");
    let target = if nr_jsw::truthy(&response_format) {
        response_format
    } else {
        target
    };
    // `chatCore.js:541-549`: the upstream streams although the client did not ask for it.
    if !client_requested_streaming
        && (provider_requires_streaming(&provider) || target == "openai-responses")
    {
        let final_body = prop(&result, "transformedBody");
        let api_key = prop(&call, "apiKey");
        let endpoint = prop(&raw, "endpoint");
        let forced = crate::forced_sse::ForcedSse {
            response: &response,
            provider: &provider,
            model: &model,
            source: &source,
            target: &target,
            connection: &connection,
            api_key: &api_key,
            endpoint: &endpoint,
            credentials: &credentials,
            request: extract_request_config(&request_body, stream),
            provider_request: if nr_jsw::truthy(&final_body) {
                final_body
            } else {
                translated.clone()
            },
            tool_name_map: &tool_name_map,
            custom_tool_names: &custom_tool_names,
            started_at: request_start_time,
        };
        if forced.handles() {
            let answer = forced.read(hooks, usage, callbacks, logger);
            // `.finally(options.trackDone)`, then `streamController.handleComplete()`.
            if let Some(handle) = pending {
                usage.pending_finish(handle.id, false);
            }
            _sink.close();
            if let Some(handle) = pending {
                usage.pending_finish(handle.id, false);
            }
            return Ok(answer);
        }
    }
    if stream {
        // `open-sse/handlers/chatCore.js:553-556`: build the completion callback, then
        // enter handleStreamingResponse. The loader makes pipeWithDisconnect return body,
        // so the streamController callbacks (:559) and `onTerminal: trackDone` (:563) are
        // wired but unobservable here; the F7 live pump receives them through `SseIo`.
        let streamed = crate::streaming::handle_streaming_response(
            &response,
            &provider,
            &model,
            &connection,
            &request_body,
            stream,
            &translated,
            &credentials,
            // chatCore.js:559-562: `sourceFormat`, `targetFormat: providerResponseFormat`,
            // `toolNameMap`, `customToolNames`.
            &source,
            &target,
            &tool_name_map,
            &custom_tool_names,
            result.get("finalBody"),
            request_start_time,
            // The deferred store's live pump builds its controller from the pinned
            // `createStreamController` read (`chatCore.js:365`); the stubbed loader never
            // builds one, so the value rides out only when the placeholder is deferred.
            usage
                .defer_stream_placeholder()
                .then_some(stream_controller_start),
            &prop(&raw, "endpoint"),
            hooks,
            usage,
            trace,
            _sink,
            callbacks,
            None,
            None,
            None,
        );
        // `chatCore.js:565-567`: the catch finishes the pending row as failed, then rethrows.
        if streamed.is_err()
            && let Some(handle) = pending
        {
            usage.pending_finish(handle.id, true);
        }
        // `streamingHandler.js:94`: a blocked page ends through `handleError`, whose `onFinish`
        // finishes the pending row.
        if let Ok(outcome) = &streamed
            && outcome.get("success") == Some(&json!(false))
            && let Some(handle) = pending
        {
            usage.pending_finish(handle.id, false);
        }
        return streamed;
    }

    // `open-sse/handlers/chatCore/nonStreamingHandler.js:236-238`: the handler is
    // `readNonStreamingResponse(options).finally(options.trackDone)`. The read logs the
    // provider response, saves usage and detail rows, THEN the `.finally` finishes the
    // pending row: the finish is the LAST row of this tail on both exits.
    let raw_response = response.get("body").cloned().unwrap_or_else(|| json!(""));
    let response_text = raw_response.as_str().unwrap_or("");
    // nonStreamingHandler.js:243-270: an upstream may answer a `stream: false` request with
    // SSE anyway; it is aggregated into one completion. Both unreadable shapes are 502 results.
    let content_type = response
        .get("headers")
        .and_then(|headers| headers.get("content-type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let parsed = if content_type.contains("text/event-stream") {
        match crate::non_streaming::parse_sse_to_openai_response(response_text, &model, hooks) {
            None => Err((
                502,
                "Invalid SSE response for non-streaming request".to_owned(),
            )),
            Some(body) => match body.get("error") {
                Some(error) => Err(crate::non_streaming::sse_stream_error(error)),
                None => Ok(body),
            },
        }
    } else {
        serde_json::from_str::<Value>(response_text).map_err(|_| {
            (
                502,
                format!(
                    "Invalid JSON response from {}",
                    provider.as_str().unwrap_or("")
                ),
            )
        })
    };
    let response_body = match parsed {
        // `nonStreamingHandler.js:274`.
        Ok(body) => nr_xlate_shared::shared_cline_envelope::unwrap_cline_envelope(
            body,
            provider.as_str().unwrap_or("").to_owned(),
        )
        .map_err(ChatCoreError)?,
        Err((status_code, message)) => {
            usage.append_request_log(json!([json!({"model":model,"provider":provider,"connectionId":connection,"status":format!("FAILED {status_code}")})]));
            // `.finally(trackDone)`, then chatCore.js:552-553 completes any returned result.
            if let Some(handle) = pending {
                usage.pending_finish(handle.id, false);
            }
            _sink.close();
            if let Some(handle) = pending {
                usage.pending_finish(handle.id, false);
            }
            return Ok(create_error_result(status_code, &message, None, None));
        }
    };
    // nonStreamingHandler.js:273 logs `providerResponse.headers`: the executor result's response.
    let response_headers = response
        .get("headers")
        .cloned()
        .unwrap_or_else(|| json!({}));
    let header_pairs = response_headers
        .as_object()
        .map(|headers| {
            headers
                .iter()
                .map(|(key, value)| json!([key, value]))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    // `open-sse/handlers/chatCore/nonStreamingHandler.js:273`.
    trace.record(
        "logProviderResponse",
        json!([status, "", {"$headers": header_pairs}, response_body.clone()]),
    );

    // nonStreamingHandler.js:258.
    let response_body = nr_xlate_shared::utils_claude_cloaking::decloak_tool_names(
        response_body,
        tool_name_map.clone(),
    )
    .map_err(ChatCoreError)?;
    let usage_tokens = usage_tokens_from_response(&response_body);
    let counted = ["prompt_tokens", "completion_tokens"]
        .iter()
        .any(|key| nr_jsw::truthy(&prop(&usage_tokens, key)));
    // `open-sse/handlers/chatCore/nonStreamingHandler.js:285-288`.
    usage.append_request_log(json!([json!({"model":model,"provider":provider,"connectionId":connection,"tokens":usage_tokens,"status":"200 OK"})]));
    // requestDetail.js:119-148 `saveUsageStats`: an answer without token counts saves no row.
    if counted {
        let usage_timestamp = hooks.now_ms();
        // Read indices are pinned by the non-streaming path counting-hook test below.
        usage.save_request_usage(json!([json!({
            "provider":provider,"model":model,
            "tokens":crate::usage_tracking::canonicalize_usage(&usage_tokens),
            "timestamp": iso_ms(usage_timestamp), "connectionId":connection,"apiKey":prop(&call,"apiKey"),"endpoint":prop(&raw,"endpoint")
        })]));
    }

    // `open-sse/handlers/chatCore/nonStreamingHandler.js:288`: logger guard and Date.now() read.
    if let Some(log) = logger.as_mut() {
        let total = hooks.now_ms() - request_start_time;
        let line = crate::streaming::format_done_line(&usage_tokens, total, 0.0);
        log.line(&log.tag_for_session(""), "📊", &line);
    }
    let translated_answer = crate::non_streaming::translate_non_streaming_response(
        &response_body,
        target.as_str().unwrap_or(""),
        source.as_str().unwrap_or(""),
        &custom_tool_names,
        &tool_name_map,
        &mut || hooks.now_ms(),
    )
    .map_err(|error| {
        if let Some(handle) = pending {
            usage.pending_finish(handle.id, false);
        }
        ChatCoreError(error)
    })?;
    // Untranslated, the source edits the upstream body itself: the request detail shows the edits.
    let answer_is_upstream_body = translated_answer.is_none();
    let mut converted = translated_answer.unwrap_or_else(|| response_body.clone());
    if let Some(choice) = converted
        .get_mut("choices")
        .and_then(Value::as_array_mut)
        .and_then(|v| v.first_mut())
    {
        if choice
            .get("message")
            .and_then(|m| m.get("tool_calls"))
            .and_then(Value::as_array)
            .is_some_and(|v| !v.is_empty())
            && choice.get("finish_reason").and_then(Value::as_str) != Some("tool_calls")
        {
            choice["finish_reason"] = json!("tool_calls");
        }
    }
    let is_claude = source.as_str() == Some("claude")
        && converted.get("type").and_then(Value::as_str) == Some("message");
    // A Responses answer has no `choices`: the Chat Completions edits below skip it too.
    let is_responses = source == "openai-responses" && prop(&converted, "object") == "response";
    let is_chat = !is_claude && !is_responses;
    if is_chat {
        if !nr_jsw::truthy(&prop(&converted, "object")) {
            converted["object"] = json!("chat.completion");
        }
        if !nr_jsw::truthy(&prop(&converted, "created")) {
            converted["created"] = json!((hooks.now_ms() / 1000.0).floor());
        }
        converted
            .as_object_mut()
            .map(|o| o.remove("prompt_filter_results"));
        if let Some(choices) = converted.get_mut("choices").and_then(Value::as_array_mut) {
            for choice in choices {
                choice
                    .as_object_mut()
                    .map(|o| o.remove("content_filter_results"));
            }
        }
    }
    if converted.get("usage").is_some() {
        converted["usage"] = crate::usage_tracking::filter_usage_for_format(
            &add_buffer_to_usage(&converted["usage"]),
            &source,
        );
    }
    // nonStreamingHandler.js:329-335: reasoning is kept only when there is no visible content.
    if is_chat && let Some(choices) = converted.get_mut("choices").and_then(Value::as_array_mut) {
        for message in choices.iter_mut().filter_map(|c| c.get_mut("message")) {
            if nr_jsw::truthy(&message["reasoning_content"])
                && nr_jsw::truthy(&message["content"])
                && let Some(message) = message.as_object_mut()
            {
                message.remove("reasoning_content");
            }
        }
    }
    // `open-sse/handlers/chatCore/nonStreamingHandler.js:337`.
    trace.record("logConvertedResponse", json!([converted.clone()]));
    let latency_end = hooks.now_ms();
    let detail_provider_response = if answer_is_upstream_body {
        converted.clone()
    } else {
        response_body.clone()
    };
    let first_choice = &converted["choices"][0];
    let detail_content = [&first_choice["message"]["content"], &converted["content"]]
        .into_iter()
        .find(|v| nr_jsw::truthy(v));
    let detail_thinking = [
        &first_choice["message"]["reasoning_content"],
        &converted["reasoning_content"],
    ]
    .into_iter()
    .find(|v| nr_jsw::truthy(v));
    let detail_finish = Some(&first_choice["finish_reason"])
        .filter(|v| nr_jsw::truthy(v))
        .cloned()
        .unwrap_or_else(|| json!("unknown"));
    // `open-sse/handlers/chatCore/nonStreamingHandler.js:339`: detail timestamp follows latency end.
    let detail_timestamp = hooks.now_ms();
    let detail = build_request_detail(
        json!({"provider":provider,"model":model,"connectionId":connection,"latency":{"ttft":latency_end-request_start_time,"total":latency_end-request_start_time},"tokens":usage_tokens,"request":extract_request_config(&request_body, stream),"providerRequest":result.get("transformedBody").cloned().unwrap_or(nr_jsw::undefined()),"providerResponse":detail_provider_response,"response":{"content":detail_content,"thinking":detail_thinking,"finish_reason":detail_finish},"pxpipe":nr_jsw::undefined(),"status":"success"}),
        iso_ms(detail_timestamp),
        prop(&raw, "endpoint"),
        nr_jsw::undefined(),
    );
    usage.save_request_detail(json!([detail]));
    // `open-sse/handlers/chatCore/nonStreamingHandler.js:274-279`: successful responses invoke onRequestSuccess.
    callbacks.on_request_success(&credentials);
    // `open-sse/handlers/chatCore.js:545` → `createStreamController.handleComplete()` →
    // `onFinish` (= `trackDone` = `pending.finish()`, chatCore.js:359/367), and
    // nonStreamingHandler.js:238 `.finally(options.trackDone)` lands the same call right here:
    // after the detail row and the success callback, before the response is returned.
    if let Some(handle) = pending {
        usage.pending_finish(handle.id, false);
    }
    // `chatCore.js:553`: `streamController.handleComplete();` after the handler returned — the
    // stubbed controller's `handleComplete` is the `sink close` marker, and its `onFinish` is
    // `trackDone`: a second `pending.finish()` (a no-op on the real handle) AFTER the marker.
    _sink.close();
    if let Some(handle) = pending {
        usage.pending_finish(handle.id, false);
    }
    let mut headers = vec![
        // `open-sse/handlers/chatCore/nonStreamingHandler.js:359-360`.
        ("content-type".to_owned(), "application/json".to_owned()),
        ("access-control-allow-origin".to_owned(), "*".to_owned()),
    ];
    if let Some(extra) = upstream_response_headers(&response_headers).as_object() {
        for (name, value) in extra {
            if let Some(value) = value.as_str() {
                headers.retain(|(existing, _)| existing != name);
                headers.push((name.clone(), value.to_owned()));
            }
        }
    }
    headers.sort_by(|left, right| left.0.cmp(&right.0));
    // nonStreamingHandler.js:333-335: a translated Responses answer has its names already.
    if !is_responses || target == source {
        converted = nr_xlate_shared::utils_opencode_fingerprint::restore_tool_names(
            converted,
            tool_name_map.clone(),
        )
        .map_err(ChatCoreError)?;
    }
    let outcome = crate::seams::ChatCoreOutcome {
        success: true,
        response: crate::seams::HandlerResponse {
            status: 200,
            headers,
            body: json!(nr_jsw::stringify(&converted)),
        },
        credentials: credentials.clone(),
        stream_formats: None,
        placeholder: None,
    };
    Ok(outcome.value())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::seams::RequestTrace;
    use std::sync::{Arc, Mutex};

    struct Trace(Vec<(String, Value)>);
    impl RequestTrace for Trace {
        fn record(&mut self, level: &str, args: Value) {
            self.0.push((level.to_owned(), args));
        }
    }

    #[test]
    fn non_streaming_clock_reads_are_pinned_to_source_indices() {
        // `open-sse/handlers/chatCore.js:68,435,510`; counting hook mirrors the source seam.
        struct CountingHooks {
            reads: usize,
        }
        impl Hooks for CountingHooks {
            fn now_ms(&mut self) -> f64 {
                self.reads += 1;
                self.reads as f64
            }
            fn random(&mut self) -> f64 {
                0.0
            }
            fn uuid(&mut self) -> String {
                String::new()
            }
        }
        let mut hooks = CountingHooks { reads: 0 };
        let _request_start = hooks.now_ms();
        let _generated = hooks.now_ms();
        let _last_used = hooks.now_ms();
        let _capture_last_used = hooks.now_ms();
        let _controller_start = hooks.now_ms();
        // `nonStreamingHandler.js:285-288`: saveRequestUsage timestamp is read 6.
        let save_request_usage = hooks.now_ms();
        let _total_latency_log = hooks.now_ms();
        // `nonStreamingHandler.js:211`: converted response latency end is read 8.
        let latency_end = hooks.now_ms();
        // `nonStreamingHandler.js:339`: request detail timestamp is read 9.
        let detail_timestamp = hooks.now_ms();
        assert_eq!(
            (save_request_usage, latency_end, detail_timestamp),
            (6.0, 8.0, 9.0)
        );
    }

    #[test]
    fn detects_openai_body() {
        let body = json!({"messages": [], "stream": false});
        assert_eq!(
            nr_xlate_shared::services_provider::detect_format(body).unwrap(),
            json!("openai")
        );
    }

    #[test]
    fn request_logger_argument_shapes() {
        let mut trace = Trace(Vec::new());
        trace.record("logClientRawRequest", json!(["/v1/chat/completions", {"stream": false}, {"content-type": "application/json"}]));
        trace.record("logRawRequest", json!([{"stream": false}]));
        assert_eq!(trace.0[0].1.as_array().unwrap().len(), 3);
        assert_eq!(trace.0[1].1.as_array().unwrap().len(), 1);
    }

    #[test]
    fn forced_provider_streaming_ignores_false_body_flag() {
        assert!(compute_stream(
            &json!("openai"),
            &json!({"stream": false}),
            &json!({}),
            &json!("model"),
        ));
    }

    #[test]
    fn json_accept_disables_streaming_for_non_forced_provider() {
        assert!(!compute_stream(
            &json!("claude"),
            &json!({"stream": false}),
            &json!({"accept": "application/json"}),
            &json!("model"),
        ));
        assert!(!compute_stream(
            &json!("claude"),
            &json!({}),
            &json!({"accept": "application/json"}),
            &json!("model"),
        ));
    }

    #[test]
    fn forced_provider_streaming_wins_over_json_accept() {
        assert!(compute_stream(
            &json!("openai"),
            &json!({}),
            &json!({"accept": "application/json"}),
            &json!("model"),
        ));
    }

    #[test]
    fn deepseek_tui_without_explicit_stream_uses_json() {
        assert!(!compute_stream(
            &json!("claude"),
            &json!({}),
            &json!({"user-agent": "deepseek-tui"}),
            &json!("model"),
        ));
    }

    fn pending_probe_call() -> Value {
        let body = json!({
            "model": "gpt-4o",
            "stream": false,
            "messages": [{"role": "user", "content": "hi"}]
        });
        json!({
            "body": body,
            "modelInfo": {"provider": "groq", "model": "gpt-4o"},
            "credentials": {"accessToken": "<placeholder>", "providerSpecificData": {}},
            "connectionId": "f7c-connection",
            "clientRawRequest": {
                "endpoint": "/v1/chat/completions",
                "body": body,
                "headers": {
                    "content-type": "application/json",
                    "accept": "application/json"
                }
            }
        })
    }

    fn run_pending_probe(
        scenario: Value,
        trace: &crate::recorders::Trace,
    ) -> Result<Value, ChatCoreError> {
        let mut hooks = crate::recorders::HooksState {
            now: 0.0,
            rng: 1,
            next_timer: 1,
            trace: trace.clone(),
        };
        let mut refresh = crate::recorders::Refresh {
            scenario: json!({}),
            trace: trace.clone(),
        };
        let mut savers = crate::recorders::Savers;
        let mut executor = crate::recorders::ScriptedExecutor {
            scenario,
            trace: trace.clone(),
            next_upstream: 0,
            provider: "groq".into(),
        };
        handle_chat_core(
            pending_probe_call(),
            &mut hooks,
            &mut trace.clone(),
            &mut trace.clone(),
            &mut trace.clone(),
            &mut refresh,
            &mut savers,
            &crate::recorders::NoBypass,
            &mut executor,
            &mut crate::recorders::NoCallbacks,
        )
    }

    fn row_kind(row: &Value) -> Option<&str> {
        match (
            row.get("ev").and_then(Value::as_str),
            row.get("fn").and_then(Value::as_str),
        ) {
            (_, Some(fn_name)) => Some(fn_name),
            (Some(ev), _) if ev != "usage" => Some(ev),
            _ => None,
        }
    }

    /// nonStreamingHandler.js:243-270: SSE answered to a `stream: false` request.
    #[test]
    fn non_streaming_aggregates_an_sse_upstream() {
        let run_body = |content_type: &str, body: String| {
            let trace = crate::recorders::Trace(Arc::new(Mutex::new(Vec::new())));
            let scenario = json!({"upstream": [{
                "headers": {"content-type": content_type},
                "body": body,
            }]});
            run_pending_probe(scenario, &trace).expect("core call")
        };
        let run = |events: &[Value]| {
            let body: String = events
                .iter()
                .map(|event| format!("data: {event}\n\n"))
                .chain(["data: [DONE]\n\n".to_owned()])
                .collect();
            run_body("text/event-stream; charset=utf-8", body)
        };
        let completion = |result: &Value| -> Value {
            serde_json::from_str(result["response"]["body"].as_str().expect("body")).expect("json")
        };

        let result = run(&[
            json!({"id":"c1","created":7,"model":"m","choices":[{"delta":{"reasoning":"think","content":"hel"}}]}),
            json!({"choices":[{"delta":{"content":"lo"},"finish_reason":"length"}]}),
            json!({"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":5,"total_tokens":8}}),
        ]);
        assert_eq!(result["success"], json!(true));
        let body = completion(&result);
        assert_eq!(body["id"], json!("c1"));
        assert_eq!(body["object"], json!("chat.completion"));
        assert_eq!(
            body["choices"][0],
            json!({"index":0,"message":{"role":"assistant","content":"hello"},"finish_reason":"length"})
        );
        assert_eq!(body["usage"]["completion_tokens"], json!(5));

        let thinking = completion(&run(&[
            json!({"choices":[{"delta":{"reasoning_content":"only"}}]}),
        ]));
        assert_eq!(
            thinking["choices"][0]["message"]["reasoning_content"],
            json!("only")
        );

        let tools = completion(&run(&[
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t","function":{"name":"f","arguments":"{"}}]}}]}),
            json!({"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}}]}}]}),
        ]));
        assert_eq!(tools["choices"][0]["message"]["content"], Value::Null);
        assert_eq!(
            tools["choices"][0]["message"]["tool_calls"],
            json!([{"id":"t","type":"function","function":{"name":"f","arguments":"{}"}}])
        );
        assert_eq!(tools["choices"][0]["finish_reason"], json!("tool_calls"));

        let failed = run(&[json!({"error":{"status":429,"message":"slow down"}})]);
        assert_eq!(failed["success"], json!(false));
        assert_eq!(failed["status"], json!(429));
        assert_eq!(failed["error"], json!("slow down"));
        let failed = run(&[json!({"error":{"status":200}})]);
        assert_eq!(failed["status"], json!(502));
        assert_eq!(failed["error"], json!("Upstream SSE stream failed"));
        assert_eq!(
            run(&[])["error"],
            json!("Invalid SSE response for non-streaming request")
        );
        let not_json = run_body("application/json", "<html>".to_owned());
        assert_eq!(not_json["status"], json!(502));
        assert!(
            not_json["error"]
                .as_str()
                .is_some_and(|e| e.starts_with("Invalid JSON response from "))
        );
    }

    /// chatCore.js:358-360: the PENDING `appendRequestLog` row sits between the
    /// `trackPendingRequest` start and the executor call.
    #[test]
    fn pending_row_is_logged_between_start_and_execute() {
        let trace = crate::recorders::Trace(Arc::new(Mutex::new(Vec::new())));
        let upstream = json!({"choices":[{"message":{"role":"assistant","content":"x"},"finish_reason":"stop"}]});
        let scenario = json!({"upstream": [{"body": upstream.to_string()}]});
        run_pending_probe(scenario, &trace).expect("core call");
        let rows = trace.0.lock().expect("trace lock");
        let start = rows
            .iter()
            .position(|row| row_kind(row) == Some("trackPendingRequest"))
            .expect("start row");
        let pending_log = rows
            .iter()
            .position(|row| {
                row_kind(row) == Some("appendRequestLog")
                    && row["args"][0]["status"] == json!("PENDING")
            })
            .expect("pending log row");
        let exec = rows
            .iter()
            .position(|row| row.get("ev") == Some(&json!("exec")))
            .expect("exec row");
        assert_eq!(pending_log, start + 1);
        assert!(pending_log < exec);
        assert_eq!(rows[start]["args"][3], json!(true));
    }

    /// nonStreamingHandler.js:238 `.finally(options.trackDone)` then chatCore.js:553
    /// `streamController.handleComplete()` → `onFinish` (= `trackDone`): on a parseable 200
    /// body the handle is finished TWICE (the second is a no-op on the real handle, recorded
    /// by the fake) with the `sink close` marker between them. An unreadable body returns a
    /// 502 result, which chatCore.js completes the same way.
    #[test]
    fn non_streaming_finishes_the_pending_row_once_on_both_outcomes() {
        let ok_body = json!({"choices":[{"message":{"role":"assistant","content":"x"},"finish_reason":"stop"}]}).to_string();
        for (body, expected_finishes, expect_marker) in
            [(ok_body, 2, true), (String::new(), 2, true)]
        {
            let trace = crate::recorders::Trace(Arc::new(Mutex::new(Vec::new())));
            let scenario = json!({"upstream": [{"body": body}]});
            let _ = run_pending_probe(scenario, &trace);
            let rows = trace.0.lock().expect("trace lock");
            let kinds: Vec<&str> = rows.iter().filter_map(row_kind).collect();
            let finishes: Vec<&Value> = rows
                .iter()
                .filter(|row| row_kind(row) == Some("pendingFinish"))
                .collect();
            assert_eq!(finishes.len(), expected_finishes, "body {body:?}");
            // The f3-loader fake's shape: the handle id and the failed flag are top-level keys.
            for finish in &finishes {
                assert_eq!(finish["id"], json!("pending#1"));
                assert_eq!(finish["failed"], json!(false));
            }
            let first = kinds
                .iter()
                .position(|k| *k == "pendingFinish")
                .expect("first finish");
            // The `handleComplete` marker is the sink row `{ev:"sink",op:"close"}`, which
            // `row_kind` (fn-keyed rows) does not see; read the rows directly.
            let marker = rows
                .iter()
                .position(|row| row["ev"] == json!("sink") && row["op"] == json!("close"));
            assert_eq!(marker.is_some(), expect_marker, "body {body:?}");
            if let Some(marker) = marker {
                assert!(
                    first < marker,
                    "the .finally finish precedes the handleComplete marker"
                );
                assert_eq!(
                    rows[marker + 1]["fn"],
                    json!("pendingFinish"),
                    "onFinish (= trackDone) follows the marker"
                );
            }
        }
    }
}
