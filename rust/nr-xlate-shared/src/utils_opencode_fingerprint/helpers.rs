//! JS rules of `opencodeFingerprint.js`: a `Map` carried as the marker `{"$map": [[k, v], ...]}`,
//! an object spread, and the tool shapes the source reads.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

use nr_jsw::props::{is_und, opt, set, truthy, und};

/// The entries of a value, in order, when it is a `Map` (the marker object).
pub fn map_pairs(v: &Value) -> Option<Vec<(Value, Value)>> {
    let object = v.as_object()?;
    if object.len() != 1 {
        return None;
    }
    let pairs = object.get("$map")?.as_array()?;
    Some(
        pairs
            .iter()
            .map(|pair| {
                let items = pair.as_array().cloned().unwrap_or_default();
                (
                    items.first().cloned().unwrap_or_else(und),
                    items.get(1).cloned().unwrap_or_else(und),
                )
            })
            .collect(),
    )
}

/// A `Map` as the bindings carry it.
pub fn map_of(pairs: &[(Value, Value)]) -> Value {
    json!({"$map": pairs.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>()})
}

/// `map.set(key, value)`: a re-set keeps the key's position.
pub fn map_set(pairs: &mut Vec<(Value, Value)>, key: Value, value: Value) {
    match pairs.iter_mut().find(|(k, _)| *k == key) {
        Some(slot) => slot.1 = value,
        None => pairs.push((key, value)),
    }
}

pub fn map_has(pairs: &[(Value, Value)], key: &Value) -> bool {
    pairs.iter().any(|(k, _)| k == key)
}

pub fn map_get(pairs: &[(Value, Value)], key: &Value) -> Value {
    pairs
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
        .unwrap_or_else(und)
}

/// `map?.size` as a truth test: the entry count for a Map, the `size` property otherwise.
pub fn map_size_truthy(v: &Value) -> bool {
    match map_pairs(v) {
        Some(pairs) => !pairs.is_empty(),
        None => truthy(&opt(v, "size")),
    }
}

/// `v !== null && typeof v === "object" && !Array.isArray(v)`.
pub fn is_plain_object(v: &Value) -> bool {
    matches!(v, Value::Object(_)) && !is_und(v)
}

/// `v && typeof v === "object"` (an array is an object).
pub fn is_object_like(v: &Value) -> bool {
    truthy(v) && matches!(v, Value::Object(_) | Value::Array(_))
}

/// `{ ...src }`: the own enumerable properties in JS order (nothing for a primitive).
pub fn spread_obj(src: &Value) -> Value {
    if is_plain_object(src) || src.is_array() {
        nr_jsw::spread(&json!({}), src)
    } else {
        json!({})
    }
}

/// `{ ...base, key: value }`.
pub fn with_key(base: &Value, key: &str, value: Value) -> Value {
    let mut out = spread_obj(base);
    let _ = set(&mut out, key, value);
    out
}

/// `{ ...base, key: { ...inner, inner_key: value } }`.
pub fn with_nested(base: &Value, key: &str, inner: &Value, inner_key: &str, value: Value) -> Value {
    with_key(base, key, with_key(inner, inner_key, value))
}

/// `chatFunctionOf(tool)` (line 90): `tool?.function` when it is a plain object, else `null`.
pub fn chat_function_of(tool: &Value) -> Value {
    let f = opt(tool, "function");
    if is_plain_object(&f) { f } else { Value::Null }
}

/// `toolNameOf(tool)` (line 80).
pub fn tool_name_of(tool: &Value) -> String {
    if !is_plain_object(tool) {
        return String::new();
    }
    if let Value::String(name) = opt(tool, "name") {
        let trimmed = nr_jsw::js_trim(&name);
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    let f = opt(tool, "function");
    if is_plain_object(&f)
        && let Value::String(name) = opt(&f, "name")
    {
        return nr_jsw::js_trim(&name);
    }
    String::new()
}

/// `GATED_TOOL_NAME_RE.test(name)`: `/terminal/i`, ASCII-only case folding (no `u` flag).
pub fn gated(name: &str) -> bool {
    let needle = nr_xlate_consts::GATED_TOOL_NAME_RE::PATTERN.as_bytes();
    name.as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        chat_function_of, gated, is_plain_object, map_get, map_has, map_of, map_pairs, map_set,
        map_size_truthy, spread_obj, tool_name_of, with_key, with_nested,
    };

    #[test]
    fn a_map_round_trips_through_its_marker_and_keeps_order() {
        let mut pairs = vec![(json!("a"), json!("x")), (json!("b"), json!("y"))];
        map_set(&mut pairs, json!("a"), json!("z"));
        let marker = map_of(&pairs);
        assert_eq!(marker, json!({"$map": [["a", "z"], ["b", "y"]]}));
        assert!(map_has(&pairs, &json!("b")));
        assert_eq!(map_get(&pairs, &json!("c")), nr_jsw::undefined());
        assert_eq!(map_pairs(&marker).map(|p| p.len()), Some(2));
        assert!(map_size_truthy(&marker));
        assert!(!map_size_truthy(&json!({"$map": []})));
        assert!(map_size_truthy(&json!({"size": 2})));
    }

    #[test]
    fn tool_names_come_from_either_shape() {
        assert_eq!(tool_name_of(&json!({"name": " Read "})), "Read");
        assert_eq!(
            tool_name_of(&json!({"function": {"name": "shell"}})),
            "shell"
        );
        assert_eq!(tool_name_of(&json!(["read"])), "");
        assert_eq!(tool_name_of(&json!({"name": 5})), "");
        assert_eq!(chat_function_of(&json!({"function": [1]})), json!(null));
        assert!(is_plain_object(&json!({})) && !is_plain_object(&json!([])));
    }

    #[test]
    fn spreads_replace_a_key_in_place_and_add_a_new_one_at_the_end() {
        let out = with_key(&json!({"b": 1, "a": 2}), "b", json!(9));
        assert_eq!(out, json!({"b": 9, "a": 2}));
        let keys: Vec<String> = out
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        assert_eq!(keys, vec!["b".to_string(), "a".to_string()]);
        assert_eq!(
            with_nested(
                &json!({"function": {"name": "n", "x": 1}}),
                "function",
                &json!({"name": "n", "x": 1}),
                "name",
                json!("m")
            ),
            json!({"function": {"name": "m", "x": 1}})
        );
        assert_eq!(spread_obj(&json!(5)), json!({}));
    }

    #[test]
    fn the_gated_name_test_folds_case_ascii_only() {
        assert!(gated("Terminal"));
        assert!(gated("my-terminal-tool"));
        assert!(!gated("termina"));
    }
}
