use serde_json::Value;

const CAP: usize = 100; // open-sse/rtk/constants.js GIT_DIFF_HUNK_MAX_LINES

fn limit(value: Option<f64>) -> f64 {
    value.unwrap_or(500.0)
}

// file.js:5-89
pub fn git_diff(diff: Value, max: Option<f64>) -> Result<Value, String> {
    let s = diff
        .as_str()
        .ok_or_else(|| "TypeError: diff.split is not a function".to_string())?;
    let limit = limit(max);
    let mut out = Vec::new();
    let mut file = String::new();
    let mut add = 0;
    let mut rem = 0;
    let mut in_hunk = false;
    let mut shown = 0;
    let mut skipped = 0;
    let mut trunc = false;

    for line in s.split('\n') {
        if line.starts_with("diff --git") {
            if skipped > 0 {
                out.push(format!("  ... ({} lines truncated)", skipped));
                trunc = true;
                skipped = 0;
            }
            if !file.is_empty() && (add > 0 || rem > 0) {
                out.push(format!("  +{} -{}", add, rem));
            }
            file = line.split(" b/").skip(1).collect::<Vec<_>>().join(" b/");
            if file.is_empty() {
                file = "unknown".into();
            }
            out.push(format!("\n{}", file));
            add = 0;
            rem = 0;
            in_hunk = false;
            shown = 0;
        } else if line.starts_with("@@") {
            if skipped > 0 {
                out.push(format!("  ... ({} lines truncated)", skipped));
                trunc = true;
                skipped = 0;
            }
            in_hunk = true;
            shown = 0;
            out.push(format!("  {}", line));
        } else if in_hunk {
            let change = line.starts_with('+') && !line.starts_with("+++");
            let deletion = line.starts_with('-') && !line.starts_with("---");
            if change || deletion {
                if change {
                    add += 1;
                } else {
                    rem += 1;
                }
                if shown < CAP {
                    out.push(format!("  {}", line));
                    shown += 1;
                } else {
                    skipped += 1;
                }
            } else if shown < CAP && !line.starts_with('\\') && shown > 0 {
                out.push(format!("  {}", line));
                shown += 1;
            }
        }
        if (out.len() as f64) >= limit {
            out.push("\n... (more changes truncated)".into());
            trunc = true;
            break;
        }
    }
    if skipped > 0 {
        out.push(format!("  ... ({} lines truncated)", skipped));
        trunc = true;
    }
    if !file.is_empty() && (add > 0 || rem > 0) {
        out.push(format!("  +{} -{}", add, rem));
    }
    if trunc {
        out.push("[full diff: rtk git diff --no-compact]".into());
    }
    Ok(Value::String(out.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty() {
        assert_eq!(
            git_diff(Value::String("".into()), None).unwrap(),
            Value::String("".into())
        );
    }

    #[test]
    fn header() {
        assert!(git_diff(Value::String("diff --git a/a b/a".into()), None).is_ok());
    }

    #[test]
    fn bad() {
        assert!(git_diff(Value::Null, None).is_err());
    }
}
