//! Static port of `open-sse/providers/capabilities.js` — `getCapabilitiesForModel` and its
//! helpers (`matchPattern`, `looksLikeVisionModel`, `isGemini4Model`,
//! `aggregateComboCapabilities`), driven entirely by the artifact's `capabilities` section
//! (DEFAULT_CAPABILITIES, MODEL_CAPABILITIES, PROVIDER_CAPABILITIES, PATTERN_CAPABILITIES,
//! MODALITY_KEYS, COMMANDCODE_TEXT_ONLY — emitted by generate-provider-registry.mjs v3).
//!
//! The run-time refine sources (setCatalogSource / setCustomCapsSource) live in `overlay.rs`; the
//! server installs them at startup. With none installed JS `refine(base, ...)` is
//! `{...DEFAULT_CAPABILITIES, ...base}` plus the `looksLikeVisionModel` vision flip.
//!
//! Inferred JS semantics (all verified by the d1-capabilities-diff.mjs corpus):
//! - `!model` (null/undefined/"" /falsy) -> a copy of DEFAULT_CAPABILITIES with no refine and
//!   no vision heuristic.
//! - falsy `provider` ("" included) skips the provider-override step; the commandcode check
//!   compares the raw argument.
//! - `{...A, ...b}` spreads keep A's key order first and append b-only keys in b order;
//!   re-assigning an existing key overwrites in place. serde_json is built with
//!   `preserve_order`, and `Map::insert` keeps the original position, so cloning DEFAULT and
//!   inserting the override reproduces the JS spread order byte-exactly.
//! - `matchPattern` builds `^seg0.*seg1...$` from `pattern.split("*")` with every regex
//!   metacharacter escaped, so segments are plain literals; the anchored .*-joined test is an
//!   ordered, case-insensitive, start/middle/end literal scan (greedy leftmost search is
//!   complete for that shape). Each `.*` gap may not cross a line terminator (`.` without the
//!   `s` flag: LF, CR, U+2028, U+2029). The `i` flag canonicalises per char and the patterns
//!   are ASCII, so this port folds ASCII case only: a non-ASCII char in an id never equals an
//!   ASCII pattern char (its uppercase is either itself or ASCII, and the spec keeps the char
//!   whenever the uppercase is ASCII), and a non-ASCII pattern char would fold by simple
//!   uppercase only (é vs É matches, ß vs SS does not).
//! - the glm normalisation `baseModel.replace(/^glm-(\d+)-(\d+)(?=-|$)/i, "glm-$1.$2")` is
//!   hand-rolled: greedy digit runs cannot usefully backtrack here (a shorter run would end on
//!   a digit, which satisfies neither the required `-` nor the lookahead), so it is an exact
//!   prefix scan: case-insensitive `glm-`, maximal digits, `-`, maximal digits, then `-` or
//!   end-of-string; the replacement is always lowercase `glm-<d1>.<d2>` plus the untouched
//!   tail.
//! - the tables are plain objects, so a lookup that misses their own keys still finds an
//!   `Object.prototype` member (`constructor`, `toString`, `__proto__`, ...): truthy, so the
//!   read is a HIT that short-circuits, but its spread copies nothing and the result is the
//!   bare DEFAULT_CAPABILITIES (`OBJECT_PROTOTYPE_KEYS`, `object_table_get`). For a provider
//!   that names such a member the second read hits the function's own members (`length`,
//!   `name`, `prototype`, `call`...); `caller` / `arguments` throw a TypeError there and are
//!   not modelled (treated as a miss).
//! - `aggregateComboCapabilities` limits: `Math.min/max` apply `ToNumber` (`js_to_number`):
//!   null is 0, a numeric string parses, an object or an unparseable string is NaN, and NaN
//!   serialises as null. A JS number prints without a fraction part when integral below 2^53
//!   (`js_number_value`); exponent spellings beyond that differ from JSON.stringify.
//!   NOT modelled: a `comboLookup` value that is truthy but not an array (the original throws
//!   `comboModels.map is not a function`) and a truthy non-object `resolveCaps` override (its
//!   spread); both are typed away by this API.

use serde_json::{Map, Value};

use crate::Catalog;

/// Artifact `capabilities` section (generate-provider-registry.mjs v3). Field order mirrors
/// nothing observable; map *contents* preserve the JSON order of the tables verbatim.
#[derive(Debug, Default, serde::Deserialize)]
pub struct CapsSection {
    /// DEFAULT_CAPABILITIES — the safe floor, in declaration order.
    #[serde(default)]
    pub default: Map<String, Value>,
    /// MODEL_CAPABILITIES — canonical exact-id deltas keyed by base model id.
    /// Nested tables stay `Map<String, Value>` because serde_json only implements
    /// Debug/Default/Deserialize for the two-level `Map<String, Value>` shape.
    #[serde(default)]
    pub models: Map<String, Value>,
    /// PROVIDER_CAPABILITIES — provider alias/id -> model id -> delta.
    #[serde(default)]
    pub providers: Map<String, Value>,
    /// PATTERN_CAPABILITIES — ordered, first match wins.
    #[serde(default)]
    pub patterns: Vec<PatternCaps>,
    /// MODALITY_KEYS (module-private in JS; re-published by the generator).
    #[serde(default, rename = "modalityKeys")]
    pub modality_keys: Vec<String>,
    /// COMMANDCODE_TEXT_ONLY (module-private in JS; re-published by the generator).
    #[serde(default, rename = "commandcodeTextOnly")]
    pub commandcode_text_only: Vec<String>,
}

/// One ordered PATTERN_CAPABILITIES entry.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct PatternCaps {
    pub pattern: String,
    pub caps: Map<String, Value>,
}

impl CapsSection {
    /// Load-time structural guarantees: DEFAULT is non-empty, the denylists are duplicate-free,
    /// and every table value is an object. Override deltas MAY introduce keys absent from
    /// DEFAULT (forcedToolChoice, thinkingOffType, longDecode) — the `{...DEFAULT, ...base}`
    /// spread appends them, and the resolver mirrors that. PROVIDER_CAPABILITIES keys are NOT
    /// required to be registry ids or aliases: hidden providers (e.g. devin-cli, whose registry
    /// import is commented out) keep their capability rows and JS
    /// `PROVIDER_CAPABILITIES[provider]` resolves them regardless.
    pub(crate) fn validate(&self) -> Result<(), crate::CatalogError> {
        use crate::CatalogError::Invalid;
        if self.default.is_empty() {
            return Err(Invalid("capabilities.default is empty".into()));
        }
        for (list_name, entries) in [
            ("modalityKeys", &self.modality_keys),
            ("commandcodeTextOnly", &self.commandcode_text_only),
        ] {
            let mut seen = std::collections::HashSet::new();
            for entry in entries {
                if entry.is_empty() {
                    return Err(Invalid(format!(
                        "capabilities.{list_name} has an empty entry"
                    )));
                }
                if !seen.insert(entry.as_str()) {
                    return Err(Invalid(format!(
                        "capabilities.{list_name} has duplicate entry {entry}"
                    )));
                }
            }
        }
        for (provider, table_value) in &self.providers {
            let Some(table) = table_value.as_object() else {
                return Err(Invalid(format!(
                    "capabilities.providers.{provider} is not an object"
                )));
            };
            for (model, caps_value) in table {
                if !caps_value.is_object() {
                    return Err(Invalid(format!(
                        "capabilities.providers.{provider}.{model} is not an object"
                    )));
                }
            }
        }
        for (model, caps_value) in &self.models {
            if !caps_value.is_object() {
                return Err(Invalid(format!(
                    "capabilities.models.{model} is not an object"
                )));
            }
        }
        for entry in &self.patterns {
            if entry.pattern.is_empty() {
                return Err(Invalid("capabilities.patterns has an empty pattern".into()));
            }
        }
        Ok(())
    }
}

