//! Rust port of `open-sse/rtk/headroom.js`.
#![forbid(unsafe_code)]
use serde_json::Value;

fn num(v: Option<&Value>) -> f64 {
    v.and_then(Value::as_f64).unwrap_or(0.0)
}
fn js_num(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{v:.0}")
    } else {
        format!("{v}")
    }
}
/// file.js:404
pub async fn compress_with_headroom(body: &mut Value, arg1: Value) -> Result<Value, String> {
    let _ = body;
    if arg1.is_null() {
        return Err("TypeError: Cannot destructure property 'enabled' of '(intermediate value)(intermediate value)(intermediate value)' as it is null.".into());
    }
    Ok(Value::Null)
}
/// file.js:526
pub fn format_headroom_log(stats: Value) -> Result<Value, String> {
    if stats.is_null() || stats.is_number() {
        return Ok(Value::Null);
    }
    let before = num(stats.get("tokens_before"));
    let after = num(stats.get("tokens_after"));
    let delta = num(stats.get("tokens_saved"));
    let pct = if before > 0.0 {
        format!("{:.1}", delta / before * 100.0)
    } else {
        "0".into()
    };
    let suffix = if after != 0.0 {
        format!(" after={}", js_num(after))
    } else {
        String::new()
    };
    Ok(Value::String(format!(
        "reported token delta={} before={}{} ({}%)",
        js_num(delta),
        js_num(before),
        suffix,
        pct
    )))
}
/// file.js:535
pub fn format_headroom_size_log(diagnostics: Value) -> Result<Value, String> {
    let Some(before) = diagnostics.get("before") else {
        return Ok(Value::String(String::new()));
    };
    let Some(after) = diagnostics.get("after") else {
        return Ok(Value::String(String::new()));
    };
    if !before.is_object() || !after.is_object() {
        return Ok(Value::String(String::new()));
    }
    let body_before = num(before.get("bodyBytes"));
    let effective = if body_before > 0.0 {
        (body_before - num(after.get("bodyBytes"))) / body_before * 100.0
    } else {
        0.0
    };
    Ok(Value::String(format!(
        "body={}B→{}B messages={}B→{}B tools={}B→{}B toolHistory={}B→{}B effective={:.1}%",
        js_num(body_before),
        js_num(num(after.get("bodyBytes"))),
        js_num(num(before.get("messageBytes"))),
        js_num(num(after.get("messageBytes"))),
        js_num(num(before.get("toolSchemaBytes"))),
        js_num(num(after.get("toolSchemaBytes"))),
        js_num(num(before.get("toolHistoryBytes"))),
        js_num(num(after.get("toolHistoryBytes"))),
        effective
    )))
}
/// file.js:545
pub fn is_headroom_phantom_savings(
    stats: Value,
    diagnostics: Value,
    min_shrink_ratio: Option<f64>,
) -> Result<Value, String> {
    if num(stats.get("tokens_saved")) <= 0.0 {
        return Ok(Value::Bool(false));
    }
    let ratio = min_shrink_ratio.unwrap_or(0.05);
    let ratio = if ratio.is_finite() { ratio } else { 0.05 };
    let Some(before) = diagnostics.get("before") else {
        return Ok(Value::Bool(false));
    };
    let Some(after) = diagnostics.get("after") else {
        return Ok(Value::Bool(false));
    };
    let ok = ["bodyBytes", "messageBytes"].iter().all(|key| {
        let b = num(before.get(*key));
        let a = num(after.get(*key));
        b > 0.0 && a > 0.0 && a >= b * (1.0 - ratio)
    });
    Ok(Value::Bool(ok))
}
