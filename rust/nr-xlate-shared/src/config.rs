//! Faithful ports of the pure configuration helpers.
#![forbid(unsafe_code)]
mod jsv;
mod pinned;
mod thinking;
mod tts;
use serde_json::{Map, Value, json};

fn contains_tag_text(s: &str) -> bool {
    s.contains("<thinking_mode>")
        && (s.contains("<thinking_mode>enabled</thinking_mode>")
            || s.contains("<thinking_mode>interleaved</thinking_mode>"))
}
fn thinking_tag(v: &Value) -> bool {
    let Some(body) = v.as_object() else {
        return false;
    };
    if let Some(messages) = body.get("messages").and_then(Value::as_array) {
        for msg in messages {
            let Some(msg) = msg.as_object() else {
                continue;
            };
            let role = msg.get("role").and_then(s);
            if role != Some("system") && role != Some("user") {
                continue;
            }
            if let Some(text) = msg.get("content").and_then(s) {
                if contains_tag_text(text) {
                    return true;
                }
            } else if let Some(parts) = msg.get("content").and_then(Value::as_array) {
                let found = parts
                    .iter()
                    .any(|p| p.get("text").and_then(s).is_some_and(contains_tag_text));
                if found {
                    return true;
                }
            }
        }
    }
    body.get("system")
        .and_then(s)
        .is_some_and(contains_tag_text)
}

fn s(v: &Value) -> Option<&str> {
    v.as_str()
}
fn obj(v: &Value) -> Option<&Map<String, Value>> {
    v.as_object()
}
fn js_string(v: &Value) -> String {
    crate::config::jsv::js_to_string(v)
}
fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        "windows" => "win32",
        "solaris" | "illumos" => "sunos",
        x => x,
    }
}
fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        "x86" => "ia32",
        "powerpc" => "ppc",
        "powerpc64" => "ppc64",
        x => x,
    }
}
fn gemini_cli_arch() -> &'static str {
    if node_arch() == "ia32" {
        "x86"
    } else {
        node_arch()
    }
}
// open-sse/config/appConstants.js:15
const GEMINI_CLI_VERSION: &str = "0.34.0";
// src/mitm/antigravityIdeVersion.js:15-24
const ANTIGRAVITY_IDE_VERSION: &str = "2.33.0";
const ANTIGRAVITY_UA_HUB_PREFIX: &str = "antigravity/hub/";
const ANTIGRAVITY_UA_PLATFORM_SUFFIX: &str = "darwin/arm64";
const DEFAULT_PROFILE_BUILDER: &str =
    "arn:aws:codewhisperer:us-east-1:638616132270:profile/AAAACCCCXXXX";
const DEFAULT_PROFILE_SOCIAL: &str =
    "arn:aws:codewhisperer:us-east-1:699475941385:profile/EHGA3GRVQMUK";
const KIRO_AGENTIC_SUFFIX: &str = "-agentic";
const KIRO_THINKING_SUFFIX: &str = "-thinking";

pub fn gemini_cli_user_agent(model: Option<String>) -> Result<Value, String> {
    Ok(json!(format!(
        "GeminiCLI/{}/{} ({}; {}; terminal)",
        GEMINI_CLI_VERSION,
        model
            .as_deref()
            .filter(|x| !x.is_empty())
            .unwrap_or("unknown"),
        node_platform(),
        gemini_cli_arch()
    )))
}
pub fn get_platform_enum() -> Result<Value, String> {
    let n = match (node_platform(), node_arch()) {
        ("darwin", "arm64") => 2,
        ("darwin", _) => 1,
        ("linux", "arm64") => 4,
        ("linux", _) => 3,
        ("win32", _) => 5,
        _ => 0,
    };
    Ok(json!(n))
}
pub fn get_platform_user_agent() -> Result<Value, String> {
    Ok(json!(format!(
        "{}{} {}",
        ANTIGRAVITY_UA_HUB_PREFIX, ANTIGRAVITY_IDE_VERSION, ANTIGRAVITY_UA_PLATFORM_SUFFIX
    )))
}