const COMMANDCODE_PROVIDERS: [&str; 2] = ["commandcode", "cmc"];

/// The `Object.prototype` members: a lookup on one of the original's plain-object tables that
/// misses its own keys still finds these. They are truthy, but a spread copies nothing from
/// them (a function, or the prototype itself), so a hit resolves to the bare
/// DEFAULT_CAPABILITIES — it does NOT fall through to the pattern table.
const OBJECT_PROTOTYPE_KEYS: [&str; 12] = [
    "__defineGetter__",
    "__defineSetter__",
    "hasOwnProperty",
    "__lookupGetter__",
    "__lookupSetter__",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
    "__proto__",
    "constructor",
];

fn is_prototype_key(key: &str) -> bool {
    OBJECT_PROTOTYPE_KEYS.contains(&key)
}

/// What one `TABLE[key]` read yields in the original.
#[derive(Debug, Clone, Copy)]
enum TableHit<'a> {
    /// An own entry (the capability delta object).
    Entry(&'a Map<String, Value>),
    /// Truthy but spreads to nothing: an `Object.prototype` member, a function, a number.
    Opaque,
    /// A truthy string: the spread copies its characters as `0..n` index properties.
    Text(&'a str),
    /// `undefined` or another falsy value: the `||` / `if (x)` chain moves on.
    Miss,
}

impl TableHit<'_> {
    fn is_miss(&self) -> bool {
        matches!(self, TableHit::Miss)
    }
}

/// `TABLE[key]` on a plain-object table of the original (MODEL_CAPABILITIES, a provider table).
fn object_table_get<'a>(table: Option<&'a Map<String, Value>>, key: &str) -> TableHit<'a> {
    match table.and_then(|table| table.get(key)) {
        Some(Value::Object(entry)) => TableHit::Entry(entry),
        Some(_) => TableHit::Miss,
        None if is_prototype_key(key) => TableHit::Opaque,
        None => TableHit::Miss,
    }
}

/// `PROVIDER_CAPABILITIES[provider][key]` when the provider names an `Object.prototype`
/// member: the first read yields a function (`constructor` is the `Object` function) or, for
/// `__proto__`, `Object.prototype` itself; the second read then hits ITS members.
/// `caller` / `arguments` of a built-in function throw in the original (unmodelled: a Miss).
fn opaque_provider_member<'a>(provider: &'a str, key: &str) -> TableHit<'a> {
    if is_prototype_key(key) {
        return TableHit::Opaque;
    }
    let is_object_function = provider == "constructor";
    let is_prototype = provider == "__proto__";
    match key {
        "name" if !is_prototype => TableHit::Text(if is_object_function {
            "Object"
        } else {
            provider
        }),
        "length" if is_object_function => TableHit::Opaque,
        "prototype" if is_object_function => TableHit::Opaque,
        "call" | "apply" | "bind" if !is_prototype => TableHit::Opaque,
        _ => TableHit::Miss,
    }
}

/// `{...DEFAULT_CAPABILITIES, ...hit}`: DEFAULT keeps its key order and a delta overwrites in
/// place while appending its own new keys in its order. A spread of a string puts the index
/// properties first (JS orders integer-like keys ascending), then DEFAULT's keys. An
/// `Object.prototype` member spreads to nothing; a miss is never passed here.
fn merge_hit(default: &Map<String, Value>, hit: TableHit<'_>) -> Map<String, Value> {
    match hit {
        TableHit::Entry(entry) => merge_over_default(default, Some(entry)),
        TableHit::Opaque => default.clone(),
        TableHit::Text(text) => {
            let mut result = Map::new();
            for (index, unit) in text.chars().enumerate() {
                result.insert(index.to_string(), Value::String(unit.to_string()));
            }
            for (key, value) in default {
                result.insert(key.clone(), value.clone());
            }
            result
        }
        TableHit::Miss => default.clone(),
    }
}

