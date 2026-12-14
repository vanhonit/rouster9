//! Port of tool-call concerns.
#![forbid(unsafe_code)]
#![expect(
    clippy::needless_lifetimes,
    reason = "helper signature mirrors JS value access"
)]
#![expect(
    clippy::redundant_closure,
    reason = "explicit conversion keeps JS value semantics clear"
)]
#![expect(clippy::collapsible_if, reason = "preserve source control-flow shape")]

mod pinned;

use serde_json::{Value, json};

fn prop<'a>(v: &'a Value, key: &str) -> Value {
    nr_jsw::get_undefined(v, key)
}
fn is_undef(v: &Value) -> bool {
    nr_jsw::is_undefined(v)
}
fn truthy(v: &Value) -> bool {
    nr_jsw::truthy(v)
}
fn string(v: &Value) -> String {
    nr_jsw::to_string(v)
}
fn array(v: &Value) -> Option<&Vec<Value>> {
    v.as_array()
}
fn valid_id(v: &Value) -> bool {
    let Some(s) = v.as_str() else { return false };
    !s.is_empty()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}
fn sanitize(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let out: String = s
        .bytes()
        .filter(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
        .map(char::from)
        .collect();
    (!out.is_empty()).then_some(out)
}
fn generated(mi: f64, ti: f64, name: Option<&Value>) -> String {
    let suffix = name
        .filter(|v| truthy(v))
        .map(|v| {
            let s = string(v);
            let x: String = s
                .bytes()
                .filter(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'-')
                .map(char::from)
                .collect();
            format!("_{x}")
        })
        .unwrap_or_default();
    format!(
        "call_msg{}{}_tc{}{}",
        nr_jsw::number_to_string(mi),
        "",
        nr_jsw::number_to_string(ti),
        suffix
    )
}
fn fallback_gen(i: Option<&Value>) -> String {
    let now = nr_jsw::number_to_string(pinned::now_ms());
    match i {
        Some(v) if !is_undef(v) => format!("call_{}_{}", string(v), now),
        _ => format!("call_{now}"),
    }
}

// file.js:9-11
pub fn fallback_tool_call_id(index: Value) -> Result<Value, String> {
    Ok(Value::String(fallback_gen(Some(&index))))
}

// file.js:14-17
pub fn generate_tool_call_id(
    msg_index: Option<f64>,
    tc_index: Option<f64>,
    tool_name: Option<String>,
) -> Result<Value, String> {
    let mi = msg_index.unwrap_or(0.0);
    let ti = tc_index.unwrap_or(0.0);
    let suffix = tool_name.map(|s| Value::String(s));
    Ok(Value::String(generated(mi, ti, suffix.as_ref())))
}

// file.js:27-74
pub fn ensure_tool_call_ids(body: &mut Value) -> Result<Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) else {
        return Ok(body.clone());
    };
    for (i, msg) in messages.iter_mut().enumerate() {
        let role = prop(msg, "role");
        if role == "assistant" {
            if let Some(tcs) = msg.get_mut("tool_calls").and_then(Value::as_array_mut) {
                for (j, tc) in tcs.iter_mut().enumerate() {
                    let id = prop(tc, "id");
                    if !truthy(&id) || !valid_id(&id) {
                        let name = tc.get("function").map(|f| prop(f, "name"));
                        let new_id = sanitize(&id)
                            .unwrap_or_else(|| generated(i as f64, j as f64, name.as_ref()));
                        if let Value::Object(o) = tc {
                            o.insert("id".into(), Value::String(new_id));
                        }
                    }
                    let typ = prop(tc, "type");
                    if !truthy(&typ) {
                        if let Value::Object(o) = tc {
                            o.insert("type".into(), Value::String("function".into()));
                        }
                    }
                    let args = tc.get("function").map(|f| prop(f, "arguments"));
                    if let Some(a) = args {
                        if truthy(&a) && !a.is_string() {
                            if let Some(f) = tc.get_mut("function").and_then(Value::as_object_mut) {
                                f.insert("arguments".into(), Value::String(nr_jsw::stringify(&a)));
                            }
                        }
                    }
                }
            }
        }
        if role == "tool" {
            let id = prop(msg, "tool_call_id");
            if truthy(&id) && !valid_id(&id) {
                let n = sanitize(&id).unwrap_or_else(|| generated(i as f64, 0.0, None));
                if let Value::Object(o) = msg {
                    o.insert("tool_call_id".into(), Value::String(n));
                }
            }
        }
        if let Some(content) = msg.get_mut("content").and_then(Value::as_array_mut) {
            for (k, block) in content.iter_mut().enumerate() {
                let typ = prop(block, "type");
                if typ == "tool_use" {
                    validate_block(block, "id", i, k, prop(block, "name"));
                }
                if typ == "tool_result" {
                    validate_block(block, "tool_use_id", i, k, Value::String("".into()));
                }
            }
        }
    }
    Ok(body.clone())
}
fn validate_block(block: &mut Value, key: &str, i: usize, k: usize, name: Value) {
    let id = prop(block, key);
    if truthy(&id) && !valid_id(&id) {
        let n = sanitize(&id).unwrap_or_else(|| generated(i as f64, k as f64, Some(&name)));
        if let Value::Object(o) = block {
            o.insert(key.into(), Value::String(n));
        }
    }
}