pub fn build_kimi_headers(device_id: Value) -> Result<Value, String> {
    let os = node_platform();
    let a = node_arch();
    let dm = match os {
        "darwin" => format!("macOS {a}"),
        "win32" => format!("Windows {a}"),
        "linux" => format!("Linux {a}"),
        _ => format!("{os} {a}"),
    };
    let id = s(&device_id)
        .map(jsv::js_trim)
        .filter(|x| !x.is_empty())
        .map(|x| x.to_string())
        .unwrap_or_else(|| format!("kimi-{}", crate::js::number_to_string(pinned::now_ms())));
    Ok(
        json!({"X-Msh-Platform":"9router","X-Msh-Version":nr_jsw::env::app_version(),"X-Msh-Device-Name":hostname::get().ok().and_then(|x| x.into_string().ok()).filter(|x| !x.is_empty()).unwrap_or_else(|| "unknown".into()),"X-Msh-Device-Model":dm,"X-Msh-Device-Id":id}),
    )
}
pub fn resolve_input_type(p: Vec<String>, v: Value) -> Result<Option<String>, String> {
    if !p.iter().any(|x| x == "input_type") {
        return Ok(None);
    };
    let x = s(&v).unwrap_or("").trim().to_ascii_lowercase();
    Ok(Some(if x == "query" || x == "passage" {
        x
    } else {
        "query".into()
    }))
}
pub fn supports_grok_cli_reasoning_effort(v: Value) -> Result<Value, String> {
    let x = if js_truthy(&v) {
        js_string(&v)
    } else {
        String::new()
    };
    Ok(json!(
        x.starts_with("grok-4.5") && (x.len() == 8 || x.as_bytes().get(8) == Some(&b'-'))
    ))
}
pub fn resolve_default_profile_arn(v: Value) -> Result<Value, String> {
    Ok(json!(
        if s(&v) == Some("google") || s(&v) == Some("github") {
            DEFAULT_PROFILE_SOCIAL
        } else {
            DEFAULT_PROFILE_BUILDER
        }
    ))
}
fn lower(v: &str) -> String {
    v.to_lowercase()
}
pub fn normalize_kiro_upstream_model_id(model: Value) -> Result<Value, String> {
    let Some(model) = s(&model) else {
        return Ok(model);
    };
    if model.is_empty() {
        return Ok(Value::String(model.to_string()));
    };
    let x = lower(model);
    let x = regex::Regex::new(r"-\d{8}$")
        .map(|r| r.replace(&x, "").into_owned())
        .unwrap_or(x);
    let r = if x.contains("sonnet") {
        if x.contains("5.5") || x.contains("5-5") {
            "claude-sonnet-5.5"
        } else if x.contains("4.6") || x.contains("4-6") {
            "claude-sonnet-4.6"
        } else if x.contains("sonnet-5") || x.contains("sonnet.5") {
            "claude-sonnet-5"
        } else if x.contains("4.5") || x.contains("4-5") {
            "claude-sonnet-4.5"
        } else if x.contains("sonnet-4") || x.contains("sonnet.4") {
            "claude-sonnet-4"
        } else {
            "claude-sonnet-4.5"
        }
    } else if x.contains("fable") {
        "claude-fable-5"
    } else if x.contains("opus") {
        if x.contains("5.5") || x.contains("5-5") {
            "claude-opus-5.5"
        } else if x.contains("opus-5") || x.contains("opus.5") || x.contains("opus 5") {
            "claude-opus-5"
        } else if x.contains("4.8") || x.contains("4-8") {
            "claude-opus-4.8"
        } else if x.contains("4.7") || x.contains("4-7") {
            "claude-opus-4.7"
        } else if x.contains("4.5") || x.contains("4-5") {
            "claude-opus-4.5"
        } else {
            "claude-opus-4.6"
        }
    } else if x.contains("haiku") {
        if x.contains("5.5") || x.contains("5-5") {
            "claude-haiku-5.5"
        } else {
            "claude-haiku-4.5"
        }
    } else if x == "auto" {
        "auto"
    } else if x.contains("deepseek") {
        "deepseek-3.2"
    } else if x.contains("glm") {
        "glm-5"
    } else if x.contains("minimax") {
        if x.contains("2.5") || x.contains("2-5") {
            "minimax-m2.5"
        } else {
            "minimax-m2.1"
        }
    } else if x.contains("qwen") {
        "qwen3-coder-next"
    } else if x.contains("kimi") {
        "kimi-k3"
    } else if x.contains("gpt") {
        if x.contains("terra") {
            "gpt-5.6-terra"
        } else if x.contains("luna") {
            "gpt-5.6-luna"
        } else if x.contains("sol") || x.contains("5.6") || x.contains("5-6") {
            "gpt-5.6-sol"
        } else {
            return Ok(Value::String(model.to_string()));
        }
    } else {
        return Ok(Value::String(model.to_string()));
    };
    Ok(Value::String(r.into()))
}
fn effort(v: &Value) -> Option<String> {
    let b = obj(v)?;
    let x = b
        .get("output_config")
        .and_then(obj)
        .and_then(|x| x.get("effort"))
        .filter(|x| !x.is_null() && !crate::js::is_undefined(x))
        .or_else(|| {
            b.get("reasoning_effort")
                .filter(|x| !x.is_null() && !crate::js::is_undefined(x))
        })
        .or_else(|| {
            b.get("reasoning")
                .and_then(obj)
                .and_then(|x| x.get("effort"))
                .filter(|x| !x.is_null() && !crate::js::is_undefined(x))
        });
    Some(s(x?)?.to_lowercase())
}
fn parse_suffix(v: &Value) -> (Value, Value) {
    thinking::parse_suffix(v)
}
fn extract_thinking(v: &Value) -> Value {
    thinking::extract_thinking(v)
}
fn budget(e: &str) -> Option<f64> {
    thinking::effort_to_budget(e)
}
fn claude_version(m: &str) -> Option<(i64, Option<i64>)> {
    if !m.is_ascii() {
        return None;
    }
    let x = m.to_lowercase().replace('-', ".");
    let re = regex::Regex::new(r"(?:^|[/.])claude(?:[/.][a-z]+)*[/.](\d+)(?:[/.](\d+))?(?:[/.]|$)")
        .ok()?;
    let c = re.captures(&x)?;
    Some((
        c.get(1)?.as_str().parse().ok()?,
        c.get(2).and_then(|x| x.as_str().parse().ok()),
    ))
}
fn effort_path(v: &Value) -> Option<&'static str> {
    let Value::String(model) = v else {
        return None;
    };
    let x = model.to_lowercase().replace('-', ".");
    let re = regex::Regex::new(r"(?:^|[/.])gpt[/.]5[/.]6(?:[/.]|$)").ok()?;
    if re.is_match(&x) {
        return Some("reasoning");
    }
    if !x.contains("claude") {
        return None;
    }
    let (a, b) = claude_version(model)?;
    let date = b.is_some_and(|n| n >= 1000);
    if a < 4 || (a == 4 && (b.is_none() || b == Some(4) || b == Some(5) || date)) {
        None
    } else {
        Some("output_config")
    }
}
fn thinking_effort(v: &Value, model: &Value) -> Option<String> {
    let e = effort(v)?;
    if ["none", "off", "disabled"].contains(&e.as_str()) {
        return None;
    }
    if e == "xhigh" {
        let Some((a, b)) = claude_version(&js_string(model)) else {
            return Some("high".into());
        };
        return Some(if a == 4 && b.is_some_and(|n| n <= 6) {
            "high".into()
        } else {
            "xhigh".into()
        });
    }
    if ["low", "medium", "high", "max"].contains(&e.as_str()) {
        Some(e)
    } else {
        None
    }
}
pub fn resolve_kiro_model_intent(v: Value) -> Result<Value, String> {
    let (m, o) = parse_suffix(&v);
    if s(&m).is_none() {
        let mut out = Map::new();
        out.insert("model".into(), m.clone());
        out.insert("upstream".into(), m);
        out.insert("agentic".into(), json!(false));
        out.insert("thinking".into(), json!(false));
        out.insert("thinkingOverride".into(), o);
        return Ok(Value::Object(out));
    }
    let resolved = resolve_kiro_model(js_string(&m))?;
    let ro = resolved.as_object();
    let mut out = Map::new();
    out.insert("model".into(), m);
    out.insert(
        "upstream".into(),
        ro.and_then(|x| x.get("upstream"))
            .cloned()
            .unwrap_or(Value::Null),
    );
    out.insert(
        "agentic".into(),
        ro.and_then(|x| x.get("agentic"))
            .cloned()
            .unwrap_or(json!(false)),
    );
    out.insert(
        "thinking".into(),
        ro.and_then(|x| x.get("thinking"))
            .cloned()
            .unwrap_or(json!(false)),
    );
    out.insert("thinkingOverride".into(), o);
    Ok(Value::Object(out))
}
fn js_truthy(v: &Value) -> bool {
    !v.is_null()
        && !crate::js::is_undefined(v)
        && match v {
            Value::Bool(x) => *x,
            Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0 && !x.is_nan()),
            Value::String(x) => !x.is_empty(),
            _ => true,
        }
}
fn spread_object(v: &Value) -> Map<String, Value> {
    match v {
        Value::Object(x) => x.clone(),
        Value::Array(x) => x
            .iter()
            .enumerate()
            .map(|(i, v)| (i.to_string(), v.clone()))
            .collect(),
        Value::String(x) => crate::utf16::units(x)
            .into_iter()
            .enumerate()
            .map(|(i, unit)| (i.to_string(), crate::js::utf16_string(&[unit])))
            .collect(),
        _ => Map::new(),
    }
}
pub fn apply_kiro_thinking_override(body: Value, o: Value) -> Result<Value, String> {
    if !js_truthy(&o) {
        return Ok(body);
    };
    let mut b = spread_object(&body);
    let mode = o.get("mode").cloned().unwrap_or_else(crate::js::undefined);
    if mode == "budget" {
        b.shift_remove("output_config");
        b.shift_remove("reasoning_effort");
        b.shift_remove("reasoning");
        b.insert(
            "thinking".into(),
            json!({"type":"enabled","budget_tokens":o.get("budget").cloned().unwrap_or_else(crate::js::undefined)}),
        );
    } else {
        if body.is_null() || crate::js::is_undefined(&body) {
            return Err(
                "TypeError: Cannot read properties of null (reading 'output_config')".into(),
            );
        }
        let mut oc = match body.get("output_config") {
            Some(Value::Object(x)) => x.clone(),
            Some(Value::String(x)) => spread_object(&Value::String(x.clone())),
            Some(Value::Array(x)) => spread_object(&Value::Array(x.clone())),
            _ => Map::new(),
        };
        oc.insert(
            "effort".into(),
            if mode == "level" {
                o.get("level").cloned().unwrap_or_else(crate::js::undefined)
            } else {
                mode
            },
        );
        if let Some(existing) = b.get_mut("output_config") {
            *existing = Value::Object(oc);
        } else {
            b.insert("output_config".into(), Value::Object(oc));
        }
    }
    Ok(Value::Object(b))
}
pub fn resolve_kiro_thinking_budget(
    body: Value,
    headers: Option<Value>,
    model: Option<String>,
) -> Result<Option<f64>, String> {
    let c = extract_thinking(&body);
    if !c.is_null() {
        match c.get("mode").and_then(s) {
            Some("none") => return Ok(None),
            Some("budget") => return Ok(c.get("budget").and_then(Value::as_f64)),
            Some("level") if c.get("level").and_then(s) == Some("disabled") => return Ok(None),
            Some("level") => {
                return Ok(c.get("level").and_then(s).and_then(budget).or(Some(16000.)));
            }
            _ => return Ok(Some(16000.)),
        }
    }
    if headers
        .as_ref()
        .and_then(obj)
        .and_then(|h| {
            h.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("anthropic-beta"))
        })
        .and_then(|(_, v)| s(v))
        .is_some_and(|x| x.to_ascii_lowercase().contains("interleaved-thinking"))
    {
        return Ok(Some(16000.));
    }
    if thinking_tag(&body) {
        return Ok(Some(16000.));
    }
    if model.is_some_and(|m| {
        let x = m.to_ascii_lowercase();
        x.contains("thinking") || x.contains("-reason")
    }) {
        return Ok(Some(16000.));
    }
    Ok(None)
}
pub fn extract_kiro_effort_level(body: Value, model: Value) -> Result<Value, String> {
    Ok(thinking_effort(&body, &model)
        .map(|x| Value::String(x.to_string()))
        .unwrap_or(Value::Null))
}
/// `extractKiroGptEffortLevel` (kiroConstants.js:274): `max` maps to `xhigh`, and only
/// low/medium/high/xhigh are GPT wire values (`usesKiroNativeGptEffort` reads this one, not the
/// generic effort, so `auto`/`minimal` keep the legacy thinking prompt).
fn gpt_effort(body: &Value) -> Option<String> {
    effort(body).and_then(|x| {
        if x == "max" {
            Some("xhigh".into())
        } else if ["low", "medium", "high", "xhigh"].contains(&x.as_str()) {
            Some(x)
        } else {
            None
        }
    })
}
/// `clampKiroThinkingBudget` (kiroConstants.js:445): `Number(budget) || 16000` in 1..=32000.
fn clamp_kiro_budget(budget: Option<f64>) -> Value {
    let wanted = budget.filter(|b| !b.is_nan() && *b != 0.).unwrap_or(16000.);
    let clamped = wanted.clamp(1., 32000.);
    if clamped.fract() == 0. {
        json!(clamped as i64)
    } else {
        json!(clamped)
    }
}
pub fn build_kiro_additional_model_request_fields(
    body: Value,
    path: Option<String>,
    model: Value,
) -> Result<Value, String> {
    let p = path.unwrap_or("output_config".into());
    let e = if p == "reasoning" {
        gpt_effort(&body)
    } else {
        thinking_effort(&body, &model)
    };
    let Some(e) = e else {
        return Ok(crate::js::undefined());
    };
    if p == "reasoning" {
        return Ok(json!({"reasoning":{"effort":e}}));
    }
    // kiroConstants.js:300-314: an explicit Kiro tier wins over an injected OpenAI effort
    // field, for which Kiro streams reasoning only with an enabled budget.
    let explicit_tier = obj(&body)
        .and_then(|b| b.get("output_config"))
        .and_then(obj)
        .and_then(|c| c.get("effort"))
        .is_some_and(|x| !x.is_null() && !crate::js::is_undefined(x));
    if explicit_tier {
        return Ok(
            json!({"thinking":{"type":"adaptive","display":"summarized"},"output_config":{"effort":e}}),
        );
    }
    let budget = clamp_kiro_budget(resolve_kiro_thinking_budget(body, None, None)?);
    Ok(json!({"thinking":{"type":"enabled","budget_tokens":budget}}))
}
pub fn resolve_kiro_effort_path(v: Value) -> Result<Value, String> {
    Ok(effort_path(&v)
        .map(|x| Value::String(x.to_string()))
        .unwrap_or(Value::Null))
}
pub fn supports_kiro_additional_model_request_fields(v: Value) -> Result<Value, String> {
    Ok(json!(effort_path(&v).is_some()))
}
pub fn uses_kiro_native_gpt_effort(body: Value, model: Value) -> Result<Value, String> {
    Ok(json!(
        effort_path(&model) == Some("reasoning") && gpt_effort(&body).is_some()
    ))
}
pub fn build_kiro_additional_model_request_fields_for_model(
    body: Value,
    model: Value,
) -> Result<Value, String> {
    let Some(p) = effort_path(&model) else {
        return Ok(crate::js::undefined());
    };
    build_kiro_additional_model_request_fields(body, Some(p.to_string()), model)
}
pub fn is_thinking_enabled(
    body: Value,
    headers: Option<Value>,
    model: Option<String>,
) -> Result<bool, String> {
    Ok(resolve_kiro_thinking_budget(body, headers, model)?.is_some())
}
pub fn is_agentic_model(m: String) -> Result<bool, String> {
    Ok(m.ends_with(KIRO_AGENTIC_SUFFIX))
}
pub fn strip_agentic_suffix(m: String) -> Result<String, String> {
    Ok(if m.ends_with(KIRO_AGENTIC_SUFFIX) {
        m[..m.len() - KIRO_AGENTIC_SUFFIX.len()].into()
    } else {
        m
    })
}
pub fn is_thinking_model(m: String) -> Result<bool, String> {
    Ok(m.ends_with(KIRO_THINKING_SUFFIX))
}
pub fn strip_thinking_suffix(m: String) -> Result<String, String> {
    Ok(if m.ends_with(KIRO_THINKING_SUFFIX) {
        m[..m.len() - KIRO_THINKING_SUFFIX.len()].into()
    } else {
        m
    })
}
pub fn resolve_kiro_model(m: String) -> Result<Value, String> {
    let a = m.ends_with("-agentic");
    let mut x = if a { m[..m.len() - 8].into() } else { m };
    let t = x.ends_with("-thinking");
    if t {
        x.truncate(x.len() - 9)
    };
    Ok(
        json!({"upstream":normalize_kiro_upstream_model_id(Value::String(x))?,"agentic":a,"thinking":t}),
    )
}
pub fn build_thinking_system_prefix(b: Option<f64>) -> Result<Value, String> {
    let n = b
        .filter(|x| *x != 0.0 && !x.is_nan())
        .unwrap_or(16000.)
        .clamp(1., 32000.);
    let ns = crate::js::number_to_string(n);
    Ok(Value::String(format!(
        "<thinking_mode>enabled</thinking_mode>\n<max_thinking_length>{ns}</max_thinking_length>"
    )))
}
pub fn get_model_info(_: Value) -> Result<Value, String> {
    Ok(json!({"type":["chat"],"contextWindow":200000}))
}
pub fn resolve_ollama_local_host(v: Value) -> Result<Value, String> {
    let raw = obj(&v)
        .and_then(|x| x.get("providerSpecificData"))
        .and_then(obj)
        .and_then(|x| x.get("baseUrl"));
    let Some(raw) = raw else {
        return Ok("http://localhost:11434".into());
    };
    if raw.is_null() {
        return Ok("http://localhost:11434".into());
    }
    let Some(raw) = raw.as_str() else {
        return Err(
            "TypeError: credentials?.providerSpecificData?.baseUrl?.trim is not a function".into(),
        );
    };
    let raw = thinking::js_trim(raw);
    if raw.is_empty() {
        return Ok("http://localhost:11434".into());
    }
    Ok(raw.strip_suffix('/').unwrap_or(&raw).into())
}
// runtimeConfig.js:35-40 envMs: `parseInt(raw, 10)`, finite and > 0, else the default.
fn env_ms(name: &str, default: f64) -> f64 {
    let Ok(raw) = std::env::var(name) else {
        return default;
    };
    if raw.is_empty() {
        return default;
    }
    jsv::js_parse_int(&raw)
        .filter(|n| n.is_finite() && *n > 0.0)
        .unwrap_or(default)
}
pub fn resolve_keep_alive_timeouts() -> Result<Value, String> {
    let timeout = env_ms("FETCH_KEEPALIVE_TIMEOUT_MS", 4000.0);
    Ok(json!({"keepAliveTimeout":timeout,"keepAliveMaxTimeout":timeout}))
}
pub fn resolve_retry_entry(v: Value) -> Result<Value, String> {
    let (a, d) = if v.is_null() {
        (json!(0), json!(2000))
    } else if v.is_number() {
        (v, json!(2000))
    } else if let Some(o) = obj(&v) {
        let a = o
            .get("attempts")
            .filter(|x| js_truthy(x))
            .cloned()
            .unwrap_or(json!(0));
        let d = o
            .get("delayMs")
            .filter(|x| !x.is_null() && !crate::js::is_undefined(x))
            .cloned()
            .unwrap_or(json!(2000));
        (a, d)
    } else {
        (json!(0), json!(2000))
    };
    Ok(json!({"attempts":a,"delayMs":d}))
}
pub fn get_tts_voices_for_model(provider: Value, model: Value) -> Result<Value, String> {
    Ok(tts::voices_for_model(&provider, &model))
}
pub fn build_tts_provider_models() -> Result<Value, String> {
    Ok(tts::provider_models())
}

