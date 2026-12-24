//! The pure half of the Codex browser sign-in (src/lib/oauth/providers/codex.js): the form of the
//! code exchange and the account row its answer becomes. Proof: rust/testkit/codex-signin-diff.mjs.
use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use nr_jsw::truthy;
use serde_json::{Map, Value, json};
use url::form_urlencoded;

use crate::oauth::ExchangeParameters;

/// codex.js:33-39, in the original's order.
pub fn exchange_form(parameters: &ExchangeParameters) -> String {
    form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "authorization_code")
        .append_pair("client_id", &parameters.client_id)
        .append_pair("code", &parameters.code)
        .append_pair("redirect_uri", &parameters.redirect_uri)
        .append_pair("code_verifier", &parameters.code_verifier)
        .finish()
}

/// `mapTokens` (codex.js:49-68) and the row of utils/server.js:234-242. The original also saves an
/// answer without an access token, as an account that can never work; here it is refused.
pub fn account(tokens: &Value, now_ms: i64, iso: fn(i64) -> String) -> Result<Value, String> {
    if !truthy(&tokens["access_token"]) {
        return Err("the login server sent no access token".into());
    }
    let claims = jwt_payload(&tokens["id_token"]);
    let openai = &claims["https://api.openai.com/auth"];
    let mut row = Map::new();
    let mut set = |key: &str, value: &Value| {
        if !value.is_null() {
            row.insert(key.to_owned(), value.clone());
        }
    };
    set("provider", &json!("codex"));
    set("authType", &json!("oauth"));
    set("accessToken", &tokens["access_token"]);
    set("refreshToken", &tokens["refresh_token"]);
    set("idToken", &tokens["id_token"]);
    set("expiresIn", &tokens["expires_in"]);
    set("lastRefreshAt", &json!(iso(now_ms)));
    let access = jwt_payload(&tokens["access_token"]);
    let email = first([
        &claims["email"],
        &access["email"],
        &access["preferred_username"],
        &access["sub"],
    ]);
    set("email", email);
    let mut specific = Map::new();
    for (key, value) in [
        (
            "chatgptAccountId",
            first([&openai["chatgpt_account_id"], &claims["account_id"]]),
        ),
        (
            "chatgptPlanType",
            first([&openai["chatgpt_plan_type"], &claims["plan_type"]]),
        ),
    ] {
        if !value.is_null() {
            specific.insert(key.to_owned(), value.clone());
        }
    }
    if !specific.is_empty() {
        set("providerSpecificData", &Value::Object(specific));
    }
    if truthy(&tokens["expires_in"]) {
        let life = &tokens["expires_in"];
        let seconds = life
            .as_f64()
            .or_else(|| life.as_str()?.trim().parse().ok())
            .unwrap_or(f64::NAN);
        let at = now_ms as f64 + seconds * 1000.0;
        // `new Date(value).toISOString()` throws outside this range.
        if !at.is_finite() || at.abs() > 8.64e15 {
            return Err("the login server sent an invalid expiry".into());
        }
        set("expiresAt", &json!(iso(at as i64)));
    }
    set("testStatus", &json!("active"));
    Ok(Value::Object(row))
}

/// `a || b || c`, null when none is truthy.
fn first<const N: usize>(values: [&Value; N]) -> &Value {
    let found = values.into_iter().find(|value| truthy(value));
    found.unwrap_or(&Value::Null)
}

/// `decodeJwtPayload` (providerHelpers.js:34-46). The token came straight from the login server
/// over TLS; like the original, this reads it and does not check its signature.
pub fn jwt_payload(token: &Value) -> Value {
    let Some(parts) = token
        .as_str()
        .map(|text| text.split('.').collect::<Vec<_>>())
    else {
        return Value::Null;
    };
    let [_, payload, _] = parts[..] else {
        return Value::Null;
    };
    let payload = payload.trim_end_matches('=');
    let payload = payload.replace('-', "+").replace('_', "/");
    let lenient = GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true);
    GeneralPurpose::new(&STANDARD, lenient)
        .decode(payload)
        .ok()
        .and_then(|bytes| serde_json::from_str(&String::from_utf8_lossy(&bytes)).ok())
        .unwrap_or(Value::Null)
}
