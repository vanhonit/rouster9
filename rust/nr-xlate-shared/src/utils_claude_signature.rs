//! Claude signature validation port.
#![forbid(unsafe_code)]

use serde_json::Value;

mod base64;
mod protobuf;

fn strip_cache_prefix(raw: &Value) -> Result<String, String> {
    if !nr_jsw::truthy(raw) {
        return Ok(String::new());
    }
    let Some(value) = raw.as_str() else {
        return Err("TypeError: (rawSignature || \"\").trim is not a function".to_string());
    };
    let sig = nr_jsw::js_trim(value);
    if sig.is_empty() {
        return Ok(sig);
    }
    Ok(sig
        .find('#')
        .map(|idx| nr_jsw::js_trim(&sig[idx + 1..]))
        .unwrap_or(sig))
}

// file.js:25-28
pub fn has_claude_signature_prefix(raw_signature: Value) -> Result<Value, String> {
    let sig = strip_cache_prefix(&raw_signature)?;
    Ok(Value::Bool(
        !sig.is_empty() && matches!(sig.as_bytes()[0], b'E' | b'R'),
    ))
}

fn is_valid_cais_signature(sig: &str) -> bool {
    let Some(decoded) = base64::strict_decode(sig) else {
        return false;
    };
    protobuf::inspect(&decoded).is_ok()
}

// file.js:158-177
pub fn is_valid_claude_signature(raw_signature: Value) -> Result<Value, String> {
    let sig = strip_cache_prefix(&raw_signature)?;
    if sig.is_empty() || sig.encode_utf16().count() > 32 * 1024 * 1024 {
        return Ok(Value::Bool(false));
    }
    let valid = match sig.as_bytes().first().copied() {
        Some(b'E') => base64::permissive_decode(&sig)
            .first()
            .is_some_and(|b| *b == 0x12),
        Some(b'R') => {
            let outer = base64::permissive_decode(&sig);
            outer.first() == Some(&b'E')
                && base64::permissive_decode(&String::from_utf8_lossy(&outer))
                    .first()
                    .is_some_and(|b| *b == 0x12)
        }
        Some(b'C') => is_valid_cais_signature(&sig),
        _ => false,
    };
    Ok(Value::Bool(valid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefix_accepts_cache_and_rejects_other() {
        assert_eq!(
            has_claude_signature_prefix(json!("cache#Eabc")),
            Ok(json!(true))
        );
        assert_eq!(has_claude_signature_prefix(json!("Zabc")), Ok(json!(false)));
    }

    #[test]
    fn prefix_preserves_type_error() {
        assert!(has_claude_signature_prefix(json!({})).is_err());
    }

    #[test]
    fn valid_e_signature() {
        assert_eq!(is_valid_claude_signature(json!("EhI=")), Ok(json!(true)));
    }

    #[test]
    fn invalid_signature() {
        assert_eq!(
            is_valid_claude_signature(json!("Zfuture")),
            Ok(json!(false))
        );
    }
}
