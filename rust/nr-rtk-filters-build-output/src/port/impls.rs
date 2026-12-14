use serde_json::Value;

const DEPRECATION_KEEP: usize = 3;
const NPM_WARN_KEEP: usize = 5;

fn kind(s: &str) -> Option<usize> {
    if s.strip_prefix("Compiling ").is_some() || s.to_ascii_lowercase().starts_with("compiling ") {
        Some(0)
    } else if s.to_ascii_lowercase().starts_with("downloading ")
        || s.to_ascii_lowercase().starts_with("downloaded ")
        || s.to_ascii_lowercase().starts_with("fetching ")
    {
        Some(1)
    } else if s.to_ascii_lowercase().starts_with("collecting ")
        || s.to_ascii_lowercase().starts_with("using cached ")
        || s.to_ascii_lowercase()
            .starts_with("requirement already satisfied:")
    {
        Some(2)
    } else {
        None
    }
}

pub fn build_output(input: Value) -> Result<Value, String> {
    let s = input.as_str().ok_or_else(|| {
        if input.is_null() {
            "TypeError: Cannot read properties of null (reading 'split')".to_string()
        } else {
            "TypeError: input.split is not a function".to_string()
        }
    })?;
    let mut out: Vec<Option<String>> = Vec::new();
    let mut run_kind = None;
    let mut run_lines: Vec<String> = Vec::new();
    let mut dep = 0usize;
    let mut dep_slot = None;
    let mut warn = 0usize;
    let mut warn_slot = None;
    let mut prev_blank = false;
    let flush = |out: &mut Vec<Option<String>>, rk: &mut Option<usize>, lines: &mut Vec<String>| {
        if let Some(k) = rk.take() {
            if lines.len() > 1 {
                let text = match k {
                    0 => format!("Compiled {} packages", lines.len()),
                    1 => format!("Downloaded {} packages", lines.len()),
                    _ => format!("Resolved {} pip requirement lines", lines.len()),
                };
                out.push(Some(text));
            } else {
                out.extend(lines.drain(..).map(Some));
                return;
            }
            lines.clear();
        }
    };
    for line in s.split('\n') {
        let trimmed = line.trim();
        if let Some(k) = (!trimmed.is_empty()).then(|| kind(trimmed)).flatten() {
            if run_kind != Some(k) {
                flush(&mut out, &mut run_kind, &mut run_lines);
            }
            run_kind = Some(k);
            run_lines.push(line.to_string());
            prev_blank = false;
            continue;
        }
        flush(&mut out, &mut run_kind, &mut run_lines);
        if trimmed.is_empty() {
            if !prev_blank {
                out.push(Some(line.to_string()));
            }
            prev_blank = true;
            continue;
        }
        prev_blank = false;
        let low = trimmed.to_ascii_lowercase();
        if low.starts_with("npm warn deprecated") {
            dep += 1;
            if dep <= DEPRECATION_KEEP {
                out.push(Some(line.to_string()));
            } else if dep_slot.is_none() {
                dep_slot = Some(out.len());
                out.push(None);
            }
        } else if low.starts_with("npm warn") || low.starts_with("yarn warn") {
            warn += 1;
            if warn <= NPM_WARN_KEEP {
                out.push(Some(line.to_string()));
            } else if warn_slot.is_none() {
                warn_slot = Some(out.len());
                out.push(None);
            }
        } else {
            out.push(Some(line.to_string()));
        }
    }
    flush(&mut out, &mut run_kind, &mut run_lines);
    if let Some(i) = dep_slot {
        out[i] = Some(format!(
            "... +{} more deprecated packages",
            dep - DEPRECATION_KEEP
        ));
    }
    if let Some(i) = warn_slot {
        out[i] = Some(format!("... +{} more warnings", warn - NPM_WARN_KEEP));
    }
    let result = out
        .into_iter()
        .map(|x| x.unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\n")
        .trim_end_matches('\n')
        .to_string();
    Ok(Value::String(if result.is_empty() {
        s.to_string()
    } else {
        result
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plain() {
        assert_eq!(
            build_output(Value::String("x".into())).ok(),
            Some(Value::String("x".into()))
        );
    }
    #[test]
    fn progress() {
        assert_eq!(
            build_output(Value::String("Compiling a\nCompiling b".into())).ok(),
            Some(Value::String("Compiled 2 packages".into()))
        );
    }
    #[test]
    fn bad_type() {
        assert!(build_output(Value::Null).is_err());
    }
}
