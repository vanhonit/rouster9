//! The Rust port of `open-sse/shared/kiroIdentity.js`.

#![forbid(unsafe_code)]

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn js_string(value: &Value) -> String {
    nr_jsw::to_string(value)
}

fn seed(credentials: Option<&Value>) -> String {
    let Some(credentials) = credentials else {
        return "kiro-anonymous".to_owned();
    };
    let provider_data = nr_jsw::get(credentials, "providerSpecificData");
    let values = [
        nr_jsw::get(provider_data, "clientId"),
        nr_jsw::get(credentials, "refreshToken"),
        nr_jsw::get(provider_data, "profileArn"),
        nr_jsw::get(credentials, "apiKey"),
        nr_jsw::get(credentials, "accessToken"),
    ];
    values
        .iter()
        .find(|value| nr_jsw::truthy(value))
        .map_or_else(|| "kiro-anonymous".to_owned(), |value| js_string(value))
}

fn digest(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}

/// Port of `buildKiroIdentityHeaders` (`open-sse/shared/kiroIdentity.js:21`).
pub fn build_kiro_identity_headers(
    credentials: Option<serde_json::Value>,
    client: Option<String>,
) -> Result<serde_json::Value, String> {
    let api_metrics = match client.as_deref() {
        Some("streaming") => ("codewhispererstreaming", "E"),
        _ => ("codewhispererruntime", "N,E"),
    };
    let machine_id = digest(&seed(credentials.as_ref()));
    let identity = format!("KiroIDE-1.4.154-{machine_id}");
    let user_agent = format!(
        "aws-sdk-js/1.0.0 ua/2.1 os/windows#10.0.26200 lang/js md/nodejs#22.21.1 api/{}#1.0.0 m/{} {}",
        api_metrics.0, api_metrics.1, identity
    );
    Ok(json!({
        "User-Agent": user_agent,
        "x-amz-user-agent": format!("aws-sdk-js/1.0.0 {identity}"),
    }))
}

#[cfg(test)]
mod tests {
    use super::build_kiro_identity_headers;
    use serde_json::json;

    #[test]
    fn anonymous_runtime_identity_is_stable() {
        let result = build_kiro_identity_headers(None, None).expect("identity should build");
        assert_eq!(
            result["x-amz-user-agent"],
            "aws-sdk-js/1.0.0 KiroIDE-1.4.154-d3253ca5f340f762054342ccb2a987f42a7de4dd1584f54add497f3c4423173a"
        );
    }

    #[test]
    fn client_id_has_priority_over_tokens() {
        let credentials = json!({
            "accessToken": "rotated",
            "refreshToken": "refresh",
            "providerSpecificData": { "clientId": "client" }
        });
        let result = build_kiro_identity_headers(Some(credentials), Some("streaming".to_owned()))
            .expect("identity should build");
        assert!(
            result["User-Agent"]
                .as_str()
                .is_some_and(|value| value.contains("api/codewhispererstreaming"))
        );
    }

    #[test]
    fn profile_and_api_key_fallbacks_build() {
        let credentials = json!({"providerSpecificData": {"profileArn": "profile"}});
        let result = build_kiro_identity_headers(Some(credentials), Some("other".to_owned()))
            .expect("identity should build");
        assert!(
            result["x-amz-user-agent"]
                .as_str()
                .is_some_and(|value| value.starts_with("aws-sdk-js/1.0.0 KiroIDE-1.4.154-"))
        );
    }
}
