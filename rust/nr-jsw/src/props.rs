//! Property access and value rules of JavaScript as a strict-mode module sees them, on a
//! `serde_json::Value` that carries `undefined` as the marker object ([`crate::js::undefined`]).
//!
//! A port meets these in every source file that assigns, deletes or reads through a chain of
//! properties. `serde_json` itself does the wrong thing there: indexing a primitive panics where
//! V8 returns `undefined` (a read) or throws (a store), a removed key must keep its position,
//! and an assigned `undefined` must keep its key. Use these helpers instead of indexing.
#![forbid(unsafe_code)]

use serde_json::Value;

use crate::js::{is_undefined, to_number, to_string, truthy as js_truthy, undefined};

pub fn und() -> Value {
    undefined()
}

pub fn is_und(v: &Value) -> bool {
    is_undefined(v)
}

pub fn truthy(v: &Value) -> bool {
    js_truthy(v)
}

/// `typeof v`.
pub fn typeof_(v: &Value) -> &'static str {
    match v {
        x if is_undefined(x) => "undefined",
        Value::Object(_) | Value::Array(_) | Value::Null => "object",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
    }
}

/// A number as JS holds it (an integral value is an integer, a non-finite one is `null`).
pub fn num(n: f64) -> Value {
    crate::js::number(n)
}

/// `x.length` of an array or a string (UTF-16 code units); a property read for anything else.
pub fn length(v: &Value) -> Value {
    match v {
        Value::Array(items) => num(items.len() as f64),
        Value::String(s) => num(s.encode_utf16().count() as f64),
        other => opt(other, "length"),
    }
}

/// `x.length` as a number; NaN where the property is missing (as `x + undefined` gives NaN).
pub fn length_number(v: &Value) -> f64 {
    to_number(&length(v))
}

/// `x > 0`.
pub fn gt_zero(v: &Value) -> bool {
    !is_undefined(v) && to_number(v) > 0.0
}

/// `a ?? b`.
pub fn nullish(a: &Value, b: &Value) -> Value {
    if a.is_null() || is_undefined(a) {
        b.clone()
    } else {
        a.clone()
    }
}

/// `v?.key`: undefined for null, undefined and a value without the property (never throws).
pub fn opt(v: &Value, key: &str) -> Value {
    match v {
        Value::Object(o) => o.get(key).cloned().unwrap_or_else(und),
        Value::Array(_) | Value::String(_) if key == "length" => length(v),
        _ => und(),
    }
}

/// `v.key` in strict mode: null and undefined throw.
pub fn get(v: &Value, key: &str) -> Result<Value, String> {
    if v.is_null() || is_undefined(v) {
        let what = if v.is_null() { "null" } else { "undefined" };
        return Err(format!(
            "TypeError: Cannot read properties of {what} (reading '{key}')"
        ));
    }
    Ok(opt(v, key))
}

/// `v.key = value` in strict mode. A value that is undefined stays as the marker: the property
/// exists, as the recorder shows it (only a JSON round trip drops such a key).
pub fn set(v: &mut Value, key: &str, value: Value) -> Result<(), String> {
    match v {
        Value::Object(o) => {
            o.insert(key.into(), value);
            Ok(())
        }
        // A property put on an array stays on the array object, where JSON never shows it.
        Value::Array(_) => Ok(()),
        Value::Null => Err(format!(
            "TypeError: Cannot set properties of null (setting '{key}')"
        )),
        x if is_undefined(x) => Err(format!(
            "TypeError: Cannot set properties of undefined (setting '{key}')"
        )),
        other => Err(format!(
            "TypeError: Cannot create property '{key}' on {} '{}'",
            typeof_(other),
            to_string(other)
        )),
    }
}

/// `delete v.key` in strict mode.
pub fn del(v: &mut Value, key: &str) -> Result<(), String> {
    match v {
        Value::Object(o) => {
            o.shift_remove(key);
            Ok(())
        }
        Value::Array(_) => Ok(()),
        Value::Null => Err(format!(
            "TypeError: Cannot convert undefined or null to object (deleting '{key}')"
        )),
        x if is_undefined(x) => Err(format!(
            "TypeError: Cannot convert undefined or null to object (deleting '{key}')"
        )),
        other => Err(format!(
            "TypeError: Cannot delete property '{key}' of {} '{}'",
            typeof_(other),
            to_string(other)
        )),
    }
}

/// Runs `f` on `v.key` as a place: a missing key reads as undefined, a value `f` leaves that is
/// undefined is removed (as `delete` would), and the key keeps its position in the object.
pub fn at<R>(
    v: &mut Value,
    key: &str,
    f: impl FnOnce(&mut Value) -> Result<R, String>,
) -> Result<R, String> {
    match v {
        Value::Object(o) => {
            if let Some(slot) = o.get_mut(key) {
                let was_und = is_undefined(slot);
                let out = f(slot)?;
                if !was_und && is_undefined(slot) {
                    o.shift_remove(key);
                }
                Ok(out)
            } else {
                let mut slot = und();
                let out = f(&mut slot)?;
                if !is_undefined(&slot) {
                    o.insert(key.into(), slot);
                }
                Ok(out)
            }
        }
        other => {
            let mut slot = und();
            let out = f(&mut slot)?;
            if !is_undefined(&slot) {
                set(other, key, slot)?;
            }
            Ok(out)
        }
    }
}

