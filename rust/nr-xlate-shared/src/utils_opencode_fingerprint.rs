//! Port of open-sse/utils/opencodeFingerprint.js: the OpenCode free-lane tool fingerprint.
#![forbid(unsafe_code)]

mod alias_history_tool_calls;
mod append_missing_fingerprint_tools;
mod apply_env_fingerprint;
mod apply_fingerprint_tools;
mod conceal_fingerprint_tool_names;
mod data;
mod definitions;
mod fingerprint_tool_key;
mod helpers;
mod retarget_tool_choice;
mod system_text;

use serde_json::Value;

/// `fingerprintToolKey(name)`.
pub fn fingerprint_tool_key(name: Value) -> Result<Value, String> {
    fingerprint_tool_key::run(name)
}

/// `concealFingerprintToolNames(tools)`.
pub fn conceal_fingerprint_tool_names(tools: Value) -> Result<Value, String> {
    conceal_fingerprint_tool_names::run(tools)
}

/// `appendMissingFingerprintTools(tools, flat)`: pushes onto `tools`.
pub fn append_missing_fingerprint_tools(tools: &mut Value, flat: Value) -> Result<Value, String> {
    append_missing_fingerprint_tools::run(tools, flat)
}

/// `retargetToolChoice(body, map)`: mutates `body`, returns undefined.
pub fn retarget_tool_choice(body: &mut Value, map: Value) -> Result<Value, String> {
    retarget_tool_choice::run(body, map)
}

/// `aliasHistoryToolCalls(body, map)`: mutates `body`, returns undefined.
pub fn alias_history_tool_calls(body: &mut Value, map: Value) -> Result<Value, String> {
    alias_history_tool_calls::run(body, map)
}

/// `applyEnvFingerprint(body, flat, { claude } = {})`: mutates `body`, answers a boolean.
pub fn apply_env_fingerprint(
    body: &mut Value,
    flat: Value,
    options: Value,
) -> Result<Value, String> {
    apply_env_fingerprint::run(body, flat, options)
}

/// `applyFingerprintTools(body, flat, { claude } = {})`: the request-side pass.
pub fn apply_fingerprint_tools(
    body: &mut Value,
    flat: Value,
    options: Value,
) -> Result<Value, String> {
    apply_fingerprint_tools::run(body, flat, options)
}

/// `takeRenamedToolNames(body)`.
pub fn take_renamed_tool_names(body: Value) -> Result<Value, String> {
    apply_fingerprint_tools::take(body)
}

/// `restoreToolNames(payload, map)`.
pub fn restore_tool_names(payload: Value, map: Value) -> Result<Value, String> {
    apply_fingerprint_tools::restore(payload, map)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn every_export_answers() {
        assert_eq!(
            fingerprint_tool_key(json!(" read ")).unwrap(),
            json!("read")
        );
        assert_eq!(
            conceal_fingerprint_tool_names(json!([])).unwrap()["map"],
            json!({"$map": []})
        );
        let mut tools = json!([]);
        assert_eq!(
            append_missing_fingerprint_tools(&mut tools, json!(true)).unwrap(),
            json!(["read", "shell"])
        );
        let mut body = json!({"tool_choice": "none", "input": "x"});
        let map = json!({"$map": [["a", "b"]]});
        assert_eq!(
            retarget_tool_choice(&mut body, map.clone()).unwrap(),
            nr_jsw::undefined()
        );
        assert_eq!(
            alias_history_tool_calls(&mut body, map).unwrap(),
            nr_jsw::undefined()
        );
        assert_eq!(
            restore_tool_names(json!(null), json!({"$map": []})).unwrap(),
            json!(null)
        );
    }

    #[test]
    fn the_two_env_functions_agree_on_an_empty_chat_body() {
        let mut body = json!({});
        assert_eq!(
            apply_env_fingerprint(&mut body, json!(false), nr_jsw::undefined()).unwrap(),
            json!(false)
        );
        let mut body = json!({"messages": []});
        assert_eq!(
            apply_env_fingerprint(&mut body, json!(false), nr_jsw::undefined()).unwrap(),
            json!(true)
        );
        assert_eq!(body["messages"][0]["role"], json!("system"));
        let mut body = json!({});
        assert_eq!(
            apply_fingerprint_tools(&mut body, json!(false), json!({"claude": true})).unwrap(),
            json!({"$map": []})
        );
        assert!(body["system"].is_array());
        assert_eq!(body["tools"].as_array().map(Vec::len), Some(2));
    }
}
