// file.js:128 to 486
use std::sync::LazyLock;

use nr_jsw::props::{at, del, get, is_und, nullish, num, opt, set, truthy, und};
use nr_xlate_shared::concerns_thinking::{
    budget_to_level, effort_to_budget, effort_to_thinking_level,
};
use serde_json::{Map, Value, json};

use super::extract::extract_thinking;
use super::parse::{PERSISTENT, parse_suffix};

type Caps = Map<String, Value>;
type Levels = Option<Vec<String>>;

/// The registry artifact, embedded in `nr-catalog`. `None` only if the embedded text were not
/// the JSON it was generated from (the catalog's own tests load it).
static CATALOG: LazyLock<Option<nr_xlate_shared::catalog::Catalog>> =
    LazyLock::new(|| nr_xlate_shared::catalog::Catalog::load().ok());

/// `FORMAT_TO_NATIVE` (line 11), in the source's order.
const FORMAT_TO_NATIVE: [(&str, &str); 11] = [
    ("openai", "openai"),
    ("openai-responses", "openai"),
    ("openai-response", "openai"),
    ("codex", "openai"),
    ("claude", "claude-budget"),
    ("gemini", "gemini-budget"),
    ("gemini-cli", "gemini-budget"),
    ("vertex", "gemini-budget"),
    ("antigravity", "gemini-budget"),
    ("kiro", "kiro"),
    ("commandcode", "commandcode"),
];

/// `NATIVE_ONLY_FORMATS` (line 128).
const NATIVE_ONLY_FORMATS: [&str; 5] = [
    "gemini-level",
    "gemini-budget",
    "claude-budget",
    "claude-adaptive",
    "kiro",
];

/// `GEMINI_LEVEL_OUTPUT_FLOOR` (line 207). A key that is not its own (for example
/// `constructor`) finds an `Object.prototype` member in the source: truthy, not a number.
const GEMINI_LEVEL_OUTPUT_FLOOR: [(&str, i64); 4] = [
    ("minimal", 4096),
    ("low", 8192),
    ("medium", 16384),
    ("high", 65535),
];

fn catalog() -> Result<&'static nr_xlate_shared::catalog::Catalog, String> {
    CATALOG
        .as_ref()
        .ok_or_else(|| "Error: provider registry unavailable".to_string())
}

/// `v && typeof v === "object"` (an array is an object).
fn is_object_like(v: &Value) -> bool {
    truthy(v) && matches!(v, Value::Object(_) | Value::Array(_))
}

/// `String(provider || "")`: the key a plain-object lookup makes of any value.
fn key_of(v: &Value) -> String {
    nr_jsw::js_to_string(&nullish(v, &json!(""))) // only null and undefined fall back
}

fn provider_key(provider: &Value) -> Option<String> {
    if truthy(provider) && !provider.is_null() {
        Some(nr_jsw::js_to_string(provider))
    } else {
        None
    }
}

/// `isOpenAICompatibleNode(provider)` (line 132).
fn is_openai_compatible_node(provider: &Value) -> bool {
    key_of(provider).starts_with("openai-compatible-")
}

/// `getCapabilitiesForModel(provider, model)` (providers/capabilities.js:938) with the two
/// TypeErrors a non-string model raises there: `model.includes("/")` first, then
/// `baseModel.replace(...)`; a falsy model answers the default capabilities, and the
/// commandcode wire answers before the `replace`.
fn capabilities(provider: &Value, model: &Value) -> Result<Caps, String> {
    let provider = provider_key(provider);
    let catalog = catalog()?;
    if !truthy(model) {
        return Ok(catalog.get_capabilities_for_model(
            provider.as_deref(),
            None,
            provider.as_deref(),
        ));
    }
    match model {
        Value::String(text) => Ok(catalog.get_capabilities_for_model(
            provider.as_deref(),
            Some(text),
            provider.as_deref(),
        )),
        Value::Array(items) => {
            // `[..].includes("/")`
            if items.iter().any(|item| item == &json!("/")) {
                return Err("TypeError: model.split is not a function".into());
            }
            if matches!(provider.as_deref(), Some("commandcode" | "cmc")) {
                return Ok(catalog.get_capabilities_for_model(
                    provider.as_deref(),
                    Some("[]"),
                    provider.as_deref(),
                ));
            }
            Err("TypeError: baseModel.replace is not a function".into())
        }
        _ => Err("TypeError: model.includes is not a function".into()),
    }
}

