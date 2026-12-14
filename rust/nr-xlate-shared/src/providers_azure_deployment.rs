//! Rust port of `open-sse/providers/azureDeployment.js`.
#![forbid(unsafe_code)]

use serde_json::{Value, json};

// file.js:1-3
pub fn parse_azure_deployment_names(names: Value) -> Result<Value, String> {
    let input = match names {
        Value::String(value) => value,
        Value::Null => {
            return Err("TypeError: Cannot read properties of null (reading 'split')".into());
        }
        _ => return Err("TypeError: names.split is not a function".into()),
    };
    let mut result = Vec::new();
    for item in input.split(',') {
        let name = item.trim();
        if !name.is_empty() && !result.iter().any(|existing| existing == name) {
            result.push(name.to_string());
        }
    }
    Ok(json!(result))
}

// file.js:5-9
pub fn get_azure_deployment_pool(data: Value) -> Result<Value, String> {
    let Value::Object(object) = data else {
        return Ok(json!([]));
    };
    if object.get("deploymentMode") != Some(&Value::String("pool".into())) {
        return Ok(json!([]));
    }
    let Some(Value::Array(models)) = object.get("enabledModels") else {
        return Ok(json!([]));
    };
    let result = models
        .iter()
        .filter_map(|value| value.as_str())
        .filter_map(|value| {
            let trimmed = value.trim();
            (!trimmed.is_empty()).then_some(trimmed.to_string())
        })
        .collect::<Vec<_>>();
    Ok(json!(result))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unique_trimmed_names() {
        assert_eq!(
            parse_azure_deployment_names(json!(" a, b, a ")),
            Ok(json!(["a", "b"]))
        );
    }

    #[test]
    fn rejects_non_strings() {
        assert!(parse_azure_deployment_names(json!(null)).is_err());
    }

    #[test]
    fn filters_pool_models() {
        assert_eq!(
            get_azure_deployment_pool(
                json!({"deploymentMode":"pool", "enabledModels":[" a ", 2, ""]})
            ),
            Ok(json!(["a"]))
        );
    }
}
