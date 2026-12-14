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
        if key == "pattern" && value.as_str().is_some_and(unicode_escape) {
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