/// `getThinkingLevels(provider, model)` (providers/thinkingLevels.js:119) for a string model.
fn thinking_levels(provider: &Value, model: &str) -> Result<Levels, String> {
    let provider = provider_key(provider);
    Ok(catalog()?.thinking_levels_for(provider.as_deref(), Some(model)))
}

/// `resolveFormat(targetFormat, model, provider)` (line 134).
fn resolve_format(target_format: &Value, provider: &Value, caps: &Caps) -> Result<String, String> {
    if *target_format == json!("commandcode") {
        return Ok("commandcode".to_owned());
    }
    // PROVIDERS[provider]?.transports?.find((t) => t.format === targetFormat)?.thinkingFormat
    let target = target_format.as_str().unwrap_or("");
    let transport_format = match provider_key(provider) {
        Some(id) => catalog()?
            .transport_thinking_format(&id, target)
            .map(str::to_owned),
        None => None,
    };
    if let Some(format) = transport_format.filter(|f| !f.is_empty()) {
        return Ok(format);
    }
    // PROVIDERS[provider]?.thinkingFormat
    let provider_format = match provider_key(provider) {
        Some(id) => catalog()?.provider_thinking_format(&id).map(str::to_owned),
        None => None,
    };
    if let Some(format) = provider_format.filter(|f| !f.is_empty()) {
        return Ok(format);
    }
    let caps_format = caps.get("thinkingFormat").cloned().unwrap_or_else(und);
    if *target_format == json!("antigravity") {
        if caps_format == json!("claude-adaptive") {
            return Ok("gemini-level".to_owned());
        }
        if caps_format == json!("claude-budget") {
            return Ok("gemini-budget".to_owned());
        }
    }
    let is_openai_wire =
        *target_format == json!("openai") || *target_format == json!("openai-responses");
    let native_only = caps_format
        .as_str()
        .is_some_and(|format| NATIVE_ONLY_FORMATS.contains(&format));
    if truthy(&caps_format) && !(is_openai_wire && native_only) {
        // A truthy non-string thinkingFormat cannot come from the registry tables.
        return Ok(caps_format
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| nr_jsw::js_to_string(&caps_format)));
    }
    Ok(FORMAT_TO_NATIVE
        .iter()
        .find(|(from, _)| target_format == &json!(from))
        .map(|(_, to)| (*to).to_owned())
        .unwrap_or_else(|| "openai".to_owned()))
}

/// `toBudget(cfg, range)` (line 159): a number, the clamping bound the source substitutes, or
/// undefined.
fn to_budget(cfg: &Value, range: Option<&Value>) -> Result<Value, String> {
    let mode = opt(cfg, "mode");
    let mut budget = if mode == json!("budget") {
        opt(cfg, "budget")
    } else if mode == json!("level") {
        effort_to_budget(opt(cfg, "level"))?
    } else if mode == json!("auto") {
        return Ok(json!(-1));
    } else {
        und()
    };
    // if (!Number.isFinite(budget)) return undefined;
    let Some(number) = budget.as_f64() else {
        return Ok(und());
    };
    if let Some(range) = range.filter(|range| truthy(range)) {
        let min = opt(range, "min");
        if !min.is_null() && !is_und(&min) && number < nr_jsw::to_number(&min) {
            budget = min;
        }
        let max = opt(range, "max");
        if !max.is_null() && !is_und(&max) && nr_jsw::to_number(&budget) > nr_jsw::to_number(&max) {
            budget = max;
        }
    }
    Ok(budget)
}

/// `toLevel(cfg)` (line 173): a level, `null` when the config names none.
fn to_level(cfg: &Value) -> Result<Value, String> {
    let mode = opt(cfg, "mode");
    if mode == json!("level") {
        return Ok(opt(cfg, "level"));
    }
    if mode == json!("budget") {
        let level = budget_to_level(opt(cfg, "budget"))?;
        return Ok(if truthy(&level) {
            level
        } else {
            json!("medium")
        });
    }
    if mode == json!("auto") {
        return Ok(json!("auto"));
    }
    Ok(Value::Null)
}

/// `supportedLevels?.includes(level)`.
fn levels_include(levels: &Levels, level: &Value) -> bool {
    levels
        .as_ref()
        .is_some_and(|levels| levels.iter().any(|name| json!(name) == *level))
}

