use serde_json::{Map, Value};

const ACTIONS: &[&str] = &[
    "run",
    "pause",
    "cont",
    "pass",
    "bench",
    "fail",
    "output",
    "skip",
    "start",
    "build-output",
    "build-fail",
];

fn split_text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    match value {
        Value::String(text) => Ok(text),
        Value::Null => {
            Err("TypeError: Cannot read properties of null (reading 'split')".to_string())
        }
        _ => Err(format!(
            "TypeError: {name}.split is not a function or its return value is not iterable"
        )),
    }
}

fn parse_event(line: &str) -> Option<Map<String, Value>> {
    let trimmed = line.trim().trim_start_matches('\u{feff}');
    if !trimmed.starts_with('{') {
        return None;
    }
    let value: Value = serde_json::from_str(trimmed).ok()?;
    match value {
        Value::Object(object) => Some(object),
        _ => None,
    }
}

fn valid_event(event: &Map<String, Value>) -> bool {
    event
        .get("Action")
        .and_then(Value::as_str)
        .is_some_and(|action| ACTIONS.contains(&action))
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::String(value)) => !value.is_empty(),
        Some(Value::Number(number)) => number.as_f64().is_some_and(|number| number != 0.0),
        Some(Value::Array(values)) => !values.is_empty(),
        Some(Value::Object(_)) => true,
        Some(Value::Bool(true)) => true,
    }
}

// file.js:20
pub fn is_go_test_json(text: Value) -> Result<Value, String> {
    let text = split_text(&text, "text")?;
    for raw in text.split('\n') {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with("go: downloading ") {
            continue;
        }
        let Some(event) = parse_event(trimmed) else {
            return Ok(Value::Bool(false));
        };
        if !valid_event(&event) {
            return Ok(Value::Bool(false));
        }
        if truthy(event.get("Package"))
            || truthy(event.get("Test"))
            || event.contains_key("Output")
            || event.contains_key("Elapsed")
        {
            return Ok(Value::Bool(true));
        }
    }
    Ok(Value::Bool(false))
}

struct Package {
    name: String,
    pass: usize,
    fail: usize,
    skip: usize,
    failed_tests: Vec<String>,
    package_output: Vec<String>,
    build_errors: Vec<String>,
    build_failed: bool,
    build_import: Option<String>,
    package_failed: bool,
}

fn package<'a>(packages: &'a mut Vec<Package>, name: &str) -> &'a mut Package {
    if let Some(index) = packages.iter().position(|pkg| pkg.name == name) {
        return &mut packages[index];
    }
    packages.push(Package {
        name: name.to_string(),
        pass: 0,
        fail: 0,
        skip: 0,
        failed_tests: Vec::new(),
        package_output: Vec::new(),
        build_errors: Vec::new(),
        build_failed: false,
        build_import: None,
        package_failed: false,
    });
    let index = packages.len() - 1;
    &mut packages[index]
}

