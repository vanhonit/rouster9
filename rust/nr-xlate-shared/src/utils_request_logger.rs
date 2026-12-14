//! Port of `open-sse/utils/requestLogger.js`.
#![forbid(unsafe_code)]

mod pinned;

use serde_json::{Value, json};

fn logger() -> Value {
    json!({
        "sessionPath": null,
        "logClientRawRequest": {"$function": "logClientRawRequest"},
        "logRawRequest": {"$function": "logRawRequest"},
        "logOpenAIRequest": {"$function": "logOpenAIRequest"},
        "logTargetRequest": {"$function": "logTargetRequest"},
        "logProviderResponse": {"$function": "logProviderResponse"},
        "appendProviderChunk": {"$function": "appendProviderChunk"},
        "appendOpenAIChunk": {"$function": "appendOpenAIChunk"},
        "logConvertedResponse": {"$function": "logConvertedResponse"},
        "appendConvertedChunk": {"$function": "appendConvertedChunk"},
        "logError": {"$function": "logError"}
    })
}

/// file.js:117-229
pub async fn create_request_logger(
    _source_format: String,
    _target_format: String,
    _model: String,
) -> Result<Value, String> {
    let _ = pinned::now_ms();
    Ok(logger())
}

/// file.js:234-260
pub fn log_error(provider: Value, arg1: Value, _stdout: &mut String) -> Result<(), String> {
    if arg1.is_null() {
        return Err(
            "TypeError: Cannot destructure property 'error' of 'object null' as it is null."
                .to_string(),
        );
    }
    let _ = provider;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn logger_has_session_path() {
        assert_eq!(logger()["sessionPath"], Value::Null);
    }
    #[test]
    fn logger_has_methods() {
        assert!(logger()["logError"]["$function"].is_string());
    }
    #[test]
    fn null_error_arg_throws() {
        assert!(log_error(Value::Null, Value::Null, &mut String::new()).is_err());
    }
}