/// `normalizeOpenAILevel(level, supportedLevels)` (line 180).
fn normalize_openai_level(level: Value, levels: &Levels) -> Result<Value, String> {
    if level != json!("max") && level != json!("ultra") {
        return Ok(level);
    }
    if levels_include(levels, &level) {
        return Ok(level);
    }
    if level == json!("ultra") && levels_include(levels, &json!("max")) {
        return Ok(json!("max"));
    }
    Ok(json!("xhigh"))
}

/// `toGeminiThinkingLevel(cfg, supportedLevels)` (line 187).
fn to_gemini_thinking_level(cfg: &Value, levels: &Levels) -> Result<Value, String> {
    let raw = if opt(cfg, "mode") == json!("auto") {
        json!("high")
    } else {
        let level = to_level(cfg)?;
        if truthy(&level) { level } else { json!("high") }
    };
    // .toLowerCase(): a method call, so a non-string level throws
    let Value::String(raw_text) = &raw else {
        return Err("TypeError: raw.toLowerCase is not a function".into());
    };
    let lowered = raw_text.to_lowercase();
    let level = if lowered == "ultra" {
        json!("max")
    } else {
        json!(lowered)
    };
    if let Some(names) = levels.as_ref()
        && !names.is_empty()
    {
        if levels_include(levels, &level) {
            return Ok(level);
        }
        if level == json!("max") && levels_include(levels, &json!("xhigh")) {
            return Ok(json!("xhigh"));
        }
        if (level == json!("max") || level == json!("xhigh"))
            && levels_include(levels, &json!("high"))
        {
            return Ok(json!("high"));
        }
    }
    effort_to_thinking_level(level)
}

/// `toKimiReasoningEffort(cfg)` (line 198).
fn to_kimi_reasoning_effort(cfg: &Value) -> Result<Value, String> {
    let level = to_level(cfg)?;
    if level == json!("auto") {
        return Ok(json!("high"));
    }
    if level == json!("minimal") {
        return Ok(json!("low"));
    }
    if level == json!("xhigh") {
        return Ok(json!("max"));
    }
    if ["low", "medium", "high", "max"]
        .iter()
        .any(|name| level == json!(name))
    {
        return Ok(level);
    }
    Ok(Value::Null)
}

/// `geminiBudgetOutputFloor(budget)` (line 214).
fn gemini_budget_output_floor(budget: &Value) -> f64 {
    // the bounds and the floors, spelled as the source spells them (file.js:214)
    const BOUNDS: [i64; 4] = [1024, 8192, 24576, 65536];
    const FLOORS: [i64; 5] = [32768, 8192, 16384, 32768, 65535];
    let Some(budget) = budget.as_f64() else {
        return FLOORS[0] as f64;
    };
    if budget == -1.0 {
        return FLOORS[0] as f64;
    }
    for (index, bound) in BOUNDS.iter().enumerate() {
        if budget <= *bound as f64 {
            return FLOORS[index + 1] as f64;
        }
    }
    FLOORS[4] as f64
}

/// `GEMINI_LEVEL_OUTPUT_FLOOR.high`, the fallback of the level floor.
fn high_level_floor() -> f64 {
    GEMINI_LEVEL_OUTPUT_FLOOR
        .iter()
        .find(|(key, _)| *key == "high")
        .map(|(_, floor)| *floor as f64)
        .unwrap_or(f64::NAN)
}

/// `geminiLevelOutputFloor(level)` (line 223). A level that is a plain-object prototype member
/// name (`constructor`, `toString`, ...) finds that member in the source: truthy, not a number,
/// so the floor becomes NaN there; any other unknown level takes the `high` floor.
fn gemini_level_output_floor(level: &Value) -> f64 {
    let Some(name) = level.as_str() else {
        return high_level_floor();
    };
    const PROTOTYPE_MEMBERS: [&str; 13] = [
        "constructor",
        "__defineGetter__",
        "__defineSetter__",
        "hasOwnProperty",
        "__lookupGetter__",
        "__lookupSetter__",
        "isPrototypeOf",
        "propertyIsEnumerable",
        "toString",
        "valueOf",
        "__proto__",
        "toLocaleString",
        "__count__",
    ];
    match GEMINI_LEVEL_OUTPUT_FLOOR
        .iter()
        .find(|(key, _)| *key == name)
    {
        Some((_, floor)) => *floor as f64,
        None if PROTOTYPE_MEMBERS.contains(&name) => f64::NAN,
        None => high_level_floor(),
    }
}

