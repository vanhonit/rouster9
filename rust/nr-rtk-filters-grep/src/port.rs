//! Rust port of `open-sse/rtk/filters/grep.js`.
#![forbid(unsafe_code)]

mod constants {
    // Source: open-sse/rtk/constants.js
    pub const GREP_PER_FILE_MAX: usize = 10;
}

/// Port of `grep` (`open-sse/rtk/filters/grep.js:5`).
pub fn grep(input: serde_json::Value) -> Result<serde_json::Value, String> {
    let input = match input {
        serde_json::Value::String(value) => value,
        serde_json::Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'split')".into());
        }
        _ => {
            return Err(
                "TypeError: input.split is not a function or its return value is not iterable"
                    .into(),
            );
        }
    };
    let mut groups: std::collections::BTreeMap<String, Vec<(&str, &str)>> =
        std::collections::BTreeMap::new();
    let mut total = 0;
    for line in input.split('\n') {
        let Some(first) = line.find(':') else {
            continue;
        };
        let Some(relative) = line[first + 1..].find(':') else {
            continue;
        };
        let second = first + 1 + relative;
        let file = &line[..first];
        let number = &line[first + 1..second];
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        total += 1;
        groups
            .entry(file.to_string())
            .or_default()
            .push((number, line[second + 1..].trim()));
    }
    if total == 0 {
        return Ok(serde_json::Value::String(input));
    }
    let mut out = format!("{total} matches in {}F:\n\n", groups.len());
    for (file, matches) in &groups {
        out.push_str(&format!("[file] {file} ({}):\n", matches.len()));
        for (number, content) in matches.iter().take(constants::GREP_PER_FILE_MAX) {
            out.push_str(&format!("  {number:>4}: {content}\n"));
        }
        if matches.len() > constants::GREP_PER_FILE_MAX {
            out.push_str(&format!(
                "  +{}\n",
                matches.len() - constants::GREP_PER_FILE_MAX
            ));
        }
        out.push('\n');
    }
    Ok(serde_json::Value::String(out))
}

#[cfg(test)]
mod tests {
    use super::grep;
    #[test]
    fn passthrough() {
        assert_eq!(
            grep(serde_json::json!("x")).unwrap(),
            serde_json::json!("x")
        );
    }
    #[test]
    fn formats_match() {
        assert!(
            grep(serde_json::json!("a:1: x"))
                .unwrap()
                .to_string()
                .contains("matches")
        );
    }
    #[test]
    fn rejects_null() {
        assert!(grep(serde_json::Value::Null).is_err());
    }
}