fn compact_package(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

// file.js:34
#[expect(
    clippy::too_many_lines,
    reason = "Mirrors the source's ordered event aggregation"
)]
pub fn go_test(input: Value) -> Result<Value, String> {
    let text = split_text(&input, "input")?;
    if !is_go_test_json(input.clone())?.as_bool().unwrap_or(false) {
        return Ok(Value::String(text.to_string()));
    }

    let mut packages = Vec::<Package>::new();
    let mut build_by_import = std::collections::BTreeMap::<String, Vec<String>>::new();
    let mut outputs_by_test = std::collections::BTreeMap::<String, Vec<String>>::new();
    let mut residual = Vec::<String>::new();

    for raw in text.split('\n') {
        let Some(event) = parse_event(raw) else {
            if !raw.trim().is_empty() {
                residual.push(raw.to_string());
            }
            continue;
        };
        if !valid_event(&event) {
            if !raw.trim().is_empty() {
                residual.push(raw.to_string());
            }
            continue;
        }
        let action = event.get("Action").and_then(Value::as_str).unwrap_or("");
        if action == "build-output" {
            if let (Some(import), Some(output)) = (
                event.get("ImportPath").and_then(Value::as_str),
                event.get("Output").and_then(Value::as_str),
            ) {
                build_by_import
                    .entry(import.to_string())
                    .or_default()
                    .push(output.trim_end().to_string());
            }
            continue;
        }
        if action == "build-fail" {
            continue;
        }
        let name = event
            .get("Package")
            .and_then(Value::as_str)
            .unwrap_or("unknown");
        let pkg = package(&mut packages, name);
        if action == "output" {
            if let Some(output) = event.get("Output").and_then(Value::as_str) {
                if event.contains_key("Test") {
                    let key = format!(
                        "{}\0{}",
                        name,
                        event.get("Test").and_then(Value::as_str).unwrap_or("")
                    );
                    outputs_by_test
                        .entry(key)
                        .or_default()
                        .push(output.trim_end().to_string());
                } else if !output.trim().is_empty() {
                    pkg.package_output.push(output.trim_end().to_string());
                }
            }
            continue;
        }
        if action == "pass" && event.contains_key("Test") {
            pkg.pass += 1;
            continue;
        }
        if action == "skip" && event.contains_key("Test") {
            pkg.skip += 1;
            continue;
        }
        if action != "fail" {
            continue;
        }
        if let Some(test) = event.get("Test").and_then(Value::as_str) {
            pkg.fail += 1;
            pkg.failed_tests.push(test.to_string());
        } else if let Some(import) = event.get("FailedBuild").and_then(Value::as_str) {
            pkg.build_failed = true;
            pkg.build_import = Some(import.to_string());
        } else {
            pkg.package_failed = true;
        }
    }

    let mut total_pass = 0;
    let mut total_fail = 0;
    let mut total_skip = 0;
    let mut total_build_fail = 0;
    let mut total_package_fail = 0;
    for pkg in &mut packages {
        total_pass += pkg.pass;
        total_fail += pkg.fail;
        total_skip += pkg.skip;
        if pkg.build_failed {
            pkg.build_errors = pkg
                .build_import
                .as_ref()
                .and_then(|key| build_by_import.get(key))
                .cloned()
                .unwrap_or_default();
            total_build_fail += 1;
        }
        if pkg.package_failed && pkg.fail == 0 && !pkg.build_failed {
            total_package_fail += 1;
        }
    }
    if total_pass == 0 && total_fail == 0 && total_build_fail == 0 && total_package_fail == 0 {
        return Ok(Value::String(text.to_string()));
    }

    let failed = total_fail + total_build_fail + total_package_fail;
    let skipped = if total_skip > 0 {
        format!(", {total_skip} skipped")
    } else {
        String::new()
    };
    let mut out = vec![format!(
        "Go test: {total_pass} passed, {failed} failed{skipped} in {} packages",
        packages.len()
    )];
    for pkg in &packages {
        if !pkg.package_failed || pkg.fail > 0 || pkg.build_failed {
            continue;
        }
        out.push(format!("\n{} [FAIL]", compact_package(&pkg.name)));
        for line in &pkg.package_output {
            out.push(format!("  {}", line.trim()));
        }
    }
    for pkg in &packages {
        if !pkg.build_failed {
            continue;
        }
        out.push(format!("\n{} [build failed]", compact_package(&pkg.name)));
        for line in &pkg.build_errors {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('#') {
                out.push(format!("  {trimmed}"));
            }
        }
    }
    for pkg in &packages {
        if pkg.fail == 0 {
            continue;
        }
        out.push(format!(
            "\n{} ({} passed, {} failed)",
            compact_package(&pkg.name),
            pkg.pass,
            pkg.fail
        ));
        for test in &pkg.failed_tests {
            out.push(format!("  [FAIL] {test}"));
            let key = format!("{}\0{test}", pkg.name);
            if let Some(lines) = outputs_by_test.get(&key) {
                for line in lines {
                    out.push(format!("     {}", line.trim()));
                }
            }
        }
    }
    let residual_text = residual.join("\n").trim_end_matches('\n').to_string();
    if !residual_text.trim().is_empty() {
        out.push(format!("\n{residual_text}"));
    }
    Ok(Value::String(
        out.join("\n").trim_end_matches('\n').to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_valid_stream() {
        assert_eq!(
            is_go_test_json(Value::String(
                r#"{"Action":"pass","Package":"p","Test":"T"}"#.into()
            ))
            .unwrap(),
            Value::Bool(true)
        );
    }

    #[test]
    fn preserves_non_stream() {
        assert_eq!(
            go_test(Value::String("x".into())).unwrap(),
            Value::String("x".into())
        );
    }

    #[test]
    fn rejects_non_string() {
        assert!(go_test(Value::Null).is_err());
    }
}
