use serde_json::{Map, Value};

pub fn unicode_escape(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    for i in 0..bytes.len().saturating_sub(2) {
        if (bytes[i + 1] == b'p' || bytes[i + 1] == b'P') && bytes[i + 2] == b'{' {
            let mut count = 1;
            let mut j = i;
            while j > 0 && bytes[j - 1] == b'\\' {
                count += 1;
                j -= 1;
            }
            if count % 2 == 1 {
                return true;
            }
        }
    }
    false
}

/// Port of `hasLookaround` (`open-sse/utils/codexToolSchema.js:28`): a scan over the pattern
/// string, skipping escaped characters (`\x`) and character classes (`[...]`), reporting an
/// opening `(?=`, `(?!`, `(?<=` or `(?<!` outside them (`/^\(\?<?[=!]/` on the next four
/// characters, JS `.`/index semantics: all compared characters are ASCII, so a byte scan over
/// UTF-8 sees the same positions as the source's UTF-16 code-unit scan).
pub fn has_lookaround(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut in_character_class = false;
    let mut i = 0;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\\' {
            i += 1;
        } else if in_character_class {
            if byte == b']' {
                in_character_class = false;
            }
        } else if byte == b'[' {
            in_character_class = true;
        } else if byte == b'(' && is_lookaround_open(bytes, i) {
            return true;
        }
        i += 1;
    }
    false
}

/// `/^\(\?<?[=!]/.test(pattern.slice(i, i + 4))`: the four compared characters are ASCII, so
/// the anchored test on the slice is a direct read of the bytes at `i` (a shorter tail simply
/// fails the test, as the source's shorter slice does).
fn is_lookaround_open(bytes: &[u8], i: usize) -> bool {
    if bytes.get(i) != Some(&b'(') || bytes.get(i + 1) != Some(&b'?') {
        return false;
    }
    let mut j = i + 2;
    if bytes.get(j) == Some(&b'<') {
        j += 1;
    }
    matches!(bytes.get(j), Some(b'=' | b'!'))
}

#[expect(
    clippy::single_match,
    reason = "preserve explicit nested JS mutation branches"
)]
fn bump(removed: &mut Option<&mut Value>) {
    match removed.as_deref_mut() {
        Some(Value::Number(n)) => match n.as_u64() {
            Some(v) => *n = serde_json::Number::from(v + 1),
            None => {}
        },
        _ => {}
    }
}

pub fn strip(value: Value, removed: &mut Option<&mut Value>) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.into_iter().map(|v| strip(v, removed)).collect()),
        Value::Object(object) => strip_object(object, removed),
        other => other,
    }
}

#[expect(
    clippy::collapsible_if,
    reason = "property-map branch mirrors source order"
)]
fn strip_object(object: Map<String, Value>, removed: &mut Option<&mut Value>) -> Value {
    let mut out = Map::new();
    for (key, value) in object {
        if key == "pattern"
            && value
                .as_str()
                .is_some_and(|s| unicode_escape(s) || has_lookaround(s))
        {
            bump(removed);
            continue;
        }
        if key == "uniqueItems" {
            bump(removed);
            continue;
        }
        if matches!(key.as_str(), "default" | "enum") {
            out.insert(key, value);
            continue;
        }
        if matches!(key.as_str(), "properties" | "$defs" | "definitions") {
            if let Value::Object(map) = value {
                let mapped = map
                    .into_iter()
                    .map(|(k, v)| (k, strip(v, removed)))
                    .collect();
                out.insert(key, Value::Object(mapped));
                continue;
            }
        }
        out.insert(key, strip(value, removed));
    }
    Value::Object(out)
}
