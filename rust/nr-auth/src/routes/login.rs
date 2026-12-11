use super::{
    Body, CookieAction, RouteRequest, RouteResponse, header, is_oidc_configured,
    is_saml_configured, js_to_string, js_truthy, js_typeof, parse_error_body, prop, prop_str,
    prop_true, response,
};
use crate::dashboard_session::{
    SESSION_MAX_AGE_SEC, bcryptjs_salt_error, create_dashboard_auth_token,
};
use crate::guard::is_local_request;
use crate::login_limiter::{LoginLimiter, select_client_ip};
use serde_json::{Value, json};

const RESET_HINT: &str =
    "Forgot password? Reset to default via 9Router CLI → Settings → Reset Password to Default.";
const DEFAULT_PASSWORD: &str = "123456";

fn error500(message: &str) -> RouteResponse {
    response(500, json!({"error":message}), vec![], vec![])
}

fn locked(seconds: u64) -> RouteResponse {
    response(
        429,
        json!({
            "error": format!("Too many failed attempts. Try again in {seconds}s. {RESET_HINT}"),
            "retryAfter": seconds,
            "resetHint": RESET_HINT,
        }),
        vec![("Retry-After", seconds.to_string())],
        vec![],
    )
}

/// `isTunnelRequest`: the Host header's name equals the hostname of a configured tunnel URL.
/// `new URL(String(value))` throws `Invalid URL` for anything that is not a URL.
fn tunnel(req: &RouteRequest<'_>, settings: &Value) -> Result<bool, String> {
    let host = header(req, "host")
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_lowercase();
    for key in ["tunnelUrl", "tailscaleUrl"] {
        if let Some(value) = prop(settings, key).filter(|v| js_truthy(v)) {
            let url =
                url::Url::parse(&js_to_string(value)).map_err(|_| "Invalid URL".to_owned())?;
            if url.host_str().is_some_and(|h| h.to_lowercase() == host) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// `ssoType = settings.ssoType || (authMode === "saml" ? "saml" : "oidc")`, then compared with
/// `===`: a truthy value that is not a string equals neither.
fn sso_type(settings: &Value, mode: &str) -> (bool, bool) {
    match prop(settings, "ssoType").filter(|v| js_truthy(v)) {
        Some(Value::String(s)) => (s == "saml", s == "oidc"),
        Some(_) => (false, false),
        None => (mode == "saml", mode != "saml"),
    }
}

/// `bcrypt.compare(password, hash)` of bcryptjs: a non-string argument rejects, a hash that is
/// not 60 UTF-16 units long resolves false, a bad salt rejects with its message.
fn bcrypt_compare(password: Option<&Value>, hash: &Value) -> Result<bool, String> {
    if js_typeof(password) != "string" || js_typeof(Some(hash)) != "string" {
        return Err(format!(
            "Illegal arguments: {}, {}",
            js_typeof(password),
            js_typeof(Some(hash))
        ));
    }
    let text = password.and_then(Value::as_str).unwrap_or("");
    let stored = hash.as_str().unwrap_or("");
    if stored.encode_utf16().count() != 60 {
        return Ok(false);
    }
    if let Some(message) = bcryptjs_salt_error(stored) {
        return Err(message);
    }
    // bcryptjs compares the computed hash with the stored text itself: no error after the salt.
    Ok(bcrypt::verify(text, stored).unwrap_or(false))
}

/// auth/login/route.js:21-110
pub fn login(req: &RouteRequest<'_>, limiter: &mut LoginLimiter) -> RouteResponse {
    let ip = select_client_ip(req.peer_token_env, req.guard.headers, req.trust_proxy);
    let now = req.now_ms.max(0) as u64;
    if let Some(seconds) = limiter.check_lock(&ip, now).retry_after {
        return locked(seconds);
    }
    // `const { password } = await request.json()`
    let password = match req.body {
        Body::ParseError(error) => {
            return RouteResponse {
                status: 500,
                headers: vec![],
                body: parse_error_body(error),
                cookies: vec![],
            };
        }
        Body::Json(Value::Null) => {
            return error500(
                "Cannot destructure property 'password' of '(intermediate value)' as it is null.",
            );
        }
        Body::Json(value) => prop(value, "password"),
    };
    let settings = req.settings;
    match tunnel(req, settings) {
        Err(message) => return error500(&message),
        Ok(true) if !prop_true(settings, "tunnelDashboardAccess") => {
            return response(
                403,
                json!({"error":"Dashboard access via tunnel is disabled"}),
                vec![],
                vec![],
            );
        }
        Ok(_) => {}
    }
    let mode = prop_str(settings, "authMode").unwrap_or("");
    if ["sso", "saml", "oidc"].contains(&mode) {
        let (saml, oidc) = sso_type(settings, mode);
        if saml && is_saml_configured(settings) {
            return response(
                403,
                json!({"error":"Password login is disabled. Use SAML SSO sign in."}),
                vec![],
                vec![],
            );
        }
        if oidc {
            match is_oidc_configured(settings) {
                Ok(true) => {
                    return response(
                        403,
                        json!({"error":"Password login is disabled. Use OIDC sign in."}),
                        vec![],
                        vec![],
                    );
                }
                Err(message) => return error500(&message),
                Ok(false) => {}
            }
        }
    }
    let stored = prop(settings, "password").filter(|v| js_truthy(v));
    let valid = match stored {
        Some(hash) => match bcrypt_compare(password, hash) {
            Ok(valid) => valid,
            Err(message) => return error500(&message),
        },
        None => match password {
            Some(Value::String(text)) => {
                Some(text.as_str())
                    == req
                        .initial_password
                        .filter(|p| !p.is_empty())
                        .or(Some(DEFAULT_PASSWORD))
            }
            _ => false,
        },
    };
    if valid {
        limiter.record_success(&ip);
        let initial_password = req.initial_password.filter(|p| !p.is_empty());
        if stored.is_none() && initial_password.is_none() && !is_local_request(&req.guard) {
            return response(
                403,
                json!({
                    "success": false,
                    "error": "Default password must be changed before remote access. Change it from the local machine (or set INITIAL_PASSWORD).",
                    "mustChangePassword": true,
                }),
                vec![("Cache-Control", "no-store".to_owned())],
                vec![],
            );
        }
        let token =
            match create_dashboard_auth_token(req.jwt_secret, serde_json::Map::new(), now / 1000) {
                Ok(token) => token,
                Err(error) => return error500(&error.to_string()),
            };
        // shouldUseSecureCookie: AUTH_COOKIE_SECURE === "true" or x-forwarded-proto === "https".
        let secure = req.auth_cookie_secure
            || req
                .guard
                .headers
                .get("x-forwarded-proto")
                .is_some_and(|v| v == "https");
        return response(
            200,
            json!({"success":true,"mustChangePassword":false}),
            vec![("Cache-Control", "no-store".to_owned())],
            vec![CookieAction::Set {
                name: "auth_token",
                value: token,
                expires_ms: req.now_ms + (SESSION_MAX_AGE_SEC as i64) * 1000,
                max_age: SESSION_MAX_AGE_SEC,
                secure,
            }],
        );
    }
    let failure = limiter.record_fail(&ip, now);
    if let Some(seconds) = limiter.check_lock(&ip, now).retry_after {
        return locked(seconds);
    }
    response(
        401,
        json!({
            "error": format!(
                "Invalid password. {} attempt(s) left before lockout.",
                failure.remaining_before_lock
            ),
            "remainingBeforeLock": failure.remaining_before_lock,
        }),
        vec![],
        vec![],
    )
}