// file.js:77-99
pub fn get_tool_call_ids(msg: Value) -> Result<Value, String> {
    if msg.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'role')".into());
    }
    if prop(&msg, "role") != "assistant" {
        return Ok(json!([]));
    }
    let mut ids = Vec::new();
    if let Some(a) = msg.get("tool_calls").and_then(array) {
        for tc in a {
            let id = prop(tc, "id");
            if truthy(&id) {
                ids.push(id);
            }
        }
    }
    if let Some(a) = msg.get("content").and_then(array) {
        for b in a {
            if prop(b, "type") == "tool_use" {
                let id = prop(b, "id");
                if truthy(&id) {
                    ids.push(id);
                }
            }
        }
    }
    Ok(Value::Array(ids))
}

// file.js:102-119
pub fn has_tool_results(msg: Value, tool_call_ids: Value) -> Result<Value, String> {
    if !truthy(&msg) {
        return Ok(Value::Bool(false));
    }
    let Some(ids) = tool_call_ids.as_array() else {
        if tool_call_ids.is_null() {
            return Err("TypeError: Cannot read properties of null (reading 'length')".into());
        }
        return Ok(Value::Bool(false));
    };
    if ids.is_empty() {
        return Ok(Value::Bool(false));
    }
    let role = prop(&msg, "role");
    if role == "tool" {
        let id = prop(&msg, "tool_call_id");
        if truthy(&id) {
            return Ok(Value::Bool(ids.contains(&id)));
        }
    }
    if role == "user" {
        if let Some(a) = msg.get("content").and_then(array) {
            for b in a {
                if prop(b, "type") == "tool_result" && ids.contains(&prop(b, "tool_use_id")) {
                    return Ok(Value::Bool(true));
                }
            }
        }
    }
    Ok(Value::Bool(false))
}

// file.js:123-153
pub fn fix_missing_tool_responses(body: &mut Value) -> Result<Value, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'messages')".into());
    }
    let Some(messages) = body.get("messages").and_then(Value::as_array) else {
        return Ok(body.clone());
    };
    let old = messages.clone();
    let mut out = Vec::new();
    for i in 0..old.len() {
        let msg = old[i].clone();
        out.push(msg.clone());
        let ids = get_tool_call_ids(msg)?;
        let Some(a) = ids.as_array() else { continue };
        if a.is_empty() {
            continue;
        }
        if i + 1 < old.len()
            && !has_tool_results(old[i + 1].clone(), ids.clone())?
                .as_bool()
                .unwrap_or(false)
        {
            for id in a {
                out.push(json!({"role":"tool","tool_call_id":id,"content":""}));
            }
        }
    }
    if let Some(o) = body.as_object_mut() {
        o.insert("messages".into(), Value::Array(out));
    }
    Ok(body.clone())
}

// file.js:165-168
pub fn default_claude_tool_type(tools: Value) -> Result<Value, String> {
    let Some(a) = tools.as_array() else {
        return Ok(tools);
    };
    Ok(Value::Array(
        a.iter()
            .map(|t| {
                if truthy(&prop(t, "type")) {
                    t.clone()
                } else {
                    let mut o = nr_jsw::spread(&json!({}), t);
                    if let Value::Object(ref mut object) = o {
                        object.insert("type".into(), Value::String("custom".into()));
                    }
                    o
                }
            })
            .collect(),
    ))
}

// file.js:175-181
pub fn should_default_claude_tool_type(
    provider: Value,
    final_format: Value,
    tools: Value,
    providers: Value,
) -> Result<Value, String> {
    let needed = final_format == nr_xlate_consts::formats::CLAUDE && tools.is_array();
    let quirk = providers
        .as_object()
        .and_then(|p| p.get(&string(&provider)))
        .and_then(|p| p.get("quirks"))
        .and_then(|q| q.get("requireClaudeToolType"))
        .is_some_and(|v| v == true);
    Ok(Value::Bool(needed && quirk))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn generate() {
        assert_eq!(
            generate_tool_call_id(None, None, None).unwrap(),
            json!("call_msg0_tc0")
        );
    }
    #[test]
    fn fallback() {
        assert!(fallback_tool_call_id(Value::Null).is_ok());
    }
    #[test]
    fn ids() {
        assert_eq!(
            get_tool_call_ids(json!({"role":"user"})).unwrap(),
            json!([])
        );
    }
    #[test]
    fn results() {
        assert_eq!(
            has_tool_results(json!({}), json!([])).unwrap(),
            json!(false)
        );
    }
    #[test]
    fn defaults() {
        assert_eq!(
            default_claude_tool_type(json!([{}])).unwrap(),
            json!([{"type":"custom"}])
        );
    }
    #[test]
    fn should() {
        assert_eq!(
            should_default_claude_tool_type(json!("x"), json!("x"), json!([]), json!({})).unwrap(),
            json!(false)
        );
    }
    #[test]
    fn ensure() {
        let mut body = json!({});
        assert_eq!(ensure_tool_call_ids(&mut body).unwrap(), json!({}));
    }
    #[test]
    fn fix() {
        assert_eq!(
            fix_missing_tool_responses(&mut json!({})).unwrap(),
            json!({})
        );
    }
}
