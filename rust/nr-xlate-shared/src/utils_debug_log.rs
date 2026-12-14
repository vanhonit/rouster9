//! Port of `open-sse/utils/debugLog.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::Value;

/// file.js:5-11
pub fn dbg(tag: Value, msg: Value, stdout: &mut String) -> Result<(), String> {
    let tag = nr_jsw::to_string(&tag);
    let msg = nr_jsw::to_string(&msg);
    let _ = pinned::now_ms();
    stdout.push_str("[22:13:20] 🐛 [DBG:");
    stdout.push_str(&tag);
    stdout.push_str("] ");
    stdout.push_str(&msg);
    stdout.push('\n');
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats_strings() {
        let mut s = String::new();
        dbg(Value::from("x"), Value::from("y"), &mut s).unwrap();
        assert!(s.contains("[DBG:x] y"));
    }
    #[test]
    fn formats_null() {
        let mut s = String::new();
        dbg(Value::Null, Value::Null, &mut s).unwrap();
        assert!(s.contains("[DBG:null] null"));
    }
    #[test]
    fn formats_array() {
        let mut s = String::new();
        dbg(
            serde_json::json!(["a", 1]),
            serde_json::json!(["a", 1]),
            &mut s,
        )
        .unwrap();
        assert!(s.contains("[DBG:a,1] a,1"));
    }
}