#[cfg(test)]
mod defect_tests {
    use super::*;

    // node: parseSuffix('m(high)  ')
    #[test]
    fn d01_js_trim_and_suffix_whitespace() {
        assert_eq!(jsv::js_trim("\u{0085} x \u{00a0}"), "\u{0085} x");
        assert_eq!(thinking::parse_suffix(&json!("m(high)  ")).0, json!("m"));
    }

    // node: [Number('0x1F'), Number('Infinity'), Number(' 12 ')]
    #[test]
    fn d02_js_number_coercion() {
        assert_eq!(jsv::js_number(&json!("0x1F")), 31.0);
        assert!(jsv::js_number(&json!("Infinity")).is_infinite());
        assert_eq!(jsv::js_number(&json!([5])), 5.0);
    }

    // node: supportsGrokCliReasoningEffort(['grok-4.5'])
    #[test]
    fn d03_js_to_string_array_grok() {
        assert_eq!(
            supports_grok_cli_reasoning_effort(json!(["grok-4.5"])).unwrap(),
            json!(true)
        );
    }

    // node: applyKiroThinkingOverride({a:1,output_config:{x:2},z:3},{mode:'level',level:'high'})
    #[test]
    fn d04_js_delete_preserves_key_order() {
        let v = apply_kiro_thinking_override(
            json!({"a":1,"output_config":{"x":2},"z":3}),
            json!({"mode":"level","level":"high"}),
        )
        .unwrap();
        assert_eq!(
            v,
            json!({"a":1,"output_config":{"x":2,"effort":"high"},"z":3})
        );
    }

