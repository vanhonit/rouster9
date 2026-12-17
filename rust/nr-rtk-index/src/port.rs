//! The Rust port of `open-sse/rtk/index.js`.

#![forbid(unsafe_code)]

/// `compressMessages` and its private helpers (`index.js:43-229`): a mutating export the bridge
/// refuses, ported here so the shared crate exposes it (`nr_xlate_shared::rtk_index::compress`).
pub mod compress;

use serde_json::Value;

fn js_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn strip_ansi(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\u{1b}' && i + 1 < chars.len() && chars[i + 1] == ']' {
            i += 2;
            while i < chars.len() {
                let done = chars[i] == '\u{7}'
                    || (chars[i] == '\u{1b}' && chars.get(i + 1) == Some(&'\\'));
                i += 1;
                if done {
                    if chars.get(i.wrapping_sub(1)) == Some(&'\u{1b}') {
                        i += 1;
                    }
                    break;
                }
            }
            continue;
        }
        if chars[i] == '\u{1b}' && i + 1 < chars.len() && chars[i + 1] == '[' {
            i += 2;
            while i < chars.len() {
                let c = chars[i];
                i += 1;
                if ('@'..='~').contains(&c) {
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

fn normalize_line(line: &str) -> String {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let line = line.rsplit_once('\r').map_or(line, |(_, tail)| tail);
    line.trim_end().to_owned()
}

/// Port of `normalizeToolResult` (`open-sse/rtk/index.js:20`).
pub fn normalize_tool_result(text: Value) -> Result<Value, String> {
    let Value::String(text) = text else {
        return Ok(text);
    };
    if js_len(&text) < 400 {
        return Ok(Value::String(text));
    }
    let mut out = if text.contains('\u{1b}') {
        strip_ansi(&text)
    } else {
        text.clone()
    };
    out = out
        .split('\n')
        .map(normalize_line)
        .collect::<Vec<_>>()
        .join("\n");
    if js_len(&out) < js_len(&text) {
        Ok(Value::String(out))
    } else {
        Ok(Value::String(text))
    }
}

fn js_fixed(value: f64, digits: usize) -> String {
    format!("{value:.digits$}")
}

/// Port of `formatRtkLog` (`open-sse/rtk/index.js:231`).
pub fn format_rtk_log(stats: Value) -> Result<Value, String> {
    let Value::Object(stats) = stats else {
        return Ok(Value::Null);
    };
    let Some(Value::Array(hits)) = stats.get("hits") else {
        return Ok(Value::Null);
    };
    if hits.is_empty() {
        return Ok(Value::Null);
    }
    let before = stats
        .get("bytesBefore")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let after = stats
        .get("bytesAfter")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let saved = before - after;
    let pct = if before > 0.0 {
        saved / before * 100.0
    } else {
        0.0
    };
    let mut filters = Vec::new();
    for hit in hits {
        let Some(filter) = hit.get("filter").and_then(Value::as_str) else {
            continue;
        };
        if !filters.contains(&filter) {
            filters.push(filter);
        }
    }
    let filter_text = filters.join(",");
    let saved_text = if saved.fract() == 0.0 {
        format!("{saved:.0}")
    } else {
        saved.to_string()
    };
    let before_text = if before.fract() == 0.0 {
        format!("{before:.0}")
    } else {
        before.to_string()
    };
    let line = format!(
        "[RTK] saved {saved_text}B / {before_text}B ({}%) via [{filter_text}] hits={}",
        js_fixed(pct, 1),
        hits.len()
    );
    Ok(Value::String(line))
}