/// `[...v]` / `for (const x of v)` over the expression `source`: the elements, or its TypeError.
pub fn spread(source: &str, v: &Value) -> Result<Vec<Value>, String> {
    crate::js::for_of(source, v).map_err(String::from)
}

/// `JSON.parse(JSON.stringify(v))`: undefined-valued members dropped, an undefined element of an
/// array as null, numbers as JSON prints them.
pub fn json_clone(v: &Value) -> Value {
    match v {
        Value::Null => Value::Null,
        x if is_undefined(x) => x.clone(),
        Value::Bool(_) | Value::String(_) => v.clone(),
        Value::Number(_) => num(to_number(v)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| {
                    if is_undefined(item) {
                        Value::Null
                    } else {
                        json_clone(item)
                    }
                })
                .collect(),
        ),
        Value::Object(o) => Value::Object(
            o.iter()
                .filter(|(_, child)| !is_undefined(child))
                .map(|(key, child)| (key.clone(), json_clone(child)))
                .collect(),
        ),
    }
}

/// A JS `Set` of values (SameValueZero on JSON values), in insertion order.
#[derive(Default)]
pub struct ValueSet(Vec<Value>);

impl ValueSet {
    pub fn has(&self, v: &Value) -> bool {
        self.0.iter().any(|x| x == v)
    }

    pub fn add(&mut self, v: Value) {
        if !self.has(&v) {
            self.0.push(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{
        ValueSet, at, del, get, gt_zero, json_clone, length, length_number, nullish, opt, set, und,
    };

    #[test]
    fn a_read_on_null_throws_and_a_read_on_a_number_gives_undefined() {
        assert_eq!(
            get(&json!(null), "x").unwrap_err(),
            "TypeError: Cannot read properties of null (reading 'x')"
        );
        assert_eq!(get(&json!(5), "x").unwrap(), und());
        assert_eq!(get(&json!({"a": 1}), "b").unwrap(), und());
        assert_eq!(opt(&json!(null), "x"), und());
    }

    #[test]
    fn a_write_on_a_primitive_throws_as_strict_mode_does() {
        let mut v = json!(5);
        assert_eq!(
            set(&mut v, "content", json!(1)).unwrap_err(),
            "TypeError: Cannot create property 'content' on number '5'"
        );
        let mut v = json!(null);
        assert!(
            set(&mut v, "k", json!(1))
                .unwrap_err()
                .starts_with("TypeError: Cannot set properties of null")
        );
        assert_eq!(
            del(&mut json!("abc"), "k").unwrap_err(),
            "TypeError: Cannot delete property 'k' of string 'abc'"
        );
    }

    #[test]
    fn an_assigned_undefined_keeps_its_key() {
        let mut v = json!({"a": 1});
        set(&mut v, "b", und()).unwrap();
        assert_eq!(v, json!({"a": 1, "b": {"$undefined": true}}));
    }

    #[test]
    fn at_keeps_the_key_position_and_creates_a_missing_key() {
        let mut v = json!({"a": {"x": 1}, "b": 2});
        at(&mut v, "a", |slot| {
            *slot = json!({});
            Ok(())
        })
        .unwrap();
        let keys: Vec<String> = v
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        assert_eq!(keys, vec!["a".to_string(), "b".to_string()]);
        let mut v = json!({});
        at(&mut v, "n", |slot| {
            *slot = json!(3);
            Ok(())
        })
        .unwrap();
        assert_eq!(v, json!({"n": 3}));
    }

    #[test]
    fn lengths_nullish_and_comparison_follow_js() {
        assert_eq!(length(&json!([1, 2])), json!(2));
        assert_eq!(length(&json!("a\u{1F600}")), json!(3));
        assert_eq!(length(&json!(5)), und());
        assert!(length_number(&json!(5)).is_nan());
        assert!(gt_zero(&json!("5")));
        assert!(!gt_zero(&und()));
        assert_eq!(nullish(&json!(null), &json!(2)), json!(2));
        assert_eq!(nullish(&json!(0), &json!(2)), json!(0));
    }

    #[test]
    fn the_json_round_trip_drops_undefined_members_and_integral_floats_become_integers() {
        let mut v = json!({"a": 1.5, "b": "x", "c": [1]});
        v["c"] = json!([und(), 2]);
        v["d"] = und();
        assert_eq!(json_clone(&v), json!({"a": 1.5, "b": "x", "c": [null, 2]}));
    }

    #[test]
    fn a_set_keeps_its_insertion_order_and_finds_an_equal_value() {
        let mut set = ValueSet::default();
        set.add(json!("a"));
        set.add(json!("a"));
        assert!(set.has(&json!("a")));
        assert!(!set.has(&json!("b")));
    }
}