    // node: normalizeKiroUpstreamModelId('claude-sonnet-4-5-20250929')
    #[test]
    fn d05_normalize_snapshot_suffix() {
        assert_eq!(
            normalize_kiro_upstream_model_id(json!("claude-sonnet-4-5-20250929")).unwrap(),
            json!("claude-sonnet-4.5")
        );
    }

    // node: resolveKiroEffortPath('anthropic/claude-sonnet-4-6')
    #[test]
    fn d06_parse_claude_version_regex() {
        assert_eq!(
            resolve_kiro_effort_path(json!("anthropic/claude-sonnet-4-6")).unwrap(),
            json!("output_config")
        );
    }

    // node: extractKiroEffortLevel({reasoning_effort:'xhigh'},'unknown')
    #[test]
    fn d07_unknown_model_lacks_xhigh() {
        assert_eq!(
            extract_kiro_effort_level(json!({"reasoning_effort":"xhigh"}), json!("unknown"))
                .unwrap(),
            json!("high")
        );
    }

    // node: resolveKiroEffortPath('chatgpt-5-6'), resolveKiroEffortPath('gpt-5-60'), resolveKiroEffortPath('claude-4-6-20250514')
    #[test]
    fn d08_effort_path_exact_gpt_and_date_rules() {
        assert_eq!(
            resolve_kiro_effort_path(json!("chatgpt-5-6")).unwrap(),
            Value::Null
        );
        assert_eq!(
            resolve_kiro_effort_path(json!("gpt-5-60")).unwrap(),
            Value::Null
        );
        assert_eq!(
            resolve_kiro_effort_path(json!("claude-4-6-20250514")).unwrap(),
            json!("output_config")
        );
    }

