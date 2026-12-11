//! `src/shared/utils/keyAccess.js` + `src/shared/constants/keyAccess.js`: per-API-key access
//! control. Pure helpers; ported here because `apiKeysRepo.js` and `index.js` (`importDb`)
//! are the only DB-layer callers.

use serde_json::{Value, json};

use crate::js;

/// constants/keyAccess.js:7-8
pub const KEY_ACCESS_MAX_ENTRIES: usize = 200;
pub const KEY_ACCESS_MAX_ENTRY_LENGTH: usize = 256;
/// constants/keyAccess.js:12
pub const KEY_ACCESS_UNRESTRICTED: Value = Value::Null; // see [`key_access_unrestricted`]

/// `KEY_ACCESS_UNRESTRICTED` as a value: `{ restricted: false, allow: [] }`.
pub fn key_access_unrestricted() -> Value {
    json!({ "restricted": false, "allow": [] })
}

/// keyAccess.js:13-29 `normalizeAllowList`: strings only, trimmed, no empties, de-duplicated
/// case-insensitively (first spelling wins), order preserved.
pub fn normalize_allow_list(list: &Value) -> Vec<String> {
    let Some(items) = list.as_array() else {
        return Vec::new();
    };
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for item in items {
        let Value::String(s) = item else { continue };
        let entry = js::trim(s);
        if entry.is_empty() {
            continue;
        }
        let k = js::to_lower(entry);
        if seen.contains(&k) {
            continue;
        }
        seen.push(k);
        out.push(entry.to_string());
    }
    out
}

/// keyAccess.js:36-44 `keyAccessFromColumns`. Fails CLOSED.
pub fn key_access_from_columns(restricted_col: &Value, allow_col: &Value) -> Value {
    let restricted = restricted_col == &json!(1) || restricted_col == &json!(true);
    if !restricted {
        return json!({ "restricted": false, "allow": [] });
    }
    let mut parsed = json!([]);
    if let Value::String(s) = allow_col
        && !s.is_empty()
        && let Ok(v) = serde_json::from_str::<Value>(s)
    {
        parsed = v;
    }
    json!({ "restricted": true, "allow": normalize_allow_list(&parsed) })
}

/// keyAccess.js:47-53 `keyAccessToColumns`.
pub fn key_access_to_columns(access: &Value) -> (Value, Value) {
    let value = if js::truthy(access) {
        access.clone()
    } else {
        key_access_unrestricted()
    };
    let restricted = js::truthy(js::get(&value, "restricted"));
    let allow: Value = if restricted {
        json!(normalize_allow_list(js::get(&value, "allow")))
    } else {
        json!([])
    };
    (
        json!(if restricted { 1 } else { 0 }),
        Value::String(js::stringify(&allow)),
    )
}

/// keyAccess.js:60-84 `validateKeyAccessInput`: `Ok(value)` or `Err(error text)`.
pub fn validate_key_access_input(input: &Value) -> std::result::Result<Value, String> {
    if !input.is_object() {
        return Err("access must be an object { restricted, allow }".into());
    }
    let extra: Vec<String> = js::keys(input)
        .into_iter()
        .filter(|k| k != "restricted" && k != "allow")
        .collect();
    if !extra.is_empty() {
        return Err(format!("access: unexpected field(s) {}", extra.join(", ")));
    }
    let Value::Bool(restricted) = js::get(input, "restricted") else {
        return Err("access.restricted must be a boolean".into());
    };
    let allow = js::get(input, "allow");
    let allow = if allow.is_null() && !js::has_own(input, "allow") {
        &json!([])
    } else {
        allow
    };
    let Some(items) = allow.as_array().filter(|a| a.iter().all(|e| e.is_string())) else {
        return Err("access.allow must be an array of strings".into());
    };
    if items.len() > KEY_ACCESS_MAX_ENTRIES {
        return Err(format!(
            "access.allow has more than {KEY_ACCESS_MAX_ENTRIES} entries"
        ));
    }
    if items
        .iter()
        .any(|e| js::trim(e.as_str().unwrap_or("")).chars().count() > KEY_ACCESS_MAX_ENTRY_LENGTH)
    {
        return Err(format!(
            "access.allow entries must be at most {KEY_ACCESS_MAX_ENTRY_LENGTH} characters"
        ));
    }
    Ok(json!({ "restricted": restricted, "allow": normalize_allow_list(allow) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // node --input-type=module -e 'import {normalizeAllowList,keyAccessFromColumns,keyAccessToColumns,
    //   validateKeyAccessInput} from "./src/shared/utils/keyAccess.js";
    //   console.log(JSON.stringify([normalizeAllowList([" A ","a","",3,"b"]), keyAccessFromColumns(1,"[\"x\",\"\"]"),
    //   keyAccessToColumns({restricted:true,allow:["Q"]}), [...validateKeyAccessInput({restricted:true,allow:"x"})]])'
    #[test]
    fn matches_node() {
        assert_eq!(
            json!(normalize_allow_list(&json!([" A ", "a", "", 3, "b"]))),
            json!(["A", "b"])
        );
        assert_eq!(
            key_access_from_columns(&json!(1), &json!("[\"x\",\"\"]")),
            json!({"restricted":true,"allow":["x"]})
        );
        assert_eq!(
            key_access_from_columns(&json!(true), &json!(5)),
            json!({"restricted":true,"allow":[]})
        );
        let (r, a) = key_access_to_columns(&json!({"restricted":true,"allow":["Q"]}));
        assert_eq!((r, a), (json!(1), json!("[\"Q\"]")));
        let (r, a) = key_access_to_columns(&Value::Null);
        assert_eq!((r, a), (json!(0), json!("[]")));
        assert!(validate_key_access_input(&json!({"restricted":true,"allow":"x"})).is_err());
        assert_eq!(
            validate_key_access_input(&json!({"restricted": false})),
            Ok(json!({"restricted": false, "allow": []}))
        );
    }
}
