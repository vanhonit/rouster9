//! The Rust port of `open-sse/translator/formats/maxTokens.js`.

#![forbid(unsafe_code)]

// file.js:12-32
pub fn adjust_max_tokens(body: serde_json::Value, ceiling: Option<f64>) -> Result<f64, String> {
    if body.is_null() {
        return Err("TypeError: Cannot read properties of null (reading 'max_tokens')".into());
    }
    let max_value = nr_jsw::get_undefined(&body, "max_tokens");
    let mut max_tokens = if nr_jsw::truthy(&max_value) {
        nr_jsw::to_number(&max_value)
    } else {
        nr_xlate_consts::config::DEFAULT_MAX_TOKENS as f64
    };

    let tools = nr_jsw::get_undefined(&body, "tools");
    if tools.as_array().is_some_and(|items| !items.is_empty())
        && max_tokens < nr_xlate_consts::config::DEFAULT_MIN_TOKENS as f64
    {
        max_tokens = nr_xlate_consts::config::DEFAULT_MIN_TOKENS as f64;
    }

    let thinking = nr_jsw::get_undefined(&body, "thinking");
    let budget = if thinking.is_null() || nr_jsw::is_undefined(&thinking) {
        nr_jsw::undefined()
    } else {
        nr_jsw::get_undefined(&thinking, "budget_tokens")
    };
    if nr_jsw::truthy(&budget) {
        let budget_number = nr_jsw::to_number(&budget);
        if max_tokens <= budget_number {
            max_tokens = budget_number + 1024.0;
        }
    }

    let limit = ceiling.unwrap_or(nr_xlate_consts::config::DEFAULT_MAX_TOKENS as f64);
    if max_tokens > limit {
        max_tokens = limit;
    }
    Ok(max_tokens)
}

#[cfg(test)]
mod tests {
    use super::adjust_max_tokens;
    use serde_json::json;

    #[test]
    fn defaults_to_ceiling() {
        assert_eq!(adjust_max_tokens(json!({}), None), Ok(64000.0));
    }

    #[test]
    fn tools_raise_small_maximum() {
        assert_eq!(
            adjust_max_tokens(json!({"max_tokens": 1, "tools": [{}]}), None),
            Ok(32000.0)
        );
    }

    #[test]
    fn thinking_budget_gets_buffer_then_ceiling() {
        assert_eq!(
            adjust_max_tokens(json!({"thinking": {"budget_tokens": 1000}}), Some(2000.0)),
            Ok(2000.0)
        );
    }
}