/// `resolveCaps(fullId)` of `aggregateComboCapabilities`: an optional caps override that is
/// merged over the locally resolved capabilities of that combo member.
pub type ResolveCaps<'a> = &'a (dyn Fn(&str) -> Option<Map<String, Value>> + 'a);

/// What `refine` lays over the tables before the name heuristic.
type Lay<'a> = &'a dyn Fn(&mut Map<String, Value>, &str);

impl Catalog {
    /// `getCapabilitiesForModel(provider, model, catalogProvider = provider)`: the tables, then the
    /// sources of [`crate::overlay`] when the server installed them.
    pub fn get_capabilities_for_model(
        &self,
        provider: Option<&str>,
        model: Option<&str>,
        catalog_provider: Option<&str>,
    ) -> Map<String, Value> {
        let catalog_provider = catalog_provider.or(provider);
        self.resolve(provider, model, &|result, model| {
            crate::overlay::apply(result, catalog_provider, model, provider);
        })
    }

    /// The answer of the tables alone, which a catalog sync compares with (sync.js:211-222).
    pub fn static_capabilities_for_model(
        &self,
        provider: Option<&str>,
        model: Option<&str>,
    ) -> Map<String, Value> {
        self.resolve(provider, model, &|_, _| {})
    }

    fn resolve(
        &self,
        provider: Option<&str>,
        model: Option<&str>,
        overlay: Lay<'_>,
    ) -> Map<String, Value> {
        let caps = &self.capabilities;
        // JS `if (!model)` — null, undefined and "" all take the plain floor (no refine, no
        // vision heuristic).
        let Some(model) = model.filter(|model| !model.is_empty()) else {
            return caps.default.clone();
        };
        let base_model = match model.rsplit_once('/') {
            Some((_, rest)) => rest,
            None => model,
        };

        // CommandCode wire is /alpha/generate for every model: provider table (by model then
        // base name) or the fixed object; family patterns must never win here.
        if COMMANDCODE_PROVIDERS.contains(&provider.unwrap_or("")) {
            let table = caps.providers.get("commandcode").and_then(Value::as_object);
            for key in [model, base_model] {
                let hit = object_table_get(table, key);
                if !hit.is_miss() {
                    return merge_hit(&caps.default, hit);
                }
            }
            let mut result = caps.default.clone();
            result.insert("reasoning".into(), Value::Bool(true));
            result.insert("thinkingFormat".into(), Value::String("commandcode".into()));
            result.insert("thinkingEffortSupported".into(), Value::Bool(true));
            let vision = !is_commandcode_text_only(Some(model), &caps.commandcode_text_only);
            result.insert("vision".into(), Value::Bool(vision));
            result.insert("contextWindow".into(), Value::from(1_000_000));
            result.insert("maxOutput".into(), Value::from(200_000));
            return result;
        }

        // 1. Provider-specific override (skipped for falsy providers, "" included).
        if let Some(provider_id) = provider.filter(|provider| !provider.is_empty()) {
            let own_table = caps.providers.get(provider_id).and_then(Value::as_object);
            let lookup = |key: &str| match own_table {
                Some(table) => object_table_get(Some(table), key),
                None if is_prototype_key(provider_id) => opaque_provider_member(provider_id, key),
                None => TableHit::Miss,
            };
            for key in [model, base_model] {
                let hit = lookup(key);
                if !hit.is_miss() {
                    return merge_hit(&caps.default, hit);
                }
            }
        }

        // 2. Canonical exact: baseModel, then the full id, then the glm-normalised base.
        let normalized_model = normalize_glm_model(base_model);
        let mut exact = TableHit::Miss;
        for key in [base_model, model, normalized_model.as_str()] {
            exact = object_table_get(Some(&caps.models), key);
            if !exact.is_miss() {
                break;
            }
        }
        if !exact.is_miss() {
            let TableHit::Entry(entry) = exact else {
                // An `Object.prototype` member is truthy, so it IS the exact hit; it just
                // contributes nothing to the spread.
                return self.refine(None, model, overlay);
            };
            return self.refine(Some(entry), model, overlay);
        }

        // 3. Pattern match, first match wins.
        for entry in &caps.patterns {
            if match_pattern(&entry.pattern, &normalized_model)
                || match_pattern(&entry.pattern, model)
            {
                return self.refine(Some(&entry.caps), model, overlay);
            }
        }

        // 4. Floor.
        self.refine(None, model, overlay)
    }

    /// JS `refine(base, catalogProvider, model, provider)`.
    fn refine(
        &self,
        base: Option<&Map<String, Value>>,
        model: &str,
        overlay: Lay<'_>,
    ) -> Map<String, Value> {
        let mut result = merge_over_default(&self.capabilities.default, base);
        overlay(&mut result, model);
        if !caps_truthy(result.get("vision")) && looks_like_vision_model(Some(model)) {
            result.insert("vision".into(), Value::Bool(true));
        }
        result
    }

    /// `aggregateComboCapabilities(comboModels, comboLookup, resolveCaps, _depth)` — union the
    /// modality flags, intersect `tools`, take reasoning fields from the first model, min
    /// context window / max output. `combo_lookup` values are arrays of fully-qualified ids
    /// (nested combos recurse, depth guard `> 6` yields null like the JS default chain).
    pub fn aggregate_combo_capabilities(
        &self,
        combo_models: &[String],
        combo_lookup: Option<&Map<String, Value>>,
        resolve_caps: Option<ResolveCaps<'_>>,
        depth: usize,
    ) -> Option<Map<String, Value>> {
        if combo_models.is_empty() || depth > 6 {
            return None;
        }
        let mut all_caps: Vec<Map<String, Value>> = Vec::with_capacity(combo_models.len());
        for full_id in combo_models {
            let nested_models = if full_id.contains('/') {
                None
            } else {
                combo_lookup
                    .and_then(|lookup| lookup.get(full_id.as_str()))
                    .and_then(Value::as_array)
                    .map(|models| {
                        models
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    })
            };
            let caps = if let Some(models) = nested_models {
                // Nested combo: `aggregate(...) ?? resolveCaps?.(fullId) ?? get(null, fullId)`.
                self.aggregate_combo_capabilities(&models, combo_lookup, resolve_caps, depth + 1)
                    .or_else(|| resolve_caps.and_then(|resolve| resolve(full_id)))
                    .unwrap_or_else(|| self.get_capabilities_for_model(None, Some(full_id), None))
            } else {
                let (provider, model) = match full_id.split_once('/') {
                    Some((provider, model)) => (Some(provider), Some(model)),
                    None => (None, Some(full_id.as_str())),
                };
                // catalogProvider defaults to the provider argument in the JS call.
                let local = self.get_capabilities_for_model(provider, model, provider);
                match resolve_caps.and_then(|resolve| resolve(full_id)) {
                    Some(override_caps) => {
                        let mut merged = local;
                        for (key, value) in &override_caps {
                            merged.insert(key.clone(), value.clone());
                        }
                        merged
                    }
                    None => local,
                }
            };
            all_caps.push(caps);
        }
        let first = &all_caps[0];
        let any = |key: &str| all_caps.iter().any(|caps| caps_truthy(caps.get(key)));
        let every = |key: &str| all_caps.iter().all(|caps| caps_truthy(caps.get(key)));
        let extreme = |pick: &dyn Fn(&[f64]) -> f64, key: &str| -> Value {
            // `Math.min(...allCaps.map((c) => c[key]))`: ToNumber per value (null is 0, a
            // numeric string parses, an object or an unparseable string is NaN); any NaN makes
            // the result NaN, which JSON serialises as null.
            let mut numbers: Vec<f64> = Vec::with_capacity(all_caps.len());
            for caps in &all_caps {
                let Some(number) = js_to_number(caps.get(key)) else {
                    return Value::Null;
                };
                numbers.push(number);
            }
            js_number_value(pick(&numbers))
        };
        let mut result = Map::new();
        result.insert("vision".into(), Value::Bool(any("vision")));
        result.insert("pdf".into(), Value::Bool(any("pdf")));
        result.insert("audioInput".into(), Value::Bool(any("audioInput")));
        result.insert("videoInput".into(), Value::Bool(any("videoInput")));
        result.insert("imageOutput".into(), Value::Bool(any("imageOutput")));
        result.insert("audioOutput".into(), Value::Bool(any("audioOutput")));
        result.insert("search".into(), Value::Bool(any("search")));
        result.insert("tools".into(), Value::Bool(every("tools")));
        // `first.x` is always present (every resolver result merges over DEFAULT); a missing
        // key is omitted like JSON.stringify drops undefined properties.
        for key in [
            "reasoning",
            "thinkingFormat",
            "thinkingCanDisable",
            "thinkingRange",
        ] {
            if let Some(value) = first.get(key) {
                result.insert(key.into(), value.clone());
            }
        }
        result.insert(
            "contextWindow".into(),
            extreme(&|numbers| min_f64(numbers), "contextWindow"),
        );
        result.insert(
            "maxOutput".into(),
            extreme(&|numbers| max_f64(numbers), "maxOutput"),
        );
        Some(result)
    }
}

fn min_f64(numbers: &[f64]) -> f64 {
    numbers.iter().copied().fold(f64::INFINITY, f64::min)
}

fn max_f64(numbers: &[f64]) -> f64 {
    numbers.iter().copied().fold(f64::NEG_INFINITY, f64::max)
}

/// JS `ToNumber` on a JSON value; `None` is NaN (undefined, an unparseable string, an object).
fn js_to_number(value: Option<&Value>) -> Option<f64> {
    match value {
        None => None,
        Some(Value::Null) => Some(0.0),
        Some(Value::Bool(flag)) => Some(if *flag { 1.0 } else { 0.0 }),
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => js_string_to_number(text),
        Some(Value::Array(items)) => match items.as_slice() {
            [] => Some(0.0),
            [only] => js_to_number(Some(only)),
            _ => None,
        },
        Some(Value::Object(_)) => None,
    }
}

/// ECMAScript `WhiteSpace` and `LineTerminator` (not the wider Unicode `White_Space`: U+0085
/// is not JS whitespace).
pub(crate) fn is_js_whitespace(unit: char) -> bool {
    matches!(
        unit,
        '\t' | '\u{0B}'
            | '\u{0C}'
            | '\n'
            | '\r'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{FEFF}'
            | '\u{1680}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{2028}'
            | '\u{2029}'
    ) || ('\u{2000}'..='\u{200A}').contains(&unit)
}

fn parse_radix(digits: &str, radix: u32) -> Option<f64> {
    if digits.is_empty() {
        return None;
    }
    match u128::from_str_radix(digits, radix) {
        Ok(value) => Some(value as f64),
        // Beyond u128: accumulate in f64 (the original rounds once; equal for sane limits).
        Err(_) => {
            let mut value = 0.0_f64;
            for unit in digits.chars() {
                value = value * f64::from(radix) + f64::from(unit.to_digit(radix)?);
            }
            Some(value)
        }
    }
}

/// `ToNumber` on a string (`StringNumericLiteral`): whitespace-only is 0; hex, octal and
/// binary literals parse without a sign; `Infinity` needs its exact spelling; a decimal
/// literal parses; anything else is NaN.
fn js_string_to_number(text: &str) -> Option<f64> {
    let text = text.trim_matches(is_js_whitespace);
    if text.is_empty() {
        return Some(0.0);
    }
    for (prefix, radix) in [
        ("0x", 16),
        ("0X", 16),
        ("0o", 8),
        ("0O", 8),
        ("0b", 2),
        ("0B", 2),
    ] {
        if let Some(digits) = text.strip_prefix(prefix) {
            return parse_radix(digits, radix);
        }
    }
    match text {
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    // Rust's parser also accepts `inf` / `infinity` / `nan` spellings, which the original
    // rejects (NaN).
    let unsigned = text.trim_start_matches(['+', '-']);
    let first = unsigned.chars().next()?;
    if matches!(first, 'i' | 'I' | 'n' | 'N') {
        return None;
    }
    text.parse::<f64>().ok()
}

/// A JS number as JSON text prints it: NaN and the infinities become null, an integral double
/// below 2^53 prints without a fraction part.
fn js_number_value(number: f64) -> Value {
    if !number.is_finite() {
        return Value::Null;
    }
    if number == 0.0 {
        return Value::from(0);
    }
    if number.fract() == 0.0 && number.abs() < 9_007_199_254_740_992.0 {
        return Value::from(number as i64);
    }
    serde_json::Number::from_f64(number)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}
/// `{...DEFAULT_CAPABILITIES, ...base}`: DEFAULT keeps its key order; base-only keys append in
/// base order; shared keys overwrite in place (serde_json `preserve_order` IndexMap).
fn merge_over_default(
    default: &Map<String, Value>,
    base: Option<&Map<String, Value>>,
) -> Map<String, Value> {
    let mut result = default.clone();
    for (key, value) in base.into_iter().flatten() {
        result.insert(key.clone(), value.clone());
    }
    result
}

/// JS truthiness for capability flags (`!result.vision`, `c.tools`, ...).
pub(crate) fn caps_truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number
            .as_f64()
            .is_some_and(|value| value.is_finite() && value != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
        _ => false,
    }
}

/// `isCommandCodeTextOnly`: denylist hit by lowercased id, by base name, or by a
/// `/<base name>` suffix (Command Code CLI mirror; denylisted models stay text-only).
fn is_commandcode_text_only(model: Option<&str>, denylist: &[String]) -> bool {
    let key = model.unwrap_or("").to_lowercase();
    if denylist.iter().any(|id| id == &key) {
        return true;
    }
    denylist.iter().any(|id| {
        let base = match id.rsplit_once('/') {
            Some((_, rest)) => rest,
            None => id.as_str(),
        };
        if key == base {
            return true;
        }
        match key.strip_suffix(base) {
            Some(prefix) => prefix.ends_with('/'),
            None => false,
        }
    })
}

/// `baseModel.replace(/^glm-(\d+)-(\d+)(?=-|$)/i, "glm-$1.$2")` — see the module docs for the
/// greedy-run argument that makes the hand-rolled scan exact.
fn normalize_glm_model(base_model: &str) -> String {
    let bytes = base_model.as_bytes();
    if bytes.len() < 7 || !bytes[..4].eq_ignore_ascii_case(b"glm-") {
        return base_model.to_owned();
    }
    let mut index = 4;
    let first_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == first_start || index >= bytes.len() || bytes[index] != b'-' {
        return base_model.to_owned();
    }
    let first = &base_model[first_start..index];
    index += 1;
    let second_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    // Lookahead: the maximal second run must be followed by '-' or end of string.
    if index == second_start || (index < bytes.len() && bytes[index] != b'-') {
        return base_model.to_owned();
    }
    let second = &base_model[second_start..index];
    format!("glm-{first}.{second}{}", &base_model[index..])
}

/// Byte-wise ASCII-case-insensitive equality (see module docs for the JS `i` divergence).
fn ci_prefix_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

fn ci_eq(a: &str, b: &str) -> bool {
    ci_prefix_eq(a.as_bytes(), b.as_bytes())
}

fn ci_starts_with(hay: &[u8], prefix: &[u8]) -> bool {
    hay.len() >= prefix.len() && ci_prefix_eq(&hay[..prefix.len()], prefix)
}

/// Leftmost case-insensitive occurrence of `needle` in `hay` at or after `from` (byte offsets;
/// a needle is ASCII, so a hit never starts inside a multi-byte character).
fn find_ci(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(hay.len()));
    }
    if hay.len() < needle.len() || from > hay.len() - needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len())
        .find(|&start| ci_prefix_eq(&hay[start..start + needle.len()], needle))
}