/// `{ ...base, key: value }`.
fn with_key(base: &Value, key: &str, value: Value) -> Result<Value, String> {
    let mut out = if is_object_like(base) {
        nr_jsw::spread(&json!({}), base)
    } else {
        json!({})
    };
    set(&mut out, key, value)?;
    Ok(out)
}

/// `...(display ? { display } : {})`.
fn with_display(base: Value, display: &Value) -> Result<Value, String> {
    if truthy(display) {
        with_key(&base, "display", display.clone())
    } else {
        Ok(base)
    }
}

/// `getGeminiGenerationConfig(body)` (line 230) as a place: runs `f` on the generation config
/// the source would return, after it created an empty one where needed.
fn with_gemini_config<R>(
    body: &mut Value,
    f: impl FnOnce(&mut Value) -> Result<R, String>,
) -> Result<R, String> {
    let request = opt(body, "request");
    if is_object_like(&request) {
        return at(body, "request", |request| {
            let existing = get(request, "generationConfig")?;
            if !is_object_like(&existing) {
                set(request, "generationConfig", json!({}))?;
            }
            let mut slot = get(request, "generationConfig")?;
            let out = f(&mut slot)?;
            set(request, "generationConfig", slot)?;
            Ok(out)
        });
    }
    let existing = get(body, "generationConfig")?;
    if !is_object_like(&existing) {
        set(body, "generationConfig", json!({}))?;
    }
    let mut slot = get(body, "generationConfig")?;
    let out = f(&mut slot)?;
    set(body, "generationConfig", slot)?;
    Ok(out)
}

/// `setGeminiThinking(body, tc)` (line 243).
fn set_gemini_thinking(body: &mut Value, thinking_config: Value) -> Result<(), String> {
    with_gemini_config(body, |generation_config| {
        set(generation_config, "thinkingConfig", thinking_config.clone())
    })
}

/// `ensureGeminiOutputFloor(body, floor, caps)` (line 248).
fn ensure_gemini_output_floor(body: &mut Value, floor: f64, caps: &Caps) -> Result<(), String> {
    // const cap = Number.isFinite(caps?.maxOutput) ? caps.maxOutput : floor;
    let max_output = caps.get("maxOutput").cloned().unwrap_or_else(und);
    let cap = max_output.as_f64().unwrap_or(floor);
    // Math.min(floor, cap)
    let target = if floor.is_nan() || cap.is_nan() {
        f64::NAN
    } else {
        floor.min(cap)
    };
    with_gemini_config(body, |generation_config| {
        // const current = Number(gc.maxOutputTokens);
        let current = nr_jsw::to_number(&get(generation_config, "maxOutputTokens")?);
        // if (!Number.isFinite(current) || current < target) gc.maxOutputTokens = target;
        if !current.is_finite() || current < target {
            set(generation_config, "maxOutputTokens", num(target))?;
        }
        Ok(())
    })
}

/// `stripAll(body)` (line 259).
fn strip_all(body: &mut Value) -> Result<(), String> {
    for key in [
        "thinking",
        "reasoning_effort",
        "reasoning",
        "thinkingConfig",
        "enable_thinking",
        "thinking_budget",
        "output_config",
    ] {
        del(body, key)?;
    }
    if truthy(&get(body, "generationConfig")?) {
        at(body, "generationConfig", |gc| del(gc, "thinkingConfig"))?;
    }
    if truthy(&opt(&opt(body, "request"), "generationConfig")) {
        at(body, "request", |request| {
            at(request, "generationConfig", |gc| del(gc, "thinkingConfig"))
        })?;
    }
    let params = get(body, "params")?;
    if is_object_like(&params) {
        at(body, "params", |params| {
            del(params, "reasoning_effort")?;
            del(params, "thinking")
        })?;
    }
    Ok(())
}

/// `/claude/i.test(model)`: ASCII-only case folding (the pattern has no `u` flag).
fn mentions_claude(model: &str) -> bool {
    model
        .as_bytes()
        .windows(b"claude".len())
        .any(|window| window.eq_ignore_ascii_case(b"claude"))
}

