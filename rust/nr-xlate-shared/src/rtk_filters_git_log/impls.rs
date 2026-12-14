use nr_jsw::{is_undefined, to_number, to_string, truthy};
use serde_json::Value;

fn cap(value: &Value) -> f64 {
    if is_undefined(value) {
        200.0
    } else {
        to_number(value)
    }
}

fn sha(value: &str) -> bool {
    let bytes = value.as_bytes();
    (7..=40).contains(&bytes.len()) && bytes.iter().all(u8::is_ascii_hexdigit)
}

fn decorated_prefix(value: &str) -> bool {
    value.chars().all(|c| "*|/\\\\ ".contains(c))
}

fn has_commit_header(value: &str) -> bool {
    if let Some(rest) = value.strip_prefix("commit ") {
        return sha(rest);
    }
    let Some(index) = value.find("commit ") else {
        return false;
    };
    let rest = &value[index + 7..];
    let hash_len = rest.chars().take_while(char::is_ascii_hexdigit).count();
    decorated_prefix(&value[..index]) && hash_len >= 7
}

fn graph_line(value: &str) -> Option<&str> {
    let mut index = 0;
    for (position, character) in value.char_indices() {
        if !"*|/\\\\ ".contains(character) {
            index = position;
            break;
        }
        index = position + character.len_utf8();
    }
    let rest = &value[index..];
    let (hash, subject) = rest.split_once(char::is_whitespace)?;
    if sha(hash) && !subject.is_empty() {
        Some(rest)
    } else {
        None
    }
}

fn push_line(out: &mut Vec<String>, skipped: &mut usize, line: String, limit: f64) {
    if (out.len() as f64) < limit {
        out.push(line);
    } else {
        *skipped += 1;
    }
}

pub fn git_log(text: Value, max: Value) -> Result<Value, String> {
    if !truthy(&text) {
        return Ok(Value::String(String::new()));
    }
    let input = to_string(&text);
    let limit = cap(&max);
    let mut out = Vec::new();
    let mut skipped = 0;
    let mut commit = false;
    let mut subject = false;
    for raw in input.split('\n') {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if has_commit_header(trimmed) {
            commit = true;
            subject = false;
            push_line(&mut out, &mut skipped, line.into(), limit);
            continue;
        }
        if commit {
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("author:") || lower.starts_with("date:") {
                push_line(&mut out, &mut skipped, trimmed.into(), limit);
                continue;
            }
            if trimmed.is_empty() {
                continue;
            }
            if !subject && line.starts_with("    ") && !trimmed.is_empty() {
                push_line(
                    &mut out,
                    &mut skipped,
                    format!("  Subject: {trimmed}"),
                    limit,
                );
                subject = true;
                continue;
            }
            if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit())
                && trimmed.contains(" file")
            {
                push_line(&mut out, &mut skipped, format!("  {trimmed}"), limit);
                continue;
            }
            if trimmed.starts_with("diff --git ") {
                push_line(
                    &mut out,
                    &mut skipped,
                    "  ... diff body omitted".into(),
                    limit,
                );
            }
            continue;
        }
        if let Some(graph) = graph_line(trimmed) {
            push_line(&mut out, &mut skipped, graph.into(), limit);
            continue;
        }
        if trimmed.chars().any(char::is_whitespace) {
            let first = trimmed.split_whitespace().next().unwrap_or_default();
            if sha(first) {
                push_line(&mut out, &mut skipped, trimmed.into(), limit);
                continue;
            }
        }
        if decorated_prefix(trimmed) && trimmed.chars().any(|c| "*|/\\\\".contains(c)) {
            continue;
        }
        push_line(&mut out, &mut skipped, trimmed.into(), limit);
    }
    if skipped > 0 {
        out.push(format!("... ({skipped} more lines)"));
    }
    let result = out.join("\n");
    if result.is_empty() && !input.is_empty() || result.len() > input.len() {
        Ok(Value::String(input))
    } else {
        Ok(Value::String(result))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty() {
        assert_eq!(
            git_log(Value::String("".into()), nr_jsw::undefined()).unwrap(),
            Value::String("".into())
        );
    }
    #[test]
    fn plain() {
        assert!(git_log(Value::String("abc1234 subject".into()), nr_jsw::undefined()).is_ok());
    }
    #[test]
    fn bad() {
        assert!(git_log(Value::Null, nr_jsw::undefined()).is_ok());
    }
}