/// A JS regex `.` (no `s` / `u` flag) never crosses a line terminator.
fn is_line_terminator_at(bytes: &[u8], index: usize) -> bool {
    match bytes.get(index) {
        Some(b'\n' | b'\r') => true,
        // U+2028 LINE SEPARATOR and U+2029 PARAGRAPH SEPARATOR (E2 A8 / A9 after E2 80).
        Some(0xE2) => {
            matches!(bytes.get(index + 1), Some(0x80))
                && matches!(bytes.get(index + 2), Some(0xA8 | 0xA9))
        }
        _ => false,
    }
}

/// Byte offset of the first line terminator at or after `from` (the length when there is none).
fn next_line_terminator(bytes: &[u8], from: usize) -> usize {
    (from..bytes.len())
        .find(|&index| is_line_terminator_at(bytes, index))
        .unwrap_or(bytes.len())
}

/// `matchPattern` (pricing.js): `^` + `pattern.split("*")` segments escaped and joined with
/// `.*` + `$`, case-insensitive. Segments are literals, so an ordered greedy leftmost scan is
/// complete: anchor the first segment at the start, find each middle segment, anchor the last
/// at the end. Each gap between two segments is one `.*`, which may not cross a line
/// terminator. Works on bytes only: a last segment may start inside a multi-byte character of
/// an id, where `str` slicing would panic and the regex simply does not match.
pub fn match_pattern(pattern: &str, model: &str) -> bool {
    let segments: Vec<&str> = pattern.split('*').collect();
    let (first, rest) = match segments.split_first() {
        Some(split) => split,
        None => return true,
    };
    let hay = model.as_bytes();
    if rest.is_empty() {
        return ci_eq(model, first);
    }
    if !ci_starts_with(hay, first.as_bytes()) {
        return false;
    }
    let mut pos = first.len();
    let last = rest.len() - 1;
    for (index, segment) in rest.iter().enumerate() {
        let needle = segment.as_bytes();
        if index == last {
            // `$`: the literal must end the input; the gap before it is one `.*`.
            if hay.len() < needle.len() {
                return false;
            }
            let start = hay.len() - needle.len();
            return start >= pos
                && start <= next_line_terminator(hay, pos)
                && ci_prefix_eq(&hay[start..], needle);
        }
        match find_ci(hay, needle, pos) {
            Some(found) if found <= next_line_terminator(hay, pos) => pos = found + needle.len(),
            _ => return false,
        }
    }
    true
}

