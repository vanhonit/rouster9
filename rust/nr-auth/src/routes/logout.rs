use super::{CookieAction, RouteResponse, response};
use serde_json::json;
/// logout/route.js:5-11
pub fn logout() -> RouteResponse {
    response(
        200,
        json!({"success":true}),
        vec![("Cache-Control", "no-store".into())],
        vec![
            CookieAction::Delete { name: "auth_token" },
            CookieAction::Delete { name: "oidc_state" },
            CookieAction::Delete { name: "oidc_nonce" },
            CookieAction::Delete {
                name: "oidc_code_verifier",
            },
        ],
    )
}
