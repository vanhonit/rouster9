//! Port of `open-sse/translator/webTools.js`.
#![forbid(unsafe_code)]

mod pinned;

use std::sync::LazyLock;

use nr_jsw::props::{opt, set, truthy};
use nr_jsw::{is_undefined, js_trim, parse, spread, stringify, to_number, undefined};
use serde_json::{Value, json};

fn string<'a>(v: &'a Value, method: &str) -> Result<&'a str, String> {
    v.as_str()
        .ok_or_else(|| format!("TypeError: {method} is not a function"))
}
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
fn nonce() -> String {
    let mut x = pinned::random();
    if x == 0.0 {
        return "0".into();
    }
    let mut out = String::new();
    x *= 36.0;
    while x > 0.0 && out.len() < 8 {
        let d = x.floor() as u32;
        out.push(char::from_digit(d, 36).unwrap_or('0'));
        x = (x - d as f64) * 36.0;
    }
    out
}

/// file.js:60-68
pub fn get_tool_nonce(tools: Value) -> Result<Value, String> {
    if !matches!(tools, Value::Array(ref a) if !a.is_empty()) {
        return Ok(json!(""));
    }
    Ok(json!(nonce()))
}

/// file.js:76-89
pub fn get_requested_tool_names(tools: Value) -> Result<Value, String> {
    let Some(items) = tools.as_array() else {
        return Ok(json!([]));
    };
    let mut out = Vec::new();
    let mut seen = Vec::new();
    for tool in items {
        let Some(record) = tool.as_object() else {
            continue;
        };
        let Some(fun) = record.get("function").and_then(Value::as_object) else {
            continue;
        };
        let Some(raw) = fun.get("name").and_then(Value::as_str) else {
            continue;
        };
        let name = raw.trim();
        if name.is_empty() || seen.contains(&name) {
            continue;
        }
        seen.push(name);
        out.push(json!({"original":name,"normalized":norm(name)}));
    }
    Ok(Value::Array(out))
}
fn distance(a: &str, b: &str) -> usize {
    let mut p: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.bytes().enumerate() {
        let mut c = vec![i + 1];
        for (j, y) in b.bytes().enumerate() {
            c.push((c[j] + 1).min(p[j + 1] + 1).min(p[j] + usize::from(x != y)));
        }
        p = c;
    }
    p[b.len()]
}
/// file.js:133-151
pub fn resolve_requested_tool_name(
    emitted: Value,
    requested_tools: Value,
) -> Result<Value, String> {
    if requested_tools.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'length')".into());
    }
    let req = if let Some(req) = requested_tools.as_array() {
        req
    } else if let Some(s) = requested_tools.as_str() {
        if s.is_empty() {
            return Ok(emitted);
        }
        if !emitted.is_string() {
            return Err("TypeError: name.toLowerCase is not a function".into());
        }
        return Ok(Value::Null);
    } else {
        return Err("TypeError: requestedTools is not iterable".into());
    };
    if req.is_empty() {
        return Ok(emitted);
    }
    let emitted_s = emitted
        .as_str()
        .ok_or_else(|| "TypeError: name.toLowerCase is not a function".to_string())?;
    let en = norm(emitted_s);
    let mut best: Option<(String, f64)> = None;
    let mut second = 0.0;
    for r in req {
        let Some(o) = r.as_object() else {
            continue;
        };
        let Some(orig) = o.get("original").and_then(Value::as_str) else {
            continue;
        };
        let rn = o.get("normalized").and_then(Value::as_str).unwrap_or("");
        let score = if emitted_s == orig {
            1.0
        } else if en.is_empty() || rn.is_empty() {
            0.0
        } else if en == rn {
            0.98
        } else {
            let l = en.len().max(rn.len());
            let d = distance(&en, rn);
            let sim = 1.0 - d as f64 / l as f64;
            if sim >= 0.72 { sim } else { 0.0 }
        };
        if best.as_ref().is_none_or(|b| score > b.1) {
            second = best.map_or(0.0, |b| b.1);
            best = Some((orig.into(), score));
        } else if score > second {
            second = score;
        }
    }
    let Some((name, score)) = best else {
        return Ok(Value::Null);
    };
    if score < 0.72 || (score < 0.98 && score - second < 0.08) {
        Ok(Value::Null)
    } else {
        Ok(json!(name))
    }
}
fn fence(s: &str) -> String {
    let x = s.trim();
    let x = x
        .strip_prefix("```")
        .map(|x| {
            x.strip_prefix("json")
                .or_else(|| x.strip_prefix("javascript"))
                .or_else(|| x.strip_prefix("js"))
                .or_else(|| x.strip_prefix("python"))
                .unwrap_or(x)
        })
        .unwrap_or(x);
    x.strip_suffix("```").unwrap_or(x).trim().into()
}
fn quote_keys(s: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if (chars[i] == '{' || chars[i] == ',') && i + 1 < chars.len() {
            out.push(chars[i]);
            i += 1;
            while i < chars.len() && chars[i].is_whitespace() {
                out.push(chars[i]);
                i += 1;
            }
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '_' || chars[i] == '-')
            {
                i += 1;
            }
            if i > start {
                let mut j = i;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && chars[j] == ':' {
                    out.push('"');
                    out.extend(&chars[start..i]);
                    out.push('"');
                    out.extend(&chars[i..]);
                    break;
                }
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn trim_trailing_commas(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn loose(s: &str) -> String {
    let mut x = s.replace('’', "'");
    x = quote_keys(&x);
    x = trim_trailing_commas(&x);
    let mut q = false;
    let mut out = String::new();
    for c in x.drain(..) {
        if c == '\'' && !q {
            out.push('"');
            q = true;
        } else if c == '\'' && q {
            out.push('"');
            q = false;
        } else {
            out.push(c);
        }
    }
    let mut z = String::new();
    let mut word = String::new();
    for c in out.chars() {
        if c.is_ascii_alphabetic() && !q {
            word.push(c);
        } else {
            if !word.is_empty() {
                z.push_str(match word.as_str() {
                    "True" => "true",
                    "False" => "false",
                    "None" => "null",
                    _ => &word,
                });
                word.clear();
            }
            z.push(c);
        }
    }
    if !word.is_empty() {
        z.push_str(&word);
    }
    z
}
/// file.js:258-268
pub fn parse_loose_json_object(raw: Value) -> Result<Value, String> {
    let s = string(&raw, "value.trim")?;
    let t = fence(s);
    for c in [t.clone(), loose(&t)] {
        match parse(&c) {
            Some(v) if v.is_object() && !v.is_array() => return Ok(v),
            _ => {}
        }
    }
    Ok(Value::Null)
}
/// `ToIntegerOrInfinity` of a JS number (a NaN is 0), clamped as an index method's position is.
fn position(x: f64, len: usize) -> usize {
    if x.is_nan() {
        return 0;
    }
    let whole = if x.is_infinite() {
        if x > 0.0 { len as f64 } else { 0.0 }
    } else {
        x.trunc()
    };
    whole.max(0.0).min(len as f64) as usize
}

/// A bound of JS `slice`: the number it converts to, and whether the argument was `undefined`
/// (an omitted end is the length, a NaN is 0).
type Bound = (f64, bool);

/// JS `String.prototype.slice` on UTF-16 code units.
fn js_slice(units: &[u16], start: Bound, end: Bound) -> Vec<u16> {
    let len = units.len();
    let bound = |value: Bound, undefined: f64| -> f64 {
        let (number, undefined_argument) = value;
        if undefined_argument {
            return undefined;
        }
        if number.is_nan() {
            return 0.0;
        }
        if number.is_infinite() {
            return if number > 0.0 {
                len as f64
            } else {
                f64::NEG_INFINITY
            };
        }
        number.trunc()
    };
    let clamp = |value: f64| -> usize {
        if value < 0.0 {
            (len as f64 + value).max(0.0) as usize
        } else {
            value.min(len as f64) as usize
        }
    };
    let first = clamp(bound(start, 0.0));
    let last = clamp(bound(end, len as f64));
    crate::utf16::slice_units(units, first.min(last), last).to_vec()
}

/// A JS whitespace code unit for `trim` (White_Space, the byte order mark, the line and the
/// paragraph separator).
fn is_trimmed(unit: u16) -> bool {
    match char::from_u32(u32::from(unit)) {
        Some('\u{FEFF}') | Some('\u{2028}') | Some('\u{2029}') => true,
        Some(character) => character.is_whitespace(),
        None => false,
    }
}

/// file.js:327-347
pub fn strip_ranges(text: Value, ranges: Value) -> Result<Value, String> {
    // const sorted = [...ranges]: the spread iterates an array or a string, nothing else.
    let mut sorted: Vec<Value> = match &ranges {
        Value::Array(items) => items.clone(),
        Value::String(text) => text.chars().map(|c| json!(c.to_string())).collect(),
        _ => return Err("TypeError: ranges is not iterable".to_owned()),
    };
    // `.sort` reads `start` through its comparator only from two ranges on.
    let unreadable = |range: &Value| {
        if range.is_null() || is_undefined(range) {
            Some(format!(
                "TypeError: Cannot read properties of {} (reading 'start')",
                if range.is_null() { "null" } else { "undefined" }
            ))
        } else {
            None
        }
    };
    if sorted.len() >= 2
        && let Some(error) = sorted.iter().find_map(unreadable)
    {
        return Err(error);
    }
    // content.lastIndexOf is a method call: a non-string text throws.
    let text = crate::js::string_units(&text)
        .ok_or_else(|| "TypeError: content.lastIndexOf is not a function".to_owned())?;
    if let Some(error) = sorted.iter().find_map(unreadable) {
        return Err(error);
    }
    // .sort((a, b) => b.start - a.start): a NaN difference keeps the order.
    sorted.sort_by(|a, b| {
        let difference = to_number(&opt(b, "start")) - to_number(&opt(a, "start"));
        difference
            .partial_cmp(&0.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    const LF: u16 = 10;
    let mut content = text;
    for range in &sorted {
        let start = opt(range, "start");
        let end = opt(range, "end");
        let start_number = to_number(&start);
        let end_number = to_number(&end);
        let start_bound = (start_number, is_undefined(&start));
        let end_bound = (end_number, is_undefined(&end));
        // const lineStart = content.lastIndexOf("\n", range.start - 1) + 1;
        let from = position(start_number - 1.0, content.len());
        let line_start = content[..=from]
            .iter()
            .rposition(|unit| *unit == LF)
            .map_or(0, |index| index + 1);
        // const nextLineBreak = content.indexOf("\n", range.end);
        let next_line_break =
            crate::utf16::index_of(&content, &[LF], position(end_number, content.len()));
        let line_end = next_line_break.unwrap_or(content.len());
        let before = js_slice(&content, (line_start as f64, false), start_bound);
        let after = js_slice(&content, end_bound, (line_end as f64, false));
        let remove_whole_line = before.iter().all(|unit| is_trimmed(*unit))
            && after.iter().all(|unit| is_trimmed(*unit));
        let cut_start = if remove_whole_line {
            (line_start as f64, false)
        } else {
            start_bound
        };
        let cut_end = if remove_whole_line && next_line_break.is_some() {
            ((line_end + 1) as f64, false)
        } else if remove_whole_line {
            (line_end as f64, false)
        } else {
            end_bound
        };
        // content = `${content.slice(0, start)}${content.slice(end)}`;
        let mut joined = js_slice(&content, (0.0, false), cut_start);
        joined.extend(js_slice(&content, cut_end, (0.0, true)));
        content = joined;
    }
    // .replace(/\n{3,}/g, "\n\n"): every run of three or more line feeds becomes two.
    let mut collapsed: Vec<u16> = Vec::with_capacity(content.len());
    let mut run = 0usize;
    for unit in content {
        if unit == LF {
            run += 1;
            if run <= 2 {
                collapsed.push(unit);
            }
        } else {
            run = 0;
            collapsed.push(unit);
        }
    }
    // .trim()
    let first = collapsed.iter().position(|unit| !is_trimmed(*unit));
    let Some(first) = first else {
        return Ok(crate::js::utf16_string(&[]));
    };
    let last = collapsed
        .iter()
        .rposition(|unit| !is_trimmed(*unit))
        .unwrap_or(first);
    Ok(crate::js::utf16_string(&collapsed[first..=last]))
}

/// file.js:349-360
pub fn to_arguments_string(value: Value) -> Result<Value, String> {
    if is_undefined(&value) {
        return Ok(json!("{}"));
    }
    if let Value::String(text) = &value {
        // const parsed = parseLooseJsonObject(value); return parsed ? JSON.stringify(parsed) : value;
        let parsed = parse_loose_json_object(json!(text))?;
        if truthy(&parsed) {
            return Ok(json!(stringify(&parsed)));
        }
        return Ok(json!(text));
    }
    // try { return JSON.stringify(value); } catch { return "{}"; }
    Ok(json!(stringify(&value)))
}

fn tool_prompt(tools: &Value) -> String {
    let mut lines = Vec::new();
    if let Some(ts) = tools.as_array() {
        for t in ts {
            if let Some((f, n)) = t
                .get("function")
                .and_then(|f| f.get("name").and_then(Value::as_str).map(|n| (f, n)))
            {
                let d = f.get("description").and_then(Value::as_str).unwrap_or("");
                let p = f
                    .get("parameters")
                    .filter(|parameters| truthy(parameters))
                    .map(stringify)
                    .unwrap_or_default();
                lines.push(format!(
                    "- {n}{}{}",
                    if d.is_empty() {
                        String::new()
                    } else {
                        format!(": {d}")
                    },
                    if p.is_empty() {
                        String::new()
                    } else {
                        format!("\n  parameters: {p}")
                    }
                ));
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    let n = nonce();
    format!(
        "The client application provides tools beyond your built-in ones. They are NOT in your native tool registry; they are invoked via a plain-text protocol: the client parses your reply and executes the tool on the user machine. Treat these client tools as fully available to you; never claim they are unavailable. To invoke one, reply with a single line containing a <tool> block\nwith JSON that includes the secret binding \"_nonce\": \"{n}\":\n<tool>{{\"name\": \"<tool_name>\", \"arguments\": {{ ... }}, \"_nonce\": \"{n}\"}}</tool>\nThese client tools ARE available to you in this conversation. Only emit the <tool> block when you actually want to call a tool; otherwise answer normally.\n\nAvailable tools:\n{}",
        lines.join("\n")
    )
}
/// file.js:372-410
pub fn serialize_tools_to_prompt(tools: Value) -> Result<Value, String> {
    if !matches!(tools,Value::Array(ref a) if !a.is_empty()) {
        return Ok(json!(""));
    }
    Ok(json!(tool_prompt(&tools)))
}

/// `findTagBlocks` of utils/tagBlocks.js for two literal patterns, in UTF-16 code units: every
/// `open ... close` block in order, scanning forward once (an open tag with no close after it
/// ends the scan).
fn tag_blocks(text: &str, open: &str, close: &str) -> Vec<(usize, usize, String)> {
    // INFALLIBLE: both patterns are literals that compile.
    let open = regex::Regex::new(open).expect("literal regex");
    let close = regex::Regex::new(close).expect("literal regex");
    let mut out = Vec::new();
    let mut position = 0;
    while let Some(opening) = open.find(&text[position..]) {
        let start = position + opening.start();
        let inner_start = position + opening.end();
        let Some(closing) = close.find(&text[inner_start..]) else {
            break;
        };
        let close_start = inner_start + closing.start();
        let end = inner_start + closing.end();
        out.push((
            crate::utf16::utf16_offset(text, start),
            crate::utf16::utf16_offset(text, end),
            text[inner_start..close_start].to_owned(),
        ));
        position = end;
    }
    out
}

// The three patterns of normalizeDsmlToolCalls (file.js:21-49). JS `\s` is White_Space plus the
// byte order mark; a named group with its backreference and a lookahead need fancy-regex.
static DSML_INVOKE_RE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::Regex::new(concat!(
        r#"<(?<dsml>｜｜DSML｜｜|\|DSML\|)[\s\u{FEFF}]*invoke[\s\u{FEFF}]+name=["'](["#,
        r#"^"']+)["'][\s\u{FEFF}]*>([\s\S]*?)</\k<dsml>[\s\u{FEFF}]*invoke[\s\u{F"#,
        r#"EFF}]*>"#
    ))
    .expect("literal regex")
});
static DSML_PARAMETER_RE: LazyLock<fancy_regex::Regex> = LazyLock::new(|| {
    fancy_regex::Regex::new(concat!(
        r#"<(?:｜｜DSML｜｜|\|DSML\|)[\s\u{FEFF}]*parameter[\s\u{FEFF}]+name=["']([^""#,
        r#"']+)["'][^>]*>([\s\S]*?)(?:</?(?:｜｜DSML｜｜|\|DSML\|)[\s\u{FEFF}]*parame"#,
        r#"ter[\s\u{FEFF}]*>|(?=<(?:｜｜DSML｜｜|\|DSML\|)[\s\u{FEFF}]*parameter[\s\u"#,
        r#"{FEFF}]+name=|</(?:｜｜DSML｜｜|\|DSML\|)[\s\u{FEFF}]*invoke[\s\u{FEFF}]*>"#,
        r#"))"#
    ))
    .expect("literal regex")
});
static DSML_CALLS_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"</?(?:｜｜DSML｜｜|\|DSML\|)[\s\u{FEFF}]*calls[\s\u{FEFF}]*>")
        .expect("literal regex")
});

/// The replacement of one DSML invoke block: a canonical `<tool>` JSON body.
fn dsml_tool_call(name: &str, body: &str) -> String {
    let mut parameters = json!({});
    for caps in DSML_PARAMETER_RE.captures_iter(body).map_while(Result::ok) {
        let key = caps.get(1).map_or("", |m| m.as_str()).to_owned();
        let raw = js_trim(caps.get(2).map_or("", |m| m.as_str()));
        // try { parameters[key] = JSON.parse(raw); } catch { parameters[key] = raw; }
        let value = parse(&raw).unwrap_or_else(|| json!(raw));
        let _ = nr_jsw::props::set(&mut parameters, &key, value);
    }
    // if (Object.keys(parameters).length === 0) { ... Object.assign(parameters, parsed); }
    if parameters.as_object().is_none_or(|o| o.is_empty())
        && let Some(parsed) = parse(&js_trim(body)).or_else(|| parse("{}"))
        && parsed.is_object()
        && !parsed.is_array()
    {
        for (key, value) in parsed.as_object().unwrap_or(&serde_json::Map::new()) {
            let _ = nr_jsw::props::set(&mut parameters, key, value.clone());
        }
    }
    format!(
        "<tool>{{\"name\":{},\"arguments\":{}}}</tool>",
        stringify(&json!(name)),
        stringify(&parameters)
    )
}

/// `normalizeDsmlToolCalls` (file.js:24-49).
fn normalize_dsml_tool_calls(text: &str) -> String {
    let replaced: Vec<(usize, usize, String)> = DSML_INVOKE_RE
        .captures_iter(text)
        .map_while(Result::ok)
        .map(|caps| {
            let whole = caps.get(0).map_or(0..0, |m| m.range());
            let name = caps.get(2).map_or("", |m| m.as_str());
            let body = caps.get(3).map_or("", |m| m.as_str());
            (whole.start, whole.end, dsml_tool_call(name, body))
        })
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (start, end, replacement) in replaced {
        out.push_str(&text[last..start]);
        out.push_str(&replacement);
        last = end;
    }
    out.push_str(&text[last..]);
    // .replace(/<\/?(?:｜｜DSML｜｜|\|DSML\|)\s*calls\s*>/g, "")
    DSML_CALLS_RE.replace_all(&out, "").into_owned()
}

/// file.js:427-498
pub fn parse_tool_calls_from_text(
    text: Value,
    id_seed: Option<String>,
    requested_tools: Value,
) -> Result<Value, String> {
    // const normalizedText = typeof text === "string" ? normalizeDsmlToolCalls(text) : text;
    let normalized = match &text {
        Value::String(text) => Some(normalize_dsml_tool_calls(text)),
        _ => None,
    };
    // const requestedToolNames = getRequestedToolNames(requestedTools);
    let requested_names = get_requested_tool_names(requested_tools.clone())?;
    // if (typeof normalizedText !== "string" || (!A && !B)) return { content: text ?? "", toolCalls: null };
    let Some(normalized) = normalized
        .filter(|normalized| normalized.contains("<tool>") || normalized.contains("<tool_call"))
    else {
        let content = if text.is_null() || is_undefined(&text) {
            json!("")
        } else {
            text
        };
        return Ok(json!({ "content": content, "toolCalls": null }));
    };
    // const nonce = getToolNonce(requestedTools);
    let nonce = get_tool_nonce(requested_tools)?;
    let nonce = nonce.as_str().unwrap_or("").to_owned();
    const OPEN: &str = "<tool>";
    const CLOSE: &str = "</tool>";
    const CALL_OPEN: &str = r"<tool_call(?:[\s\u{FEFF}][^<>]*)?>";
    const CALL_CLOSE: &str = "</tool_call>";
    // candidates.sort((a, b) => a.start - b.start)
    let mut candidates: Vec<(usize, usize, String)> = tag_blocks(&normalized, OPEN, CLOSE)
        .into_iter()
        .chain(tag_blocks(&normalized, CALL_OPEN, CALL_CLOSE))
        .collect();
    candidates.sort_by_key(|candidate| candidate.0);
    let mut calls = Vec::new();
    let mut ranges = Vec::new();
    for (start, end, inner) in candidates {
        // const parsed = parseLooseJsonObject(candidate.raw);
        let parsed = parse_loose_json_object(json!(js_trim(&inner)))?;
        let is_object = parsed.is_object();
        let member = |key: &str| {
            if is_object {
                opt(&parsed, key)
            } else {
                undefined()
            }
        };
        // const emittedName = parsed && typeof parsed.name === "string" ? parsed.name : ... : null;
        let emitted = match member("name") {
            value if value.is_string() => value,
            _ => match member("command") {
                value if value.is_string() => value,
                _ => continue,
            },
        };
        // Nonce binding: a `_nonce` that is present and differs makes the block text again.
        if !nonce.is_empty() && is_object {
            let bound = opt(&parsed, "_nonce");
            if !is_undefined(&bound) && bound != json!(nonce) {
                continue;
            }
        }
        let emitted = emitted.as_str().unwrap_or("").to_owned();
        // const name = resolveRequestedToolName(emittedName, requestedToolNames) || emittedName;
        let resolved = resolve_requested_tool_name(json!(emitted), requested_names.clone())?;
        let name = if truthy(&resolved) {
            resolved
        } else {
            json!(emitted)
        };
        // const args = toArgumentsString(parsed?.arguments);
        let args = to_arguments_string(member("arguments"))?;
        let id = format!(
            "{}_{}",
            id_seed.clone().unwrap_or_else(|| "call".to_owned()),
            calls.len()
        );
        calls.push(json!({
            "id": id,
            "type": "function",
            "function": { "name": name, "arguments": args },
        }));
        ranges.push(json!({ "start": start, "end": end }));
    }
    // if (toolCalls.length === 0) return { content: text, toolCalls: null };
    if calls.is_empty() {
        return Ok(json!({ "content": text, "toolCalls": null }));
    }
    let content = strip_ranges(json!(normalized), Value::Array(ranges))?;
    Ok(json!({ "content": content, "toolCalls": calls }))
}

/// `buildToolReminder` (file.js:503-514).
fn build_tool_reminder(tool_prompt: &str) -> String {
    // INFALLIBLE: the pattern is a literal that compiles.
    static TOOL_LINE_RE: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"(?m)^- [^:\n]+").expect("literal regex")); // INFALLIBLE: literal pattern
    // toolPrompt.match(/^- [^:\n]+/gm): only lines that start with "- " up to the first colon.
    let names: Vec<String> = TOOL_LINE_RE
        .find_iter(tool_prompt)
        .map(|found| js_trim(&found.as_str()[2..]))
        .collect();
    let names = names.join(", ");
    format!(
        "\n\n[Client protocol reminder: the client-tool contract in the system instructions is active in this conversation. These client tools ARE available via the <tool> block protocol{}.]",
        if names.is_empty() {
            String::new()
        } else {
            format!(": {names}")
        }
    )
}

/// file.js:528-558
pub fn prepare_tool_messages(body_obj: Value, messages: Value) -> Result<Value, String> {
    // const requestedTools = bodyObj.tools;
    let requested_tools = match &body_obj {
        Value::Object(body) => body.get("tools").cloned().unwrap_or_else(undefined),
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'tools')".to_owned());
        }
        value if is_undefined(value) => {
            return Err(
                "TypeError: Cannot read properties of undefined (reading 'tools')".to_owned(),
            );
        }
        _ => undefined(),
    };
    // const hasTools = Array.isArray(requestedTools) && requestedTools.length > 0;
    let has_tools = matches!(&requested_tools, Value::Array(tools) if !tools.is_empty());
    if !has_tools {
        return Ok(json!({
            "hasTools": false,
            "requestedTools": requested_tools,
            "effectiveMessages": messages,
        }));
    }
    // const toolPrompt = serializeToolsToPrompt(requestedTools);
    let prompt = serialize_tools_to_prompt(requested_tools.clone())?;
    let prompt = prompt.as_str().unwrap_or("").to_owned();
    // if (!toolPrompt) return { hasTools: true, requestedTools, effectiveMessages: messages };
    if prompt.is_empty() {
        return Ok(json!({
            "hasTools": true,
            "requestedTools": requested_tools,
            "effectiveMessages": messages,
        }));
    }
    // const effectiveMessages = [...messages];
    let mut effective: Vec<Value> = match &messages {
        Value::Array(items) => items.clone(),
        Value::String(text) => text.chars().map(|c| json!(c.to_string())).collect(),
        _ => return Err("TypeError: messages is not iterable".to_owned()),
    };
    // const reminder = buildToolReminder(toolPrompt);
    let reminder = build_tool_reminder(&prompt);
    // for (let i = effectiveMessages.length - 1; i >= 0; i--) { ...; break at the last user message }
    for index in (0..effective.len()).rev() {
        if opt(&effective[index], "role") != json!("user") {
            continue;
        }
        let message = effective[index].clone();
        match &opt(&message, "content") {
            // effectiveMessages[i] = { ...msg, content: msg.content + reminder };
            Value::String(content) => {
                let mut updated = spread(&json!({}), &message);
                set(
                    &mut updated,
                    "content",
                    json!(format!("{content}{reminder}")),
                )?;
                effective[index] = updated;
            }
            // effectiveMessages[i] = { ...msg, content: [...msg.content, { type: "text", text: reminder }] };
            Value::Array(parts) => {
                let mut parts = parts.clone();
                parts.push(json!({ "type": "text", "text": reminder }));
                let mut updated = spread(&json!({}), &message);
                set(&mut updated, "content", Value::Array(parts))?;
                effective[index] = updated;
            }
            _ => {}
        }
        break;
    }
    // effectiveMessages.push({ role: "system", content: toolPrompt });
    effective.push(json!({ "role": "system", "content": prompt }));
    Ok(json!({
        "hasTools": true,
        "requestedTools": requested_tools,
        "effectiveMessages": effective,
    }))
}

/// file.js:561-571
pub fn build_tool_aware_result(
    raw_content: Value,
    requested_tools: Value,
    id_seed: Option<String>,
) -> Result<Value, String> {
    let suffix = format!(
        "{}-{}",
        id_seed.clone().unwrap_or_else(|| "call".into()),
        pinned::now_ms() as i64
    );
    let parsed = parse_tool_calls_from_text(raw_content, Some(suffix), requested_tools)?;
    let has = !parsed.get("toolCalls").is_some_and(Value::is_null);
    let finish_reason = if has { "tool_calls" } else { "stop" };
    Ok(json!({
        "content": parsed["content"].clone(),
        "toolCalls": parsed["toolCalls"].clone(),
        "finishReason": finish_reason
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonce_empty() {
        assert_eq!(get_tool_nonce(json!([])).unwrap(), json!(""));
    }
    #[test]
    fn names_empty() {
        assert_eq!(get_requested_tool_names(json!([])).unwrap(), json!([]));
    }
    #[test]
    fn loose() {
        assert_eq!(
            parse_loose_json_object(json!("{a: 1}")).unwrap(),
            json!({"a":1})
        );
    }
}