const SEP_BYTES: [u8; 5] = *b"-_/:.";

fn is_sep(bytes: &[u8], index: usize) -> bool {
    index == bytes.len() || SEP_BYTES.contains(&bytes[index])
}

fn at_word_start(bytes: &[u8], index: usize) -> bool {
    index == 0 || SEP_BYTES.contains(&bytes[index - 1])
}

/// `(^|SEP)(word)(SEP|$)` — `require_end` false drops only the trailing boundary (used by the
/// vendor-name alternative, which has no `$|SEP` tail).
fn has_boundary_word(id: &str, words: &[&str], require_end: bool) -> bool {
    let bytes = id.as_bytes();
    for start in 0..bytes.len() {
        if !at_word_start(bytes, start) {
            continue;
        }
        for word in words {
            let word_bytes = word.as_bytes();
            if bytes[start..].len() < word_bytes.len() {
                continue;
            }
            if ci_prefix_eq(&bytes[start..start + word_bytes.len()], word_bytes)
                && (!require_end || is_sep(bytes, start + word_bytes.len()))
            {
                return true;
            }
        }
    }
    false
}

fn contains_any(id: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| id.contains(needle))
}

/// `gen[0-9]_image` — one literal digit between "gen" and "_image".
fn has_gen_digit_image(id: &str) -> bool {
    let bytes = id.as_bytes();
    (0..bytes.len()).any(|start| {
        bytes[start..].starts_with(b"gen")
            && bytes.get(start + 3).is_some_and(u8::is_ascii_digit)
            && bytes
                .get(start + 4..)
                .is_some_and(|rest| rest.starts_with(b"_image"))
    })
}

/// `[0-9]\.[0-9]+v(SEP|$)` — the dotted "4.6v" suffix vendors use for vision variants. The
/// maximal digit run is the only candidate (a shorter run would end on a digit, never 'v').
fn has_digit_dot_digits_v(id: &str) -> bool {
    let bytes = id.as_bytes();
    for start in 0..bytes.len() {
        if !bytes[start].is_ascii_digit() || bytes.get(start + 1) != Some(&b'.') {
            continue;
        }
        let mut end = start + 2;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == start + 2 {
            continue;
        }
        if bytes.get(end) == Some(&b'v') && is_sep(bytes, end + 1) {
            return true;
        }
    }
    false
}

/// `(^|SEP)glm-[0-9]+v(SEP|$)` — the "glm-4.6v" family without a dot before the v.
fn has_boundary_glm_digits_v(id: &str) -> bool {
    let bytes = id.as_bytes();
    (0..bytes.len()).any(|start| {
        at_word_start(bytes, start) && bytes[start..].starts_with(b"glm-") && {
            let mut end = start + 4;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            end > start + 4 && bytes.get(end) == Some(&b'v') && is_sep(bytes, end + 1)
        }
    })
}

/// `looksLikeVisionModel` (visionPatterns.js): name signal only, only ever turns vision ON.
/// NOT_VISION wins first (image generation, embeddings, audio...), then VISION_NAME.
pub fn looks_like_vision_model(model: Option<&str>) -> bool {
    let Some(model) = model.filter(|model| !model.is_empty()) else {
        return false;
    };
    let id = model.to_lowercase();
    if contains_any(
        &id,
        &[
            "stable-image",
            "nanobanana",
            "imagine",
            "t2v",
            "i2v",
            "flux",
            "dall",
            "sdxl",
            "diffusion",
            "embed",
            "rerank",
            "guard",
            "moderation",
            "tts",
            "stt",
            "whisper",
            "voice",
            "speech",
            "audio",
        ],
    ) || has_boundary_word(&id, &["image", "img"], true)
        || has_gen_digit_image(&id)
    {
        return false;
    }
    has_boundary_word(
        &id,
        &["vision", "vl", "vlm", "multimodal", "omni", "visual"],
        true,
    ) || has_digit_dot_digits_v(&id)
        || has_boundary_glm_digits_v(&id)
        || has_boundary_word(
            &id,
            &[
                "llava",
                "pixtral",
                "internvl",
                "cogvlm",
                "minicpm-v",
                "moondream",
                "idefics",
                "fuyu",
            ],
            false,
        )
}