    // node: extractKiroEffortLevel({output_config:{effort:null},reasoning_effort:'high'},'claude-4-7')
    #[test]
    fn d09_effort_nullish_fallback() {
        assert_eq!(
            extract_kiro_effort_level(
                json!({"output_config":{"effort":null},"reasoning_effort":"high"}),
                json!("claude-4-7")
            )
            .unwrap(),
            json!("high")
        );
    }

    // node: resolveKiroThinkingBudget({reasoning_effort:'none'}), resolveKiroThinkingBudget({reasoning_effort:'disabled'})
    #[test]
    fn d10_thinking_budget_none_and_disabled() {
        assert_eq!(
            resolve_kiro_thinking_budget(json!({"reasoning_effort":"none"}), None, None).unwrap(),
            None
        );
        assert_eq!(
            resolve_kiro_thinking_budget(json!({"reasoning_effort":"disabled"}), None, None)
                .unwrap(),
            None
        );
    }

    // node: applyKiroThinkingOverride(null,{mode:'budget',budget:5})
    #[test]
    fn d11_budget_override_null_body() {
        assert_eq!(
            apply_kiro_thinking_override(Value::Null, json!({"mode":"budget","budget":5})).unwrap(),
            json!({"thinking":{"type":"enabled","budget_tokens":5}})
        );
    }

