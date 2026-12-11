use super::{
    RouteResponse, is_oidc_configured, is_saml_configured, js_to_string, js_truthy, prop, response,
    trimmed_or_throw,
};
use serde_json::{Value, json};

const DEFAULT_OIDC_LABEL: &str = "Sign in with OIDC";
const DEFAULT_SAML_LABEL: &str = "Sign in with SAML SSO";

/// The body of the handler's `catch`.
fn default_body() -> RouteResponse {
    response(
        200,
        json!({
            "requireLogin": true,
            "authMode": "password",
            "ssoType": "oidc",
            "oidcConfigured": false,
            "oidcLoginLabel": DEFAULT_OIDC_LABEL,
            "samlConfigured": false,
            "samlLoginLabel": DEFAULT_SAML_LABEL,
            "hasPassword": false,
            "displayName": "Password user",
            "loginMethod": "Password",
            "authenticated": false,
            "oidcName": null,
            "oidcEmail": null,
            "oidcLogin": false,
            "samlName": null,
            "samlEmail": null,
            "samlLogin": false,
        }),
        vec![],
        vec![],
    )
}

/// `String(session?.<key> || "").trim()`: `String()` never throws, so a claim of any type
/// becomes its JavaScript string.
fn claim(session: Option<&Value>, key: &str) -> String {
    match session.and_then(|s| prop(s, key)).filter(|v| js_truthy(v)) {
        None => String::new(),
        Some(value) => js_to_string(value).trim().to_owned(),
    }
}

/// `(settings.<key> || <default>).trim() || <default>`: a truthy non-string label throws.
fn label(settings: &Value, key: &str, default: &str) -> Result<String, String> {
    let callee = format!("(settings.{key} || {default:?}).trim");
    let text = trimmed_or_throw(prop(settings, key), &callee)?;
    Ok(if text.is_empty() {
        default.to_owned()
    } else {
        text
    })
}

/// auth/status/route.js:8-68
pub fn status(settings: Result<&Value, &str>, session: Option<&Value>) -> RouteResponse {
    match settings
        .map_err(str::to_owned)
        .and_then(|s| body(s, session))
    {
        Ok(response) => response,
        Err(_) => default_body(),
    }
}

fn body(settings: &Value, session: Option<&Value>) -> Result<RouteResponse, String> {
    let value_or = |key: &str, fallback: &str| {
        prop(settings, key)
            .filter(|v| js_truthy(v))
            .cloned()
            .unwrap_or_else(|| json!(fallback))
    };
    let oidc_name = claim(session, "oidcName");
    let oidc_email = claim(session, "oidcEmail");
    let saml_name = claim(session, "samlName");
    let saml_email = claim(session, "samlEmail");
    let flag = |key: &str| session.and_then(|s| prop(s, key)).is_some_and(js_truthy);
    let (saml, oidc) = (flag("saml"), flag("oidc"));
    let fallback_name = if saml {
        "SAML user"
    } else if oidc {
        "OIDC user"
    } else {
        "Password user"
    };
    let display_name = [&saml_name, &saml_email, &oidc_name, &oidc_email]
        .into_iter()
        .find(|name| !name.is_empty())
        .map(String::as_str)
        .unwrap_or(fallback_name);
    let present = |text: &str| {
        if text.is_empty() {
            Value::Null
        } else {
            json!(text)
        }
    };
    Ok(response(
        200,
        json!({
            "requireLogin": prop(settings, "requireLogin") != Some(&Value::Bool(false)),
            "authMode": value_or("authMode", "password"),
            "ssoType": value_or("ssoType", "oidc"),
            "oidcConfigured": is_oidc_configured(settings)?,
            "oidcLoginLabel": label(settings, "oidcLoginLabel", DEFAULT_OIDC_LABEL)?,
            "samlConfigured": is_saml_configured(settings),
            "samlLoginLabel": label(settings, "samlLoginLabel", DEFAULT_SAML_LABEL)?,
            "hasPassword": prop(settings, "password").is_some_and(js_truthy),
            "displayName": display_name,
            "loginMethod": if saml { "SAML" } else if oidc { "OIDC" } else { "Password" },
            "authenticated": session.is_some(),
            "oidcName": present(&oidc_name),
            "oidcEmail": present(&oidc_email),
            "oidcLogin": oidc,
            "samlName": present(&saml_name),
            "samlEmail": present(&saml_email),
            "samlLogin": saml,
        }),
        vec![],
        vec![],
    ))
}
