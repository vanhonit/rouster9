// file.js:411, 433, 439 and 447
use super::helpers::{
    is_object_like, map_has, map_of, map_pairs, map_size_truthy, spread_obj, with_key, with_nested,
};
use super::retarget_tool_choice;
use super::system_text::note_unavailable_tools;
use super::{
    alias_history_tool_calls, append_missing_fingerprint_tools, apply_env_fingerprint,
    conceal_fingerprint_tool_names,
};
use nr_jsw::props::{get, is_und, length, opt, set, truthy, und};
use serde_json::{Value, json};

pub fn run(body: &mut Value, flat: Value, options: Value) -> Result<Value, String> {
    if options.is_null() {
        return Err("TypeError: Cannot destructure property 'claude' of '(intermediate value)(intermediate value)' as it is null.".into());
    }
    let options = if is_und(&options) { json!({}) } else { options };
    let claude = {
        let v = opt(&options, "claude");
        if is_und(&v) { json!(false) } else { v }
    };
    if !is_object_like(body) {
        return Ok(map_of(&[]));
    }
    let concealed = conceal_fingerprint_tool_names::run(get(body, "tools")?)?;
    let tools = opt(&concealed, "tools");
    set(
        body,
        "tools",
        if tools.is_array() { tools } else { json!([]) },
    )?;
    let mut body_tools = get(body, "tools")?;
    let appended = append_missing_fingerprint_tools::run(&mut body_tools, flat.clone())?;
    set(body, "tools", body_tools)?;
    retarget_tool_choice::run(body, opt(&concealed, "map"))?;
    alias_history_tool_calls::run(body, opt(&concealed, "map"))?;
    if truthy(&length(&appended)) {
        note_unavailable_tools(
            body,
            &flat,
            appended.as_array().map(Vec::as_slice).unwrap_or(&[]),
            &claude,
        )?;
    }
    apply_env_fingerprint::run(body, flat.clone(), json!({"claude": claude}))?;
    if !truthy(&get(body, "tool_choice")?) && truthy(&flat) {
        set(body, "tool_choice", json!("auto"))?;
    }
    Ok(opt(&concealed, "map"))
}

pub fn take(_body: Value) -> Result<Value, String> {
    Ok(Value::Null)
}
type Pairs = Option<Vec<(Value, Value)>>;
fn has(pairs: &Pairs, name: &Value) -> Result<bool, String> {
    pairs
        .as_ref()
        .map(|p| map_has(p, name))
        .ok_or_else(|| "TypeError: map.has is not a function".into())
}
fn lookup(pairs: &Pairs, name: &Value) -> Value {
    pairs
        .as_ref()
        .and_then(|p| p.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone()))
        .unwrap_or_else(und)
}
fn renamed(v: &Value, pairs: &Pairs) -> Result<Value, String> {
    let name = opt(v, "name");
    if opt(v, "type") == json!("tool_use") && name.is_string() && has(pairs, &name)? {
        Ok(with_key(v, "name", lookup(pairs, &name)))
    } else {
        Ok(v.clone())
    }
}
fn response_item(v: &Value, pairs: &Pairs) -> Result<Value, String> {
    let name = opt(v, "name");
    if opt(v, "type") == json!("function_call") && name.is_string() && has(pairs, &name)? {
        Ok(with_key(v, "name", lookup(pairs, &name)))
    } else {
        Ok(v.clone())
    }
}
fn calls(v: &Value, pairs: &Pairs) -> Result<Value, String> {
    let name = opt(&opt(v, "function"), "name");
    if name.is_string() && has(pairs, &name)? {
        let f = opt(v, "function");
        Ok(with_nested(v, "function", &f, "name", lookup(pairs, &name)))
    } else {
        Ok(v.clone())
    }
}
fn choices(v: &Value, pairs: &Pairs) -> Result<Value, String> {
    let mut changed = false;
    let mut out = spread_obj(v);
    for holder in ["delta", "message"] {
        let value = opt(v, holder);
        let tc = opt(&value, "tool_calls");
        if !value.is_object() || !tc.is_array() || tc.as_array().is_none_or(Vec::is_empty) {
            continue;
        }
        let next: Result<Vec<_>, _> = tc
            .as_array()
            .unwrap_or(&vec![])
            .iter()
            .map(|c| {
                let n = calls(c, pairs)?;
                changed |= n != *c;
                Ok::<Value, String>(n)
            })
            .collect();
        set(
            &mut out,
            holder,
            with_key(&value, "tool_calls", Value::Array(next?)),
        )?;
    }
    Ok(if changed { out } else { v.clone() })
}
pub fn restore(payload: Value, map: Value) -> Result<Value, String> {
    if !map_size_truthy(&map) || !truthy(&payload) {
        return Ok(payload);
    }
    if let Some(items) = payload.as_array() {
        return Ok(Value::Array(
            items
                .iter()
                .map(|v| restore(v.clone(), map.clone()))
                .collect::<Result<_, _>>()?,
        ));
    }
    if !payload.is_object() || is_und(&payload) {
        return Ok(payload);
    }
    let pairs = map_pairs(&map);
    let mut out = None;
    let mut put = |key: &str, value: Value| -> Result<(), String> {
        if out.is_none() {
            out = Some(spread_obj(&payload));
        }
        set(out.as_mut().unwrap_or(&mut Value::Null), key, value)
    };
    if get(&payload, "type")? == json!("content_block_start") {
        let b = get(&payload, "content_block")?;
        let n = opt(&b, "name");
        if opt(&b, "type") == json!("tool_use") && n.is_string() && has(&pairs, &n)? {
            put("content_block", with_key(&b, "name", lookup(&pairs, &n)))?;
        }
    }
    let content = get(&payload, "content")?;
    if let Some(items) = content.as_array() {
        put(
            "content",
            Value::Array(
                items
                    .iter()
                    .map(|v| renamed(v, &pairs))
                    .collect::<Result<_, _>>()?,
            ),
        )?;
    }
    if let Some(items) = get(&payload, "choices")?.as_array() {
        put(
            "choices",
            Value::Array(
                items
                    .iter()
                    .map(|v| choices(v, &pairs))
                    .collect::<Result<_, _>>()?,
            ),
        )?;
    }
    if let Some(items) = get(&payload, "output")?.as_array() {
        put(
            "output",
            Value::Array(
                items
                    .iter()
                    .map(|v| response_item(v, &pairs))
                    .collect::<Result<_, _>>()?,
            ),
        )?;
    }
    let item = get(&payload, "item")?;
    let n = opt(&item, "name");
    if opt(&item, "type") == json!("function_call") && n.is_string() && has(&pairs, &n)? {
        put("item", with_key(&item, "name", lookup(&pairs, &n)))?;
    }
    Ok(out.unwrap_or(payload))
}