    // node: resolveKiroModelIntent('claude-sonnet-4.5-agentic')
    #[test]
    fn d12_model_intent_reuses_resolver() {
        let v = resolve_kiro_model_intent(json!("claude-sonnet-4.5-agentic")).unwrap();
        assert_eq!(v.get("agentic"), Some(&json!(true)));
    }

    // node: buildThinkingSystemPrefix(-5)
    #[test]
    fn d13_thinking_prefix_clamp() {
        assert!(
            build_thinking_system_prefix(Some(-5.0))
                .unwrap()
                .as_str()
                .unwrap()
                .ends_with(">1</max_thinking_length>")
        );
    }

    // node: stripAgenticSuffix('x-agentic'), stripThinkingSuffix('x-thinking')
    #[test]
    fn d14_named_suffix_constants() {
        assert_eq!(strip_agentic_suffix("x-agentic".into()).unwrap(), "x");
        assert_eq!(strip_thinking_suffix("x-thinking".into()).unwrap(), "x");
    }

    // node: resolveDefaultProfileArn('google')
    #[test]
    fn d15_default_profile_named_entries() {
        assert_eq!(
            resolve_default_profile_arn(json!("google")).unwrap(),
            json!(DEFAULT_PROFILE_SOCIAL)
        );
    }

    // node: resolveOllamaLocalHost({providerSpecificData:{baseUrl:'   '}})
    #[test]
    fn d16_ollama_blank_uses_default() {
        assert_eq!(
            resolve_ollama_local_host(json!({"providerSpecificData":{"baseUrl":"   "}})).unwrap(),
            json!("http://localhost:11434")
        );
    }

    // node: resolveInputType(['input_type'],' PASSAGE ')
    #[test]
    fn d17_input_type_js_trim_lowercase() {
        assert_eq!(
            resolve_input_type(vec!["input_type".into()], json!(" PASSAGE ")).unwrap(),
            Some("passage".into())
        );
    }

    // node: geminiCLIUserAgent(null)
    #[test]
    fn d18_gemini_unknown_model() {
        assert!(
            gemini_cli_user_agent(None)
                .unwrap()
                .as_str()
                .unwrap()
                .contains("/unknown (")
        );
    }

    // node: getPlatformUserAgent()
    #[test]
    fn d19_antigravity_platform_suffix() {
        assert!(
            get_platform_user_agent()
                .unwrap()
                .as_str()
                .unwrap()
                .ends_with("darwin/arm64")
        );
    }
}