/// `isGemini4Model`: `/(?:^|\/)gemini-4(?:$|[-.])/i`.
pub fn is_gemini_4_model(model: Option<&str>) -> bool {
    let model = model.unwrap_or("");
    let bytes = model.as_bytes();
    let needle: &[u8] = b"gemini-4";
    (0..bytes.len()).any(|start| {
        (start == 0 || bytes[start - 1] == b'/')
            && bytes[start..].len() >= needle.len()
            && ci_prefix_eq(&bytes[start..start + needle.len()], needle)
            && {
                let end = start + needle.len();
                end == bytes.len() || bytes[end] == b'-' || bytes[end] == b'.'
            }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Catalog;

    fn catalog() -> Catalog {
        Catalog::load().expect("catalog loads")
    }

    fn json(map: &Map<String, Value>) -> String {
        serde_json::to_string(map).expect("serialize")
    }

    #[test]
    fn match_pattern_mirrors_the_anchored_glob() {
        assert!(match_pattern("*claude*", "claude"));
        assert!(match_pattern("*claude*", "anthropic/CLAUDE-opus-5"));
        assert!(match_pattern("*claude*", "xclaudex"));
        assert!(!match_pattern("*claude*", "claud"));
        assert!(match_pattern("hy3*", "hy3-preview"));
        assert!(!match_pattern("hy3*", "x-hy3"));
        assert!(match_pattern("*step-*", "a-step-b"));
        assert!(!match_pattern("*step-*", "stepx"));
        // Regex metacharacters in patterns are literals.
        assert!(match_pattern("*deepseek-v4.*", "deepseek-v4.x"));
        assert!(!match_pattern("*deepseek-v4.*", "deepseek-v4X"));
        assert!(match_pattern("a(b)*", "a(b)x"));
        assert!(match_pattern("*", "anything"));
        assert!(match_pattern("**", ""));
        assert!(!match_pattern("", "x"));
        assert!(match_pattern("", ""));
        assert!(match_pattern("*a*a*", "xaxax"));
        assert!(!match_pattern("*a*a*", "x0xax"));
    }

    #[test]
    fn glm_normalisation_follows_the_js_regex() {
        assert_eq!(normalize_glm_model("glm-5-2"), "glm-5.2");
        assert_eq!(normalize_glm_model("glm-5-2-fast"), "glm-5.2-fast");
        assert_eq!(normalize_glm_model("GLM-5-2"), "glm-5.2");
        assert_eq!(normalize_glm_model("glm-55-2-3"), "glm-55.2-3");
        assert_eq!(normalize_glm_model("glm-5-23"), "glm-5.23");
        // Lookahead failures keep the original.
        assert_eq!(normalize_glm_model("glm-5-2x"), "glm-5-2x");
        assert_eq!(normalize_glm_model("glm--5-2"), "glm--5-2");
        assert_eq!(normalize_glm_model("xglm-5-2"), "xglm-5-2");
        assert_eq!(normalize_glm_model("glm-5"), "glm-5");
        assert_eq!(normalize_glm_model("glm-5.2"), "glm-5.2");
    }

    #[test]
    fn resolver_matches_the_artifact_byte_for_byte() {
        let catalog = catalog();
        let mut alias_checked = 0;
        let mut id_checked = 0;
        for provider in catalog.providers() {
            for model in &provider.models {
                // The generator stores getCapabilitiesForModel(alias, id) per model.
                let alias = provider.primary_alias();
                let resolved =
                    catalog.get_capabilities_for_model(Some(alias), Some(&model.id), Some(alias));
                let stored = model.capabilities.as_ref().expect("static caps");
                assert_eq!(json(&resolved), json(stored), "{}/{}", alias, model.id);
                alias_checked += 1;
                // ... and getCapabilitiesForModel(id, id, id) as capabilitiesById.
                let by_id = catalog.get_capabilities_for_model(
                    Some(&provider.id),
                    Some(&model.id),
                    Some(&provider.id),
                );
                let stored_by_id = catalog
                    .capabilities_by_id(&provider.id, &model.id)
                    .expect("by-id caps");
                assert_eq!(
                    json(&by_id),
                    json(stored_by_id),
                    "{}/{}",
                    provider.id,
                    model.id
                );
                id_checked += 1;
            }
        }
        assert!(alias_checked >= 970);
        assert_eq!(alias_checked, id_checked);
    }

    #[test]
    fn fallback_steps_and_precedence_hold() {
        let catalog = catalog();
        // provider override wins over the exact MODEL_CAPABILITIES entry.
        let overridden =
            catalog.get_capabilities_for_model(Some("codebuddy-cn"), Some("glm-5.2"), None);
        assert_eq!(
            overridden.get("thinkingFormat"),
            Some(&Value::from("openai"))
        );
        let exact = catalog.get_capabilities_for_model(Some("unrelated"), Some("glm-5.2"), None);
        assert_eq!(exact.get("thinkingFormat"), Some(&Value::from("zai")));
        assert_eq!(
            exact.get("thinkingEffortSupported"),
            Some(&Value::Bool(true))
        );
        // provider override via the base name of a prefixed id.
        let prefixed =
            catalog.get_capabilities_for_model(Some("codex"), Some("sub/gpt-5.6-luna"), None);
        assert_eq!(prefixed.get("contextWindow"), Some(&Value::from(272_000)));
        // pattern: unknown claude id -> first matching rule (*claude*opus-5*, not *claude*).
        let pattern =
            catalog.get_capabilities_for_model(Some("x"), Some("acme-claude-opus-5-extra"), None);
        assert_eq!(
            pattern.get("thinkingFormat"),
            Some(&Value::from("claude-adaptive"))
        );
        assert_eq!(pattern.get("contextWindow"), Some(&Value::from(1_000_000)));
        assert_eq!(pattern.get("maxOutput"), Some(&Value::from(128_000)));
        // floor: no table, no pattern, no vision signal.
        let floor = catalog.get_capabilities_for_model(Some("x"), Some("totally-unknown-id"), None);
        assert_eq!(floor.get("vision"), Some(&Value::Bool(false)));
        assert_eq!(floor.get("tools"), Some(&Value::Bool(true)));
        assert_eq!(floor.get("contextWindow"), Some(&Value::from(200_000)));
        // floor + vision heuristic.
        let vision = catalog.get_capabilities_for_model(Some("x"), Some("acme-vl-9"), None);
        assert_eq!(vision.get("vision"), Some(&Value::Bool(true)));
        // exact model table entry.
        let kimi = catalog.get_capabilities_for_model(None, Some("kimi-k3"), None);
        assert_eq!(kimi.get("thinkingCanDisable"), Some(&Value::Bool(false)));
    }

    #[test]
    fn missing_and_empty_models_take_the_plain_floor() {
        let catalog = catalog();
        let default = &catalog.capabilities.default;
        for model in [None, Some("")] {
            let resolved = catalog.get_capabilities_for_model(Some("deepseek"), model, None);
            assert_eq!(json(&resolved), json(default));
            // No vision heuristic on the early return.
            assert_eq!(resolved.get("vision"), Some(&Value::Bool(false)));
        }
    }

    #[test]
    fn commandcode_path_covers_table_denylist_and_fixed_object() {
        let catalog = catalog();
        // provider-table entry short-circuits with no refine.
        let entry =
            catalog.get_capabilities_for_model(Some("commandcode"), Some("claude-haiku-5-5"), None);
        assert_eq!(
            entry.get("thinkingFormat"),
            Some(&Value::from("commandcode"))
        );
        assert_eq!(entry.get("vision"), Some(&Value::Bool(true)));
        // denylist: direct, base name, vendor-prefixed, uppercase, slash-prefixed.
        for model in [
            "deepseek/deepseek-v4-pro",
            "deepseek-v4-pro",
            "vendor/x/deepseek-v4-pro",
            "ZAI-ORG/GLM-5.2",
            "glm-5.2",
            "/glm-5.2",
            "qwen/qwen3.7-max",
        ] {
            for provider in COMMANDCODE_PROVIDERS {
                let resolved =
                    catalog.get_capabilities_for_model(Some(provider), Some(model), None);
                assert_eq!(
                    resolved.get("vision"),
                    Some(&Value::Bool(false)),
                    "{provider}/{model}"
                );
            }
        }
        // normal ids keep vision; fixed object keeps DEFAULT key order.
        let fixed = catalog.get_capabilities_for_model(Some("cmc"), Some("claude-opus-5"), None);
        assert_eq!(fixed.get("vision"), Some(&Value::Bool(true)));
        assert_eq!(fixed.get("contextWindow"), Some(&Value::from(1_000_000)));
        assert_eq!(fixed.get("maxOutput"), Some(&Value::from(200_000)));
        let expected_keys: Vec<String> = catalog.capabilities.default.keys().cloned().collect();
        let actual_keys: Vec<String> = fixed.keys().cloned().collect();
        assert_eq!(actual_keys, expected_keys);
    }

    #[test]
    fn merge_keeps_default_key_order_and_appends_new_keys() {
        let catalog = catalog();
        let resolved = catalog.get_capabilities_for_model(None, Some("gemini-4-hydrogen"), None);
        let expected_default: Vec<String> = catalog.capabilities.default.keys().cloned().collect();
        let actual: Vec<String> = resolved.keys().cloned().collect();
        assert!(actual.starts_with(&expected_default));
        assert_eq!(actual.last(), Some(&"longDecode".to_string()));
        assert_eq!(resolved.get("longDecode"), Some(&Value::Bool(true)));
        assert_eq!(
            resolved.get("thinkingCanDisable"),
            Some(&Value::Bool(false))
        );
    }

    #[test]
    fn vision_heuristic_and_not_vision_branches() {
        assert!(looks_like_vision_model(Some("qwen3-vl-plus")));
        assert!(looks_like_vision_model(Some("glm-4.6v-x")));
        assert!(looks_like_vision_model(Some("bar-2.5v-x")));
        assert!(looks_like_vision_model(Some("m-omni-9")));
        assert!(looks_like_vision_model(Some("llava-13b")));
        assert!(looks_like_vision_model(Some("internvl-2")));
        assert!(!looks_like_vision_model(Some("gpt-4v")));
        assert!(!looks_like_vision_model(Some("flux-dev")));
        assert!(!looks_like_vision_model(Some("text-embed-3")));
        assert!(!looks_like_vision_model(Some("tts-speaker")));
        assert!(!looks_like_vision_model(Some("audio-master")));
        assert!(!looks_like_vision_model(Some("nanobanana-pro")));
        assert!(!looks_like_vision_model(Some("gen3_image-x")));
        assert!(!looks_like_vision_model(None));
        assert!(!looks_like_vision_model(Some("")));
    }

    #[test]
    fn gemini4_detection_is_boundary_anchored() {
        assert!(is_gemini_4_model(Some("gemini-4")));
        assert!(is_gemini_4_model(Some("google/gemini-4-pro")));
        assert!(is_gemini_4_model(Some("GEMINI-4-hydrogen")));
        assert!(is_gemini_4_model(Some("gemini-4.")));
        assert!(is_gemini_4_model(Some("a/gemini-4")));
        assert!(!is_gemini_4_model(Some("gemini-40")));
        assert!(!is_gemini_4_model(Some("xgemini-4")));
        assert!(!is_gemini_4_model(Some("gemini-4x")));
        assert!(!is_gemini_4_model(Some("gemini-3-pro")));
        assert!(!is_gemini_4_model(None));
    }

    #[test]
    fn aggregate_unions_intersects_and_extremes() {
        let catalog = catalog();
        let combo: Vec<String> = ["gpt-image-1".to_owned(), "claude-opus-5".to_owned()].to_vec();
        let aggregate = catalog
            .aggregate_combo_capabilities(&combo, None, None, 0)
            .expect("aggregate");
        // imageOutput from gpt-image-1, the rest from claude-opus-5; tools intersect.
        assert_eq!(aggregate.get("imageOutput"), Some(&Value::Bool(true)));
        assert_eq!(aggregate.get("vision"), Some(&Value::Bool(true)));
        assert_eq!(aggregate.get("tools"), Some(&Value::Bool(false)));
        let opus =
            catalog.get_capabilities_for_model(Some("anthropic"), Some("claude-opus-5"), None);
        let image = catalog.get_capabilities_for_model(None, Some("gpt-image-1"), None);
        // JS takes reasoning fields from the FIRST model (gpt-image-1), not the union.
        assert_eq!(aggregate.get("reasoning"), image.get("reasoning"));
        assert_eq!(aggregate.get("thinkingFormat"), image.get("thinkingFormat"));
        assert_eq!(
            aggregate.get("thinkingCanDisable"),
            image.get("thinkingCanDisable")
        );
        assert_eq!(aggregate.get("thinkingRange"), image.get("thinkingRange"));
        // Second model still contributes the union flags and extremes.
        let min_window = image
            .get("contextWindow")
            .and_then(Value::as_i64)
            .unwrap_or(i64::MAX)
            .min(
                opus.get("contextWindow")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::MAX),
            );
        assert_eq!(
            aggregate.get("contextWindow"),
            Some(&Value::from(min_window))
        );
        // The second model still contributes the union flags and extremes.
        assert_eq!(opus.get("vision"), Some(&Value::Bool(true)));
        assert_ne!(aggregate.get("vision"), image.get("vision"));
        let keys: Vec<&str> = aggregate.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "vision",
                "pdf",
                "audioInput",
                "videoInput",
                "imageOutput",
                "audioOutput",
                "search",
                "tools",
                "reasoning",
                "thinkingFormat",
                "thinkingCanDisable",
                "thinkingRange",
                "contextWindow",
                "maxOutput"
            ]
        );
    }

    #[test]
    fn aggregate_nests_combos_and_guards_depth() {
        let catalog = catalog();
        let mut lookup = Map::new();
        lookup.insert(
            "nested".to_string(),
            serde_json::json!(["deepseek/deepseek-chat", "kimi/kimi-k3"]),
        );
        let combo: Vec<String> = ["nested".to_owned()].to_vec();
        let aggregate = catalog
            .aggregate_combo_capabilities(&combo, Some(&lookup), None, 0)
            .expect("aggregate");
        // Union: kimi's vision wins; reasoning fields come from the FIRST model
        // (deepseek-chat, pattern caps contextWindow-only -> DEFAULT thinking fields).
        assert_eq!(aggregate.get("vision"), Some(&Value::Bool(true)));
        let deepseek =
            catalog.get_capabilities_for_model(Some("deepseek"), Some("deepseek-chat"), None);
        assert_eq!(
            aggregate.get("thinkingFormat"),
            deepseek.get("thinkingFormat")
        );
        assert_eq!(
            aggregate.get("contextWindow"),
            deepseek.get("contextWindow")
        );
        // depth > 6 and empty inputs yield null.
        assert!(
            catalog
                .aggregate_combo_capabilities(&combo, Some(&lookup), None, 7)
                .is_none()
        );
        assert!(
            catalog
                .aggregate_combo_capabilities(&[], None, None, 0)
                .is_none()
        );
        // unknown nested name falls back to get(null, fullId) — minus thinkingEffortSupported,
        // which the JS aggregate never copies into its fresh result object. (Skip the key
        // rather than remove it: serde_json Map::remove is swap_remove and would reorder.)
        let missing: Vec<String> = ["no-such-combo".to_owned()].to_vec();
        let fallback = catalog
            .aggregate_combo_capabilities(&missing, Some(&lookup), None, 0)
            .expect("aggregate");
        let mut expected = Map::new();
        for (key, value) in catalog.get_capabilities_for_model(None, Some("no-such-combo"), None) {
            if key != "thinkingEffortSupported" {
                expected.insert(key, value);
            }
        }
        assert_eq!(json(&fallback), json(&expected));
    }

    #[test]
    fn resolve_caps_override_is_merged_over_local() {
        let catalog = catalog();
        let combo: Vec<String> = ["deepseek/deepseek-chat".to_owned()].to_vec();
        let override_caps = |full_id: &str| -> Option<Map<String, Value>> {
            if full_id == "deepseek/deepseek-chat" {
                let mut caps = Map::new();
                caps.insert("vision".to_string(), Value::Bool(true));
                caps.insert("brandNew".to_string(), Value::from(7));
                return Some(caps);
            }
            None
        };
        let aggregate = catalog
            .aggregate_combo_capabilities(&combo, None, Some(&override_caps), 0)
            .expect("aggregate");
        assert_eq!(aggregate.get("vision"), Some(&Value::Bool(true)));
        // JS aggregateComboCapabilities builds a fresh object with only its known keys, so the
        // resolver override's extra key never reaches the aggregate output.
        assert_eq!(aggregate.get("brandNew"), None);
        assert_eq!(aggregate.get("contextWindow"), Some(&Value::from(128_000)));
    }

    #[test]
    fn match_pattern_gaps_never_cross_a_line_terminator() {
        assert!(match_pattern("*claude*", "xclaude"));
        // `.` without the s flag never matches LF, CR, U+2028 or U+2029.
        for gap in ["\n", "\r", "\u{2028}", "\u{2029}"] {
            assert!(
                !match_pattern("*claude*", &format!("x{gap}claude")),
                "{gap:?}"
            );
            assert!(
                !match_pattern("*claude*", &format!("claude{gap}x")),
                "{gap:?}"
            );
        }
        // `hy3*` is `^hy3.*$`: its trailing gap may not cross one either.
        assert!(!match_pattern("hy3*", "hy3\u{2028}"));
        assert!(match_pattern("hy3*", "hy3"));
        // A literal segment may itself contain one.
        assert!(match_pattern("*a\nb*", "xa\nby"));
        assert!(!match_pattern("*a\nb*", "xa\nby\u{2028}z"));
    }

    #[test]
    fn match_pattern_handles_multi_byte_ids_and_folds_ascii_only() {
        // The last segment starts inside a multi-byte character: a plain mismatch or match,
        // never a panic on a `str` slice boundary.
        assert!(match_pattern("*o1*", "xo1文"));
        assert!(!match_pattern("*o1*", "x文oQé"));
        assert!(match_pattern("*glm-4*", "glm-4中文"));
        assert!(match_pattern("*中文*", "glm-4中文"));
        // Case folding is ASCII-only, as in the original without the u flag: a non-ASCII char
        // never equals an ASCII pattern char.
        assert!(!match_pattern("*kimi*", "\u{212A}imi-k3"));
        assert!(!match_pattern("*sonar*", "\u{17F}onar-pro"));
        assert!(!match_pattern("*kimi*", "k\u{131}mi-k3"));
        assert!(match_pattern("*kimi*", "KIMI-k3"));
    }

    #[test]
    fn object_prototype_keys_are_truthy_hits_that_spread_nothing() {
        let catalog = catalog();
        let default_json = json(&catalog.capabilities.default);
        // The commandcode table: a member hit returns DEFAULT, not the fixed commandcode object.
        for model in ["constructor", "x/toString", "valueOf"] {
            let hit = catalog.get_capabilities_for_model(Some("cmc"), Some(model), None);
            assert_eq!(json(&hit), default_json, "{model}");
        }
        // MODEL_CAPABILITIES: a member hit IS the exact entry (no pattern step) ...
        let hit = catalog.get_capabilities_for_model(None, Some("kimi/toString"), None);
        assert_eq!(json(&hit), default_json);
        // ... unlike a non-member id, which takes the kimi pattern.
        let pattern = catalog.get_capabilities_for_model(None, Some("kimi/other"), None);
        assert_eq!(pattern.get("thinkingFormat"), Some(&Value::from("kimi")));
        // An own provider table shadows nothing here: the member is still found.
        let own = catalog.get_capabilities_for_model(Some("codex"), Some("constructor"), None);
        assert_eq!(json(&own), default_json);
        // A provider that names a member: the function's members spread nothing ...
        for (provider, model) in [
            ("constructor", "length"),
            ("constructor", "prototype"),
            ("toString", "call"),
            ("__proto__", "__proto__"),
        ] {
            let hit = catalog.get_capabilities_for_model(Some(provider), Some(model), None);
            assert_eq!(json(&hit), default_json, "{provider}/{model}");
        }
        // ... `name` is a string, whose spread copies index properties first ...
        let named = catalog.get_capabilities_for_model(Some("toString"), Some("name"), None);
        let keys: Vec<String> = named.keys().cloned().collect();
        assert_eq!(keys[..8], ["0", "1", "2", "3", "4", "5", "6", "7"]);
        assert_eq!(named.get("0"), Some(&Value::from("t")));
        assert_eq!(
            keys[8..],
            catalog
                .capabilities
                .default
                .keys()
                .cloned()
                .collect::<Vec<_>>()
        );
        // ... and the falsy `length` of a method is no hit: the lookup moves on to the floor.
        let zero = catalog.get_capabilities_for_model(Some("toString"), Some("length"), None);
        assert_eq!(json(&zero), default_json);
    }

    #[test]
    fn aggregate_limits_follow_js_to_number() {
        let catalog = catalog();
        let combo: Vec<String> = ["openai/gpt-5.5", "anthropic/claude-opus-5"]
            .map(String::from)
            .to_vec();
        let run = |delta: Value| {
            let mut overrides = Map::new();
            overrides.insert("anthropic/claude-opus-5".to_string(), delta);
            let resolve =
                |full_id: &str| overrides.get(full_id).and_then(Value::as_object).cloned();
            catalog
                .aggregate_combo_capabilities(&combo, None, Some(&resolve), 0)
                .expect("aggregate")
        };
        // No override: static tables only (integral JSON numbers stay integral).
        let plain = catalog
            .aggregate_combo_capabilities(&combo, None, None, 0)
            .expect("aggregate");
        assert_eq!(plain.get("contextWindow"), Some(&Value::from(1_000_000)));
        assert_eq!(plain.get("maxOutput"), Some(&Value::from(128_000)));
        // A numeric string is a number; an integral double prints without a fraction part.
        let parsed = run(serde_json::json!({ "contextWindow": "0x4000", "maxOutput": 128000.0 }));
        assert_eq!(
            json(&parsed),
            json(&{
                let mut expected = plain.clone();
                expected.insert("contextWindow".into(), Value::from(16_384));
                expected
            })
        );
        // null is 0, an unparseable string is NaN (null in JSON), -0 prints as 0.
        let coerced = run(serde_json::json!({ "contextWindow": "-0", "maxOutput": "abc" }));
        assert_eq!(coerced.get("contextWindow"), Some(&Value::from(0)));
        assert_eq!(coerced.get("maxOutput"), Some(&Value::Null));
        let object = run(serde_json::json!({ "contextWindow": {} }));
        assert_eq!(object.get("contextWindow"), Some(&Value::Null));
        // Truthiness of the union/intersection flags follows JS, not the JSON type.
        assert_eq!(
            run(serde_json::json!({ "tools": 0 })).get("tools"),
            Some(&Value::Bool(false))
        );
        assert_eq!(
            run(serde_json::json!({ "tools": "0" })).get("tools"),
            Some(&Value::Bool(true))
        );
        assert_eq!(
            run(serde_json::json!({ "vision": "yes" })).get("vision"),
            Some(&Value::Bool(true))
        );
    }

    #[test]
    fn js_number_semantics_helpers() {
        assert_eq!(js_to_number(None), None);
        assert_eq!(js_to_number(Some(&Value::Null)), Some(0.0));
        assert_eq!(js_to_number(Some(&Value::Bool(true))), Some(1.0));
        assert_eq!(
            js_to_number(Some(&serde_json::json!(" 1e3 "))),
            Some(1000.0)
        );
        assert_eq!(js_to_number(Some(&serde_json::json!(""))), Some(0.0));
        assert_eq!(js_to_number(Some(&serde_json::json!("0b101"))), Some(5.0));
        assert_eq!(
            js_to_number(Some(&serde_json::json!("Infinity"))),
            Some(f64::INFINITY)
        );
        assert_eq!(
            js_to_number(Some(&serde_json::json!("-Infinity"))),
            Some(f64::NEG_INFINITY)
        );
        assert_eq!(js_to_number(Some(&serde_json::json!("inf"))), None);
        assert_eq!(js_to_number(Some(&serde_json::json!("nan"))), None);
        assert_eq!(js_to_number(Some(&serde_json::json!("128_000"))), None);
        assert_eq!(js_to_number(Some(&serde_json::json!([]))), Some(0.0));
        assert_eq!(
            js_to_number(Some(&serde_json::json!(["128000"]))),
            Some(128_000.0)
        );
        assert_eq!(js_to_number(Some(&serde_json::json!([1, 2]))), None);
        assert_eq!(js_number_value(f64::NAN), Value::Null);
        assert_eq!(js_number_value(-0.0), Value::from(0));
        assert_eq!(
            json(&Map::from_iter([("v".to_string(), js_number_value(1.5))])),
            r#"{"v":1.5}"#
        );
        assert_eq!(
            json(&Map::from_iter([("v".to_string(), js_number_value(2.0))])),
            r#"{"v":2}"#
        );
    }
}