/// `applyFormat(fmt, body, cfg, caps, supportedLevels, display, model, budgetPassthrough)`
/// (line 276).
#[expect(
    clippy::too_many_arguments,
    reason = "the signature is the source's (file.js:276)"
)]
fn apply_format(
    fmt: &str,
    body: &mut Value,
    cfg: &Value,
    caps: &Caps,
    levels: &Levels,
    display: &Value,
    model: &str,
    budget_passthrough: bool,
) -> Result<(), String> {
    let none = opt(cfg, "mode") == json!("none");
    let can_disable = caps.get("thinkingCanDisable") != Some(&Value::Bool(false));
    // Model cannot disable thinking: "none" is clamped to a minimal level.
    let mut eff: Value = if none && !can_disable {
        json!({"mode": "level", "level": "minimal"})
    } else {
        cfg.clone()
    };
    // Some endpoints expose only a subset of the standard effort levels.
    if let Some(last) = levels.as_ref().and_then(|levels| levels.last())
        && caps.get("thinkingLevels").is_some_and(truthy)
        && opt(&eff, "mode") != json!("none")
    {
        let level = to_level(&eff)?;
        if !levels_include(levels, &level) {
            let fallback = match level.as_str() {
                Some("minimal") => "low",
                Some("xhigh" | "max" | "ultra") => last.as_str(),
                _ => "high",
            };
            eff = json!({"mode": "level", "level": fallback});
        }
    }
    let range = caps.get("thinkingRange");

    match fmt {
        "openai" => {
            if none && can_disable {
                set(body, "reasoning_effort", json!("none"))?;
                return Ok(());
            }
            let level = to_level(&eff)?;
            if truthy(&level) {
                let normalized = normalize_openai_level(level, levels)?;
                set(body, "reasoning_effort", normalized)?;
            }
        }
        "openai-responses" => {
            if none && can_disable {
                del(body, "reasoning")?;
                return Ok(());
            }
            let level = to_level(&eff)?;
            if truthy(&level) {
                // body.reasoning when it is an object that is not an array, else {}
                let current = get(body, "reasoning")?;
                let current = if is_object_like(&current) && !current.is_array() {
                    current
                } else {
                    json!({})
                };
                let normalized = normalize_openai_level(level, levels)?;
                set(body, "reasoning", with_key(&current, "effort", normalized)?)?;
                // if (!body.reasoning.summary) body.reasoning.summary = "auto";
                let summary = opt(&get(body, "reasoning")?, "summary");
                if !truthy(&summary) {
                    at(body, "reasoning", |reasoning| {
                        set(reasoning, "summary", json!("auto"))
                    })?;
                }
            }
            del(body, "reasoning_effort")?;
        }
        "claude-adaptive" => {
            if none && can_disable {
                set(body, "thinking", json!({"type": "disabled"}))?;
                return Ok(());
            }
            let level = to_level(&eff)?;
            if can_disable {
                let thinking = with_display(json!({"type": "adaptive"}), display)?;
                set(body, "thinking", thinking)?;
            } else if truthy(display) && level != json!("minimal") && mentions_claude(model) {
                set(
                    body,
                    "thinking",
                    json!({"type": "adaptive", "display": display}),
                )?;
            } else {
                del(body, "thinking")?;
            }
            // xhigh is model-gated: clamp when the model does not advertise it.
            let effort = if level == json!("auto") {
                json!("high")
            } else if level == json!("minimal") {
                json!("low")
            } else if level == json!("xhigh") && !levels_include(levels, &json!("xhigh")) {
                json!("high")
            } else {
                level
            };
            set(body, "output_config", json!({"effort": effort}))?;
        }
        "claude-budget" => {
            if none && can_disable {
                set(body, "thinking", json!({"type": "disabled"}))?;
                return Ok(());
            }
            let budget = to_budget(&eff, range)?;
            let thinking = if budget == json!(-1) {
                with_display(json!({"type": "enabled"}), display)?
            } else {
                // budget_tokens: budget || 8192
                let tokens = if truthy(&budget) { budget } else { json!(8192) };
                let with_budget = with_key(&json!({"type": "enabled"}), "budget_tokens", tokens)?;
                with_display(with_budget, display)?
            };
            set(body, "thinking", thinking)?;
        }
        "gemini-level" => {
            let mut level: Value = if none {
                json!("minimal")
            } else {
                to_gemini_thinking_level(&eff, levels)?
            };
            // Models without a "minimal" tier reject it: clamp to the lowest supported level.
            if let Some(names) = levels.as_ref()
                && !names.is_empty()
                && let Some(lowest) = names.iter().find(|name| name.as_str() != "none")
                && !levels_include(levels, &level)
            {
                level = json!(lowest);
            }
            let include_thoughts = json!(level != json!("minimal"));
            set_gemini_thinking(
                body,
                json!({"thinkingLevel": level, "includeThoughts": include_thoughts}),
            )?;
            ensure_gemini_output_floor(body, gemini_level_output_floor(&level), caps)?;
        }
        "gemini-budget" => {
            if none && can_disable {
                set_gemini_thinking(body, json!({"thinkingBudget": 0, "includeThoughts": false}))?;
                return Ok(());
            }
            let budget = to_budget(&eff, range)?;
            let budget = nullish(&budget, &json!(-1));
            set_gemini_thinking(
                body,
                json!({"thinkingBudget": budget.clone(), "includeThoughts": true}),
            )?;
            ensure_gemini_output_floor(body, gemini_budget_output_floor(&budget), caps)?;
        }
        "zai" => {
            if none && can_disable {
                set(body, "enable_thinking", json!(false))?;
                del(body, "thinking")?;
                return Ok(());
            }
            set(body, "thinking", json!({"type": "enabled"}))?;
            if truthy(caps.get("thinkingEffortSupported").unwrap_or(&Value::Null)) {
                let level = to_level(&eff)?;
                let effort = if level == json!("low") || level == json!("minimal") {
                    "low"
                } else if level == json!("high") || level == json!("medium") {
                    "high"
                } else {
                    "max"
                };
                set(body, "reasoning_effort", json!(effort))?;
            }
        }
        "qwen" => {
            if none && can_disable {
                set(body, "enable_thinking", json!(false))?;
                return Ok(());
            }
            set(body, "enable_thinking", json!(true))?;
            let budget = to_budget(&eff, range)?;
            if let Some(number) = budget.as_f64()
                && number > 0.0
            {
                set(body, "thinking_budget", num(number))?;
            }
        }
        "deepseek" => {
            if none && can_disable {
                set(body, "thinking", json!({"type": "disabled"}))?;
                return Ok(());
            }
            let cfg_budget = opt(cfg, "budget");
            let passes = budget_passthrough
                && opt(cfg, "mode") == json!("budget")
                && cfg_budget.as_f64().is_some_and(|number| number > 0.0);
            let thinking = if passes {
                json!({"type": "enabled", "budget_tokens": cfg_budget})
            } else {
                json!({"type": "enabled"})
            };
            set(body, "thinking", thinking)?;
            let level = to_level(&eff)?;
            let low = (level == json!("low") || level == json!("minimal"))
                && levels_include(levels, &json!("low"));
            let want = if level == json!("xhigh") || level == json!("max") {
                "max"
            } else if low {
                "low"
            } else {
                "high"
            };
            let effort =
                if want == "max" && levels.is_some() && !levels_include(levels, &json!("max")) {
                    "high"
                } else {
                    want
                };
            set(body, "reasoning_effort", json!(effort))?;
        }
        "kimi" => {
            if none && can_disable {
                set(body, "thinking", json!({"type": "disabled"}))?;
                return Ok(());
            }
            let effort = to_kimi_reasoning_effort(&eff)?;
            if truthy(&effort) {
                set(body, "reasoning_effort", effort)?;
            }
        }
        "minimax" => {
            let kind = if none && can_disable {
                "disabled"
            } else {
                "adaptive"
            };
            set(body, "thinking", json!({"type": kind}))?;
        }
        "hunyuan" => {
            if none && can_disable {
                set(body, "thinking", json!({"type": "disabled"}))?;
                return Ok(());
            }
            let budget = to_budget(&eff, range)?;
            let thinking = if budget == json!(-1) {
                json!({"type": "enabled"})
            } else {
                let tokens = if truthy(&budget) { budget } else { json!(8192) };
                with_key(&json!({"type": "enabled"}), "budget_tokens", tokens)?
            };
            set(body, "thinking", thinking)?;
        }
        "step" => {
            if none && can_disable {
                return Ok(());
            }
            let level = to_level(&eff)?;
            if truthy(&level) {
                let effort = if level == json!("xhigh") || level == json!("max") {
                    json!("high")
                } else {
                    level
                };
                set(body, "reasoning_effort", effort)?;
            }
        }
        "nous" => {
            if none && can_disable {
                return Ok(());
            }
            let level = if opt(&eff, "mode") == json!("auto") {
                json!("medium")
            } else {
                to_level(&eff)?
            };
            let mut reasoning = json!({"enabled": true});
            if truthy(&level) {
                reasoning = with_key(&reasoning, "effort", level)?;
            }
            set(body, "reasoning", reasoning)?;
        }
        "tokenrouter" => {
            if none || opt(&eff, "mode") == json!("auto") {
                return Ok(());
            }
            let level = to_level(&eff)?;
            if truthy(&level) {
                set(body, "reasoning_effort", level)?;
            }
        }
        // "kiro": handled by system-tag injection elsewhere; "default": nothing.
        "commandcode" => {
            // if (!body.params || typeof body.params !== "object") body.params = {};
            let params = get(body, "params")?;
            if !is_object_like(&params) {
                set(body, "params", json!({}))?;
            }
            if none && can_disable {
                at(body, "params", |params| del(params, "reasoning_effort"))?;
                return Ok(());
            }
            let raw = to_level(&eff)?;
            let level = if raw == json!("auto") {
                json!("high")
            } else if raw == json!("minimal") {
                json!("low")
            } else {
                raw
            };
            let valid = ["off", "low", "medium", "high", "xhigh", "max"]
                .iter()
                .any(|name| level == json!(name));
            if truthy(&level) && valid {
                at(body, "params", |params| {
                    set(params, "reasoning_effort", level.clone())
                })?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// `applyThinking(targetFormat, model, body, provider = null, intent = undefined)` (line 463):
/// mutates `body` and returns it.
pub fn apply_thinking(
    target_format: Value,
    model: Value,
    body: &mut Value,
    provider: Value,
    intent: Value,
) -> Result<Value, String> {
    // if (!body || typeof body !== "object") return body;
    if !is_object_like(body) {
        return Ok(body.clone());
    }
    // const { cleanModel, override } = parseSuffix(model);
    let parsed = parse_suffix(model)?;
    let clean_model = opt(&parsed, "cleanModel");
    let suffix_override = opt(&parsed, "override");
    let caps = capabilities(&provider, &clean_model)?;

    // Model cannot reason: strip any stray thinking fields.
    if !truthy(caps.get("reasoning").unwrap_or(&Value::Null)) {
        strip_all(body)?;
        return Ok(body.clone());
    }
    let levels = match clean_model.as_str() {
        Some(text) => thinking_levels(&provider, text)?,
        None => None,
    };
    // A suffix this model does not know is ignored: `intent || extractThinking(body)` decides.
    let is_persistent = opt(&suffix_override, "level") == PERSISTENT;
    let knows_persistent = levels_include(&levels, &json!(PERSISTENT));
    let cfg = if truthy(&suffix_override) && (!is_persistent || knows_persistent) {
        suffix_override
    } else if truthy(&intent) {
        intent.clone()
    } else {
        extract_thinking(body.clone())?
    };
    if !truthy(&cfg) {
        return Ok(body.clone());
    }
    let fmt = resolve_format(&target_format, &provider, &caps)?;
    // const display = typeof body.thinking?.display === "string" ? body.thinking.display : intent?.display;
    let body_display = opt(&opt(body, "thinking"), "display");
    let display = if body_display.is_string() {
        body_display
    } else {
        opt(&intent, "display")
    };
    strip_all(body)?;
    let model_text = clean_model.as_str().unwrap_or("");
    apply_format(
        &fmt,
        body,
        &cfg,
        &caps,
        &levels,
        &display,
        model_text,
        is_openai_compatible_node(&provider),
    )?;
    Ok(body.clone())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        apply_format, apply_thinking, capabilities, gemini_budget_output_floor,
        gemini_level_output_floor, normalize_openai_level, resolve_format, to_budget, to_level,
    };

    #[test]
    fn a_falsy_model_takes_the_default_capabilities_and_a_non_string_one_throws() {
        assert!(capabilities(&json!(null), &json!(0)).is_ok());
        assert_eq!(
            capabilities(&json!(null), &json!({"a": "b"})).unwrap_err(),
            "TypeError: model.includes is not a function"
        );
        assert!(
            capabilities(&json!(null), &json!(["a"]))
                .unwrap_err()
                .starts_with("TypeError: baseModel.replace")
        );
    }

    #[test]
    fn levels_and_budgets_follow_the_config_mode() {
        assert_eq!(
            to_level(&json!({"mode": "level", "level": "high"})).unwrap(),
            json!("high")
        );
        assert_eq!(
            to_level(&json!({"mode": "budget", "budget": 1})).unwrap(),
            json!("minimal")
        );
        assert_eq!(to_level(&json!({"mode": "auto"})).unwrap(), json!("auto"));
        assert_eq!(to_level(&json!({"mode": "none"})).unwrap(), json!(null));
        assert_eq!(
            to_budget(&json!({"mode": "auto"}), None).unwrap(),
            json!(-1)
        );
        assert_eq!(
            to_budget(
                &json!({"mode": "budget", "budget": 5}),
                Some(&json!({"min": 100}))
            )
            .unwrap(),
            json!(100)
        );
        assert_eq!(
            to_budget(&json!({"mode": "none"}), None).unwrap(),
            nr_jsw::undefined()
        );
        assert_eq!(gemini_budget_output_floor(&json!(-1)), 32768.0);
        assert_eq!(gemini_budget_output_floor(&json!(9000)), 32768.0);
        assert_eq!(gemini_level_output_floor(&json!("low")), 8192.0);
        assert_eq!(gemini_level_output_floor(&json!("max")), 65535.0);
        assert!(gemini_level_output_floor(&json!("constructor")).is_nan());
    }

    #[test]
    fn openai_levels_are_normalized_against_the_supported_ones() {
        let levels = Some(vec!["low".to_owned(), "high".to_owned()]);
        assert_eq!(
            normalize_openai_level(json!("ultra"), &levels).unwrap(),
            json!("xhigh")
        );
        assert_eq!(
            normalize_openai_level(json!("max"), &Some(vec!["max".to_owned()])).unwrap(),
            json!("max")
        );
        assert_eq!(
            normalize_openai_level(json!("high"), &levels).unwrap(),
            json!("high")
        );
    }

    #[test]
    fn the_native_format_table_and_the_capability_format_decide_the_format() {
        // a model without a thinkingFormat of its own takes the wire's native format
        let caps = capabilities(&json!(null), &json!("gpt-4o")).unwrap();
        assert_eq!(
            resolve_format(&json!("claude"), &json!(null), &caps).unwrap(),
            "claude-budget"
        );
        assert_eq!(
            resolve_format(&json!("commandcode"), &json!(null), &caps).unwrap(),
            "commandcode"
        );
        assert_eq!(
            resolve_format(&json!("vertex"), &json!(null), &caps).unwrap(),
            "gemini-budget"
        );
        assert_eq!(
            resolve_format(&json!("mystery"), &json!(null), &caps).unwrap(),
            "openai"
        );
        // a claude model keeps its own format on a vertex wire
        let caps = capabilities(&json!(null), &json!("claude-sonnet-4-5")).unwrap();
        assert_eq!(
            resolve_format(&json!("vertex"), &json!(null), &caps).unwrap(),
            "claude-budget"
        );
    }

    #[test]
    fn the_openai_and_responses_shapes_are_written_on_the_body() {
        let caps = capabilities(&json!(null), &json!("gpt-5")).unwrap();
        let mut body = json!({"model": "gpt-5"});
        apply_format(
            "openai",
            &mut body,
            &json!({"mode": "level", "level": "ultra"}),
            &caps,
            &None,
            &json!(null),
            "gpt-5",
            false,
        )
        .unwrap();
        assert_eq!(body["reasoning_effort"], json!("xhigh"));
        let mut body = json!({"reasoning_effort": "low"});
        apply_format(
            "openai-responses",
            &mut body,
            &json!({"mode": "level", "level": "high"}),
            &caps,
            &None,
            &json!(null),
            "gpt-5",
            false,
        )
        .unwrap();
        assert_eq!(
            body["reasoning"],
            json!({"effort": "high", "summary": "auto"})
        );
        assert!(body.get("reasoning_effort").is_none());
    }

    #[test]
    fn apply_thinking_returns_a_non_object_and_strips_a_model_without_reasoning() {
        let mut body = json!(5);
        assert_eq!(
            apply_thinking(
                json!("openai"),
                json!("m"),
                &mut body,
                nr_jsw::undefined(),
                nr_jsw::undefined()
            )
            .unwrap(),
            json!(5)
        );
        let mut body = json!({"reasoning_effort": "high", "model": "text-embedding-3-small"});
        let out = apply_thinking(
            json!("openai"),
            json!("text-embedding-3-small"),
            &mut body,
            nr_jsw::undefined(),
            nr_jsw::undefined(),
        )
        .unwrap();
        assert!(out.get("reasoning_effort").is_none());
    }
}
