//! Port of `open-sse/handlers/chatCore/requestDetail.js:16-21,83-99`.
use serde_json::{Value, json};

fn prop(v: &Value, key: &str) -> Value {
    v.get(key).cloned().unwrap_or_else(nr_jsw::undefined)
}

/// `extractRequestConfig` (`requestDetail.js:16-21`).
pub fn extract_request_config(
    body: &Value,
    model: &Value,
    provider: &Value,
    stream: bool,
) -> Value {
    // Source `open-sse/handlers/chatCore.js:437,512`: extractRequestConfig(body, stream)
    // reads the current body.model. Claude keeps the handler's provider/model body; other
    // paths resolve the model before request-detail capture.
    let request_model = if provider.as_str() == Some("claude") {
        prop(body, "model")
    } else {
        model.clone()
    };
    let messages = prop(body, "messages");
    let mut out = json!({
        "messages": if messages.is_truthy() { messages } else { json!([]) },
        "model": request_model,
        "stream": stream,
    });
    for key in [
        "temperature",
        "top_p",
        "top_k",
        "max_tokens",
        "max_completion_tokens",
        "thinking",
        "reasoning",
        "enable_thinking",
        "presence_penalty",
        "frequency_penalty",
        "seed",
        "stop",
        "tools",
        "tool_choice",
        "response_format",
        "prediction",
        "store",
        "metadata",
        "n",
        "logprobs",
        "top_logprobs",
        "logit_bias",
        "user",
        "parallel_tool_calls",
    ] {
        let value = prop(body, key);
        if !nr_jsw::is_undefined(&value) {
            out[key] = value;
        }
    }
    out
}

/// `buildRequestDetail` (`requestDetail.js:83-99`). The caller supplies the clock-derived timestamp.
pub fn build_request_detail(base: Value, timestamp: String, endpoint: Value, id: Value) -> Value {
    let provider = prop(&base, "provider");
    let provider = if provider.is_truthy() {
        provider
    } else {
        json!("unknown")
    };
    let model = prop(&base, "model");
    let model = if model.is_truthy() {
        model
    } else {
        json!("unknown")
    };
    let connection = prop(&base, "connectionId");
    let connection = if connection.is_truthy() {
        connection
    } else {
        nr_jsw::undefined()
    };
    let provider_request = prop(&base, "providerRequest");
    let provider_request = if provider_request.is_truthy() {
        provider_request
    } else {
        Value::Null
    };
    let provider_response = prop(&base, "providerResponse");
    let provider_response = if provider_response.is_truthy() {
        provider_response
    } else {
        Value::Null
    };
    // `open-sse/handlers/chatCore/streamingHandler.js:114`: preserve the disabled marker.
    let pxpipe = prop(&base, "pxpipe");
    let pxpipe = if nr_jsw::is_undefined(&pxpipe) {
        json!({"$undefined": true})
    } else {
        pxpipe
    };
    let status = prop(&base, "status");
    let status = if status.is_truthy() {
        status
    } else {
        json!("success")
    };
    let tokens = prop(&base, "tokens");
    let tokens = if tokens.is_truthy() {
        tokens
    } else {
        json!({"prompt_tokens": 0, "completion_tokens": 0})
    };
    let mut detail = json!({
        "provider": provider, "model": model, "connectionId": connection,
        "timestamp": timestamp, "latency": prop(&base, "latency"), "tokens": tokens,
        "request": prop(&base, "request"), "providerRequest": provider_request,
        "providerResponse": provider_response, "response": prop(&base, "response"),
        "pxpipe": pxpipe, "status": status,
    });
    if !nr_jsw::is_undefined(&endpoint) {
        detail["endpoint"] = endpoint;
    }
    if !nr_jsw::is_undefined(&id) {
        detail["id"] = id;
    }
    detail
}

trait Truthy {
    fn is_truthy(&self) -> bool;
}
impl Truthy for Value {
    fn is_truthy(&self) -> bool {
        nr_jsw::truthy(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolved_model_replaces_body_alias() {
        let request = extract_request_config(
            &json!({"model":"client-alias","messages":[]}),
            &json!("resolved-upstream-model"),
            &json!("openai"),
            false,
        );
        assert_eq!(request["model"], "resolved-upstream-model");
    }

    #[test]
    fn base_detail_has_no_id_and_preserves_non_streaming_response_shape() {
        let detail = build_request_detail(
            json!({
                "provider": "provider", // source field: buildRequestDetail base provider
                "model": "model", // source field: buildRequestDetail base model
                "response": {
                    "content": "content", // source field: nonStreamingHandler translatedResponse message content
                    "thinking": Value::Null, // source field: nonStreamingHandler translatedResponse reasoning_content
                    "finish_reason": "stop", // source field: nonStreamingHandler translatedResponse choice finish_reason
                },
            }),
            "timestamp".to_owned(), // source field: buildRequestDetail timestamp
            json!("endpoint"),      // source field: buildRequestDetail endpoint override
            nr_jsw::undefined(),
        );
        assert!(!detail.as_object().unwrap().contains_key("id"));
        assert_eq!(
            detail["response"],
            json!({"content": "content", "thinking": null, "finish_reason": "stop"})
        );
    }

    #[test]
    fn id_is_added_only_when_passed_as_override() {
        let detail = build_request_detail(
            json!({}),
            "timestamp".to_owned(),
            nr_jsw::undefined(),
            json!("id"), // source field: streaming handler id override
        );
        assert_eq!(detail["id"], json!("id"));
    }
}
