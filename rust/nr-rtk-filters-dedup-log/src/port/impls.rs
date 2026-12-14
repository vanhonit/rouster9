use serde_json::Value;
pub fn dedup_log(input: Value) -> Result<Value, String> {
    let s = input
        .as_str()
        .ok_or_else(|| "TypeError: input.split is not a function".to_string())?;
    let mut out: Vec<String> = Vec::new();
    let mut prev: Option<&str> = None;
    let mut count = 0;
    let mut blank = false;
    for line in s.split('\n') {
        if line.trim().is_empty() {
            if !blank {
                out.push(line.to_string())
            }
            blank = true;
            if prev.is_some() && count > 1 {
                out.push(format!("  ... ({} duplicate lines)", count - 1));
            }
            prev = None;
            count = 0;
            continue;
        }
        blank = false;
        if Some(line) == prev {
            count += 1;
            continue;
        }
        if prev.is_some() && count > 1 {
            out.push(format!("  ... ({} duplicate lines)", count - 1));
        }
        out.push(line.to_string());
        prev = Some(line);
        count = 1;
    }
    if prev.is_some() && count > 1 {
        out.push(format!("  ... ({} duplicate lines)", count - 1));
    }
    Ok(Value::String(out.join("\n")))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain() {
        assert_eq!(
            dedup_log(Value::String("a".into())).unwrap(),
            Value::String("a".into())
        );
    }
    #[test]
    fn dup() {
        assert_eq!(
            dedup_log(Value::String("a\na".into())).unwrap(),
            Value::String("a\n  ... (1 duplicate lines)".into())
        );
    }
    #[test]
    fn bad() {
        assert!(dedup_log(Value::Null).is_err());
    }
}
