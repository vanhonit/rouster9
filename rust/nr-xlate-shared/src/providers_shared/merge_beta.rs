use serde_json::Value;

// providers/shared.js:29
pub const ANTHROPIC_API_VERSION: &str = "2023-06-01";

// providers/shared.js:99
pub const OPENAI_COMPAT_BASE: &str = "https://api.openai.com/v1";

// providers/shared.js:100
pub const ANTHROPIC_COMPAT_BASE: &str = "https://api.anthropic.com/v1";

// providers/shared.js:90-93
pub fn merge_anthropic_beta(values: &[Value]) -> Result<Value, String> {
    let mut flags = Vec::new();
    for value in values {
        if let Value::String(value) = value {
            for flag in value.split(',') {
                let flag = flag.trim();
                if !flag.is_empty() && !flags.iter().any(|seen| seen == flag) {
                    flags.push(flag.to_string());
                }
            }
        }
    }
    Ok(Value::String(flags.join(",")))
}

#[cfg(test)]
mod tests {
    use super::merge_anthropic_beta;
    use serde_json::json;

    #[test]
    fn no_args() {
        assert_eq!(merge_anthropic_beta(&[]).unwrap(), json!(""));
    }

    #[test]
    fn ignores_non_strings() {
        let values = [json!("a"), json!(3), json!(null), json!("b")];
        assert_eq!(merge_anthropic_beta(&values).unwrap(), json!("a,b"));
    }

    #[test]
    fn duplicates_keep_first_position() {
        let values = [json!("b,a"), json!("a,c,b")];
        assert_eq!(merge_anthropic_beta(&values).unwrap(), json!("b,a,c"));
    }

    #[test]
    fn whitespace_is_trimmed() {
        let values = [json!("  a, b "), json!("  c  ")];
        assert_eq!(merge_anthropic_beta(&values).unwrap(), json!("a,b,c"));
    }
}
