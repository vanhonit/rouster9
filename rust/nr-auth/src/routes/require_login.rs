use super::{RouteResponse, response};
use serde_json::{Value, json};
/// settings/require-login/route.js:4-13
pub fn require_login(settings: Result<&Value, &str>) -> RouteResponse {
    match settings {
        Ok(s) => response(
            200,
            json!({
                "requireLogin": s.get("requireLogin").and_then(Value::as_bool) != Some(false),
                "tunnelDashboardAccess": s.get("tunnelDashboardAccess").and_then(Value::as_bool) != Some(false),
                "tunnelUrl": s.get("tunnelUrl").and_then(Value::as_str).unwrap_or(""),
                "tailscaleUrl": s.get("tailscaleUrl").and_then(Value::as_str).unwrap_or(""),
            }),
            vec![],
            vec![],
        ),
        Err(_) => response(200, json!({"requireLogin":true}), vec![], vec![]),
    }
}