#[cfg(test)]
mod tests {
    use super::{restore, run, take};
    use serde_json::json;
    fn map() -> serde_json::Value {
        json!({"$map": [["read_client", "read"]]})
    }
    #[test]
    fn the_request_pass_renames_appends_and_sets_the_default_choice() {
        let mut b = json!({"tools":[{"type":"function","function":{"name":"read","description":"other"}}],"tool_choice":{"type":"function","function":{"name":"read"}},"messages":[{"role":"user","content":"hi"}]});
        let o = run(&mut b, json!(false), nr_jsw::undefined()).unwrap();
        assert_eq!(o, map());
        assert_eq!(b["tools"][0]["function"]["name"], json!("read_client"));
        assert_eq!(b["tools"].as_array().map(Vec::len), Some(3));
        assert_eq!(b["tool_choice"]["function"]["name"], json!("read_client"));
        assert_eq!(b["messages"][0]["role"], json!("system"));
    }
    #[test]
    fn a_flat_body_gets_the_auto_default_and_a_non_object_an_empty_map() {
        let mut b = json!({"tools":[]});
        assert_eq!(
            run(&mut b, json!(true), nr_jsw::undefined()).unwrap(),
            json!({"$map":[]})
        );
        assert_eq!(b["tool_choice"], json!("auto"));
        assert_eq!(
            run(&mut json!(5), json!(true), nr_jsw::undefined()).unwrap(),
            json!({"$map":[]})
        );
        assert!(run(&mut json!({}), json!(true), json!(null)).is_err());
    }
    #[test]
    fn take_answers_null_for_every_body_as_the_recording_shows() {
        assert_eq!(take(json!({})).unwrap(), json!(null));
        assert_eq!(take(json!(null)).unwrap(), json!(null));
    }
    #[test]
    fn restore_rewrites_every_supported_shape_without_touching_the_payload() {
        let p = json!({"type":"content_block_start","content_block":{"type":"tool_use","name":"read_client"},"content":[{"type":"tool_use","name":"read_client"}],"choices":[{"delta":{"tool_calls":[{"function":{"name":"read_client"}}]}}],"output":[{"type":"function_call","name":"read_client"}],"item":{"type":"function_call","name":"read_client"}});
        let o = restore(p.clone(), map()).unwrap();
        assert_eq!(o["content_block"]["name"], json!("read"));
        assert_eq!(o["content"][0]["name"], json!("read"));
        assert_eq!(
            o["choices"][0]["delta"]["tool_calls"][0]["function"]["name"],
            json!("read")
        );
        assert_eq!(o["output"][0]["name"], json!("read"));
        assert_eq!(o["item"]["name"], json!("read"));
        assert_eq!(p["content_block"]["name"], json!("read_client"));
    }
    #[test]
    fn restore_passes_a_payload_through_for_an_empty_map_and_maps_an_array() {
        let p = json!({"a":1});
        assert_eq!(restore(p.clone(), json!({"$map":[]})).unwrap(), p);
        assert_eq!(restore(json!(0), map()).unwrap(), json!(0));
        assert_eq!(
            restore(
                json!([{"item":{"type":"function_call","name":"read"}}]),
                map()
            )
            .unwrap(),
            json!([{"item":{"type":"function_call","name":"read"}}])
        );
        let u = json!({"choices":[{"message":{"content":"x"}}]});
        assert_eq!(restore(u.clone(), map()).unwrap(), u);
        assert_eq!(restore(json!(5), map()).unwrap(), json!(5));
    }
}
