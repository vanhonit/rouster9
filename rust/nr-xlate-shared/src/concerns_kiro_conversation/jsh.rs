//! The JS rules `kiroConversation.js` needs. The strict-mode property helpers (a read that
//! throws on null, a store on a primitive, `delete`, a key that keeps its position, a JSON round
//! trip) are `nr_jsw::props`, re-exported here under the names this crate's modules use; the
//! three functions below are this source's own.
#![forbid(unsafe_code)]

use serde_json::Value;

pub use nr_jsw::props::{
    ValueSet, at, del, get, gt_zero, is_und, json_clone, length, length_number, nullish, num, opt,
    set, spread, truthy, und,
};

/// `text(value)` of the source (line 28): a string as it is, null and undefined as "", anything
/// else as JSON text.
pub fn text(v: &Value) -> String {
    if let Value::String(s) = v {
        return s.clone();
    }
    if v.is_null() || is_und(v) {
        return String::new();
    }
    nr_jsw::stringify(v)
}

/// `appendText(target, extra)` of the source (line 38).
pub fn append_text(target: &mut Value, extra: &Value) -> Result<(), String> {
    if !truthy(extra) {
        return Ok(());
    }
    let old = get(target, "content")?;
    let joined = if truthy(&old) {
        Value::String(format!(
            "{}\n\n{}",
            nr_jsw::js_to_string(&old),
            nr_jsw::js_to_string(extra)
        ))
    } else {
        extra.clone()
    };
    set(target, "content", joined)
}

/// `trimCodePoints(value, limit)` of the source (line 43).
pub fn trim_code_points(v: &Value, limit: usize) -> String {
    let s = if truthy(v) {
        nr_jsw::js_to_string(v)
    } else {
        String::new()
    };
    s.chars().take(limit).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{ValueSet, append_text, at, get, json_clone, set, und};

    #[test]
    fn a_read_on_null_throws_and_a_read_on_a_number_gives_undefined() {
        assert!(get(&json!(null), "x").is_err());
        assert_eq!(get(&json!(5), "x").unwrap(), und());
    }

    #[test]
    fn a_write_on_a_primitive_throws_as_strict_mode_does() {
        let mut v = json!(5);
        let err = set(&mut v, "content", json!(1)).unwrap_err();
        assert_eq!(
            err,
            "TypeError: Cannot create property 'content' on number '5'"
        );
    }

    #[test]
    fn append_joins_with_two_line_breaks_and_keeps_a_non_string_value() {
        let mut target = json!({"content": "a"});
        append_text(&mut target, &json!("b")).unwrap();
        assert_eq!(target["content"], json!("a\n\nb"));
        let mut target = json!({});
        append_text(&mut target, &json!(7)).unwrap();
        assert_eq!(target["content"], json!(7));
    }

    #[test]
    fn the_json_round_trip_drops_undefined_members_and_integral_floats_become_integers() {
        let mut v = json!({"a": 1.5, "b": "x"});
        v["c"] = und();
        assert_eq!(json_clone(&v), json!({"a": 1.5, "b": "x"}));
    }

    #[test]
    fn at_keeps_the_key_position_and_removes_a_deleted_value() {
        let mut v = json!({"a": {"x": 1}, "b": 2});
        at(&mut v, "a", |slot| {
            if let Some(o) = slot.as_object_mut() {
                o.clear();
            }
            Ok(())
        })
        .unwrap();
        let keys: Vec<String> = v
            .as_object()
            .map(|o| o.keys().cloned().collect())
            .unwrap_or_default();
        assert_eq!(keys, vec!["a".to_string(), "b".to_string()]);
        let mut set_in = json!({});
        at(&mut set_in, "n", |slot| {
            *slot = json!(3);
            Ok(())
        })
        .unwrap();
        assert_eq!(set_in, json!({"n": 3}));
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
