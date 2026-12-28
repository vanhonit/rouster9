//! Pure route cores for the dashboard authentication handlers.
//!
//! Every function is the decision and the response of one handler of `src/app/api/*/route.js`:
//! no I/O, no HTTP types. The caller reads the settings row and the request, and writes back the
//! status, the headers the handler sets itself, the body text (`NextResponse.json` output) and
//! the cookie actions (serialized with `cookies::serialize`).

use crate::guard::GuardRequest;
use crate::login_limiter::LoginLimiter;
use crate::v8_json::ParseError;
use serde_json::Value;

pub mod cookies;
pub mod login;
pub mod logout;
pub mod require_login;
pub mod status;

/// The request body after `await request.json()`.
pub enum Body<'a> {
    Json(&'a Value),
    /// The body was not JSON: V8's `SyntaxError`, whose message the handler returns as a 500
    /// (`v8_json::parse_exact` produces it).
    ParseError(&'a ParseError),
}

/// Everything a handler reads besides its own state.
pub struct RouteRequest<'a> {
    pub guard: GuardRequest<'a>,
    pub body: Body<'a>,
    /// The settings row, as JSON.
    pub settings: &'a Value,
    pub session: Option<&'a Value>,
    /// `process.env.INITIAL_PASSWORD` (Some("") when it is set to the empty string: falsy).
    pub initial_password: Option<&'a str>,
    /// `process.env.TRUST_PROXY === "true"`.
    pub trust_proxy: bool,
    pub peer_token_env: Option<&'a str>,
    /// `loadJwtSecret()`.
    pub jwt_secret: &'a str,
    /// `process.env.AUTH_COOKIE_SECURE === "true"`.
    pub auth_cookie_secure: bool,
    /// `Date.now()`.
    pub now_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CookieAction {
    Set {
        name: &'static str,
        value: String,
        /// When the cookie expires, in milliseconds since the epoch.
        expires_ms: i64,
        max_age: u64,
        secure: bool,
    },
    Delete {
        name: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteResponse {
    pub status: u16,
    /// Only what the handler sets itself (`Cache-Control`, `Retry-After`), in source order.
    pub headers: Vec<(&'static str, String)>,
    /// The exact text `NextResponse.json` produces.
    pub body: String,
    pub cookies: Vec<CookieAction>,
}

/// `GET /api/settings/require-login`
pub fn require_login(settings: Result<&Value, &str>) -> RouteResponse {
    require_login::require_login(settings)
}

/// `POST /api/auth/logout`
pub fn logout() -> RouteResponse {
    logout::logout()
}

/// `GET /api/auth/status`; `session` is what `getDashboardAuthSession` returned.
pub fn status(settings: Result<&Value, &str>, session: Option<&Value>) -> RouteResponse {
    status::status(settings, session)
}

/// `POST /api/auth/login`
pub fn login(req: &RouteRequest<'_>, limiter: &mut LoginLimiter) -> RouteResponse {
    login::login(req, limiter)
}

/// `typeof value` of a JSON value, `undefined` for a missing property.
pub(crate) fn js_typeof(v: Option<&Value>) -> &'static str {
    match v {
        None => "undefined",
        Some(Value::Null) | Some(Value::Array(_)) | Some(Value::Object(_)) => "object",
        Some(Value::Bool(_)) => "boolean",
        Some(Value::Number(_)) => "number",
        Some(Value::String(_)) => "string",
    }
}

/// JavaScript truthiness.
pub(crate) fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null | Value::Bool(false) => false,
        Value::Bool(true) | Value::Array(_) | Value::Object(_) => true,
        Value::String(s) => !s.is_empty(),
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
    }
}

/// `String(value)` for a JSON value (`[1,2]` gives `1,2`, an object `[object Object]`).
pub(crate) fn js_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".to_owned(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => js_number_to_string(n.as_f64().unwrap_or(f64::NAN)),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_to_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `Number.prototype.toString()`: shortest digits, plain notation from 1e-6 to under 1e21,
/// otherwise `d.ddde+x` / `d.ddde-x`.
pub(crate) fn js_number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_owned();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if x == 0.0 {
        return "0".to_owned();
    }
    let negative = x < 0.0;
    // Rust prints the shortest round-trip digits as `d.ddde<exp>` (exp is the power of the
    // first digit), which is exactly the information JavaScript's formatter starts from.
    let scientific = format!("{:e}", x.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    // `n` is the position of the decimal point: the value is 0.digits times 10^n.
    let n = exponent.parse::<i32>().unwrap_or(0) + 1;
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if k <= n && n <= 21 {
        out.push_str(&digits);
        out.extend(std::iter::repeat_n('0', (n - k) as usize));
    } else if 0 < n && n <= 21 {
        out.push_str(&digits[..n as usize]);
        out.push('.');
        out.push_str(&digits[n as usize..]);
    } else if -6 < n && n <= 0 {
        out.push_str("0.");
        out.extend(std::iter::repeat_n('0', (-n) as usize));
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        let e = n - 1;
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.unsigned_abs().to_string());
    }
    out
}

/// `value.trim()` where the source writes `(x || "").trim()`: a falsy value is the empty string,
/// a truthy non-string throws the TypeError V8 reports for that call site.
pub(crate) fn trimmed_or_throw(value: Option<&Value>, callee: &str) -> Result<String, String> {
    match value.filter(|v| js_truthy(v)) {
        None => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.trim().to_owned()),
        Some(_) => Err(format!("{callee} is not a function")),
    }
}

/// The 500 body of a handler whose `await request.json()` failed.
pub(crate) fn parse_error_body(error: &ParseError) -> String {
    // Spliced, not serialized again: a lone surrogate in the message stays V8's `\ud83d`.
    format!("{{\"error\":{}}}", error.json())
}

/// `isSamlConfigured` (src/lib/auth/saml.js): `Boolean(settings?.samlEntryPoint && settings?.samlCert)`.
pub(crate) fn is_saml_configured(settings: &Value) -> bool {
    ["samlEntryPoint", "samlCert"]
        .iter()
        .all(|key| prop(settings, key).is_some_and(js_truthy))
}

/// `isOidcConfigured` (src/lib/auth/oidc.js): three operands of `&&`, each evaluated only after
/// the previous one; the messages are V8's for the two places that file calls `.trim()`.
pub(crate) fn is_oidc_configured(settings: &Value) -> Result<bool, String> {
    let issuer = trimmed_or_throw(prop(settings, "oidcIssuerUrl"), "(value || \"\").trim")?;
    if issuer.trim_end_matches('/').is_empty() {
        return Ok(false);
    }
    let client_id = trimmed_or_throw(
        prop(settings, "oidcClientId"),
        "((intermediate value) || \"\").trim",
    )?;
    if client_id.is_empty() {
        return Ok(false);
    }
    let secret = trimmed_or_throw(
        prop(settings, "oidcClientSecret"),
        "((intermediate value) || \"\").trim",
    )?;
    Ok(!secret.is_empty())
}

fn json(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_else(|_| "{}".to_owned())
}

fn response(
    status: u16,
    body: Value,
    headers: Vec<(&'static str, String)>,
    cookies: Vec<CookieAction>,
) -> RouteResponse {
    RouteResponse {
        status,
        headers,
        body: json(&body),
        cookies,
    }
}

fn header<'a>(r: &'a RouteRequest<'a>, n: &str) -> Option<&'a str> {
    r.guard.headers.get(n).map(String::as_str)
}

fn prop<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(k))
}

fn prop_str<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    prop(v, k).and_then(Value::as_str)
}

fn prop_true(v: &Value, k: &str) -> bool {
    prop(v, k).is_some_and(|x| x == &Value::Bool(true))
}

#[cfg(test)]
pub(crate) mod testkit {
    //! Reads the recorded HTTP cases (`rust/app-cases`) and the requests that produced them
    //! (`rust/testkit/record-inputs*.jsonl`), so a test replays exactly what was recorded.
    use serde_json::Value;
    use std::{collections::HashMap, fs};

    pub(crate) const CASES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../app-cases/http");
    pub(crate) const AUTH_INPUTS: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../testkit/record-inputs-auth.jsonl"
    );
    pub(crate) const INPUTS: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../testkit/record-inputs.jsonl"
    );

    pub(crate) struct Input {
        pub method: String,
        pub path: String,
        pub headers: HashMap<String, String>,
        /// The raw body text ("" when the request had none).
        pub body: String,
    }

    pub(crate) fn inputs(file: &str) -> Vec<(String, Input)> {
        fs::read_to_string(file)
            .unwrap()
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let v: Value = serde_json::from_str(line).unwrap();
                let headers = v["headers"]
                    .as_object()
                    .map(|o| {
                        o.iter()
                            .map(|(k, v)| (k.to_lowercase(), v.as_str().unwrap_or("").to_owned()))
                            .collect()
                    })
                    .unwrap_or_default();
                let input = Input {
                    method: v["method"].as_str().unwrap_or("GET").to_owned(),
                    path: v["path"].as_str().unwrap_or("").to_owned(),
                    headers,
                    body: v["body"].as_str().unwrap_or("").to_owned(),
                };
                (v["name"].as_str().unwrap_or("").to_owned(), input)
            })
            .collect()
    }

    pub(crate) struct Recorded {
        pub status: u16,
        /// Every `[response.headers]` line, in file order, lowercased names.
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    pub(crate) fn recorded(name: &str) -> Recorded {
        let text = fs::read_to_string(format!("{CASES}/{name}.toml")).unwrap();
        let status = text
            .lines()
            .find_map(|line| line.strip_prefix("status = "))
            .and_then(|s| s.trim().parse().ok())
            .unwrap();
        let headers = text
            .lines()
            .skip_while(|line| !line.starts_with("[response.headers]"))
            .skip(1)
            .take_while(|line| !line.starts_with('['))
            .filter_map(|line| line.split_once(" = "))
            .map(|(name, value)| {
                (
                    name.trim().to_lowercase(),
                    value.trim().trim_matches('"').to_owned(),
                )
            })
            .collect();
        let body = fs::read_to_string(format!("{CASES}/{name}.body")).unwrap_or_default();
        Recorded {
            status,
            headers,
            body,
        }
    }

    /// True when `actual` is `template` with every `[..]` standing for at least one character.
    pub(crate) fn matches(template: &str, actual: &str) -> bool {
        let parts: Vec<&str> = template.split("[..]").collect();
        let mut rest = actual;
        for (i, part) in parts.iter().enumerate() {
            // Every wildcard covers at least one character.
            if i > 0 && rest.is_empty() {
                return false;
            }
            // Only the part after a trailing wildcard can be empty.
            if part.is_empty() {
                continue;
            }
            let Some(at) = rest.find(part) else {
                return false;
            };
            // The template is anchored at its start; a later literal never sits at the start.
            if (i == 0) != (at == 0) {
                return false;
            }
            rest = &rest[at + part.len()..];
        }
        if template.ends_with("[..]") {
            return !rest.is_empty();
        }
        rest.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::{AUTH_INPUTS, INPUTS, inputs, matches, recorded};
    use super::*;
    use std::collections::HashMap;

    const SECRET: &str = "TEST-JWT-ONLY-000000000000000000000000";

    fn request<'a>(
        input: &'a super::testkit_for_tests::InputRef<'a>,
        body: Body<'a>,
        settings: &'a Value,
    ) -> RouteRequest<'a> {
        RouteRequest {
            guard: GuardRequest {
                method: input.method,
                path: input.path,
                url: &input.url,
                query_key: None,
                headers: input.headers,
                cookies: Box::leak(Box::new(HashMap::new())),
                node_env_development: false,
                peer_token_env: None,
            },
            body,
            settings,
            session: None,
            initial_password: Some("TEST-PASSWORD-ONLY"),
            trust_proxy: false,
            peer_token_env: None,
            jwt_secret: SECRET,
            auth_cookie_secure: false,
            now_ms: 1_000_000,
        }
    }

    fn check(name: &str, response: &RouteResponse, problems: &mut Vec<String>) {
        let mut expected = recorded(name);
        // ADR-064: the recorded case holds the original's reset hint; this server's hint is
        // "Forgot password? The README explains how to reset it." Rename exactly that text.
        expected.body = expected.body.replace(
            "Forgot password? Reset to default via 9Router CLI → Settings → Reset Password to Default.",
            "Forgot password? The README explains how to reset it.",
        );
        if response.status != expected.status {
            problems.push(format!(
                "{name}: status {} != {}",
                response.status, expected.status
            ));
        }
        if response.body != expected.body {
            problems.push(format!(
                "{name}: body {} != {}",
                response.body, expected.body
            ));
        }
        // Header names are case-insensitive on the wire; the recorder stores them lowercased.
        let own: Vec<(String, String)> = response
            .headers
            .iter()
            .map(|(name, value)| (name.to_lowercase(), value.clone()))
            .collect();
        let expected_own: Vec<(String, String)> = expected
            .headers
            .iter()
            .filter(|(name, _)| name == "cache-control" || name == "retry-after")
            .cloned()
            .collect();
        if own != expected_own {
            problems.push(format!("{name}: headers {own:?} != {expected_own:?}"));
        }
        // The recorder joins repeated Set-Cookie values with ", ".
        let template: Vec<String> = expected
            .headers
            .iter()
            .filter(|(name, _)| name == "set-cookie")
            .map(|(_, value)| value.clone())
            .collect();
        let value: Vec<String> = response.cookies.iter().map(cookies::serialize).collect();
        let template = template.join(", ");
        let value = value.join(", ");
        if template.is_empty() != value.is_empty() {
            problems.push(format!("{name}: cookies {value:?} != {template:?}"));
        } else if !template.is_empty() && !matches(&template, &value) {
            problems.push(format!("{name}: cookies {value} !~ {template}"));
        }
    }

    #[test]
    fn recorded_auth_cases_replay_in_order() {
        let mut problems = Vec::new();
        let mut limiter = LoginLimiter::default();
        let settings = serde_json::json!({});
        for (name, source) in inputs(AUTH_INPUTS) {
            let short = name.trim_start_matches("zz-auth-").to_owned();
            let input = super::testkit_for_tests::InputRef::new(&source);
            if short.starts_with("c01") {
                check(&name, &logout(), &mut problems);
                continue;
            }
            if short.starts_with("c02") {
                check(&name, &require_login(Ok(&settings)), &mut problems);
                continue;
            }
            let parsed = crate::v8_json::parse_exact(&source.body);
            let response = match &parsed {
                Ok(value) => login(
                    &request(&input, Body::Json(&value.value), &settings),
                    &mut limiter,
                ),
                Err(error) => login(
                    &request(&input, Body::ParseError(error), &settings),
                    &mut limiter,
                ),
            };
            check(&name, &response, &mut problems);
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }

    #[test]
    fn recorded_auth_status_body() {
        let empty = serde_json::json!({});
        let (_, input) = inputs(INPUTS)
            .into_iter()
            .find(|(name, _)| name == "auth-status")
            .expect("auth-status input");
        assert_eq!(input.method, "GET");
        assert_eq!(status(Ok(&empty), None).body, recorded("auth-status").body);
        assert_eq!(
            status(Err("db unavailable"), None).body,
            recorded("auth-status").body
        );
    }

    #[test]
    fn stored_hash_follows_bcryptjs_compare() {
        let hash = "$2a$10$0123456789012345678901uWFDDW1tC0S5mBHnJPBLKW0PgqYbCya"; // 60 characters, fake
        assert_eq!(hash.len(), 60);
        let headers = HashMap::new();
        let run = |settings: &Value, body: &Value| {
            let input = super::testkit_for_tests::InputRef::login(&headers, "");
            login(
                &request(&input, Body::Json(body), settings),
                &mut LoginLimiter::default(),
            )
        };
        for (body, expected) in [
            (
                serde_json::json!({"password": 42}),
                "Illegal arguments: number, string",
            ),
            (
                serde_json::json!({}),
                "Illegal arguments: undefined, string",
            ),
            (
                serde_json::json!({"password": null}),
                "Illegal arguments: object, string",
            ),
        ] {
            let r = run(&serde_json::json!({"password": hash}), &body);
            assert_eq!(
                (r.status, r.body.as_str()),
                (500, format!("{{\"error\":\"{expected}\"}}").as_str())
            );
        }
        let r = run(
            &serde_json::json!({"password": hash}),
            &serde_json::json!({"password": "x"}),
        );
        assert_eq!(r.status, 401, "{}", r.body);
        let r = run(
            &serde_json::json!({"password": 5}),
            &serde_json::json!({"password": "x"}),
        );
        assert_eq!(r.body, "{\"error\":\"Illegal arguments: string, number\"}");
    }

    #[test]
    fn settings_of_the_wrong_type_fail_like_the_source() {
        let headers = HashMap::new();
        let run = |settings: &Value, body: &Value| {
            let input = super::testkit_for_tests::InputRef::login(&headers, "");
            login(
                &request(&input, Body::Json(body), settings),
                &mut LoginLimiter::default(),
            )
        };
        let body = serde_json::json!({"password": "TEST-PASSWORD-ONLY"});
        assert_eq!(
            run(&serde_json::json!({"tunnelUrl": 5}), &body).body,
            "{\"error\":\"Invalid URL\"}"
        );
        // `ssoType || (...)` keeps a truthy non-string, which equals neither "saml" nor "oidc".
        let configured = serde_json::json!({
            "authMode": "oidc", "ssoType": 5, "oidcIssuerUrl": "https://id.example.com",
            "oidcClientId": "cid", "oidcClientSecret": "sec"
        });
        assert_eq!(run(&configured, &body).status, 200);
        let mut sso = configured.clone();
        sso["ssoType"] = serde_json::json!("oidc");
        assert_eq!(
            run(&sso, &body).body,
            "{\"error\":\"Password login is disabled. Use OIDC sign in.\"}"
        );
        sso["oidcIssuerUrl"] = serde_json::json!(7);
        assert_eq!(
            run(&sso, &body).body,
            "{\"error\":\"(value || \\\"\\\").trim is not a function\"}"
        );
        // A falsy issuer short-circuits the `&&`: the client id is not even looked at.
        sso["oidcIssuerUrl"] = serde_json::json!(0);
        sso["oidcClientId"] = serde_json::json!(5);
        assert_eq!(run(&sso, &body).status, 200);
        sso["oidcIssuerUrl"] = serde_json::json!("https://id.example.com");
        assert_eq!(
            run(&sso, &body).body,
            "{\"error\":\"((intermediate value) || \\\"\\\").trim is not a function\"}"
        );
        let saml = serde_json::json!({"authMode": "sso", "ssoType": "saml", "samlEntryPoint": "x", "samlCert": 5});
        assert_eq!(run(&saml, &body).status, 403);
    }

    #[test]
    fn cookie_serialization() {
        let set = |secure| CookieAction::Set {
            name: "auth_token",
            value: "TEST-TOKEN-ONLY".to_owned(),
            expires_ms: 1_796_986_078_000,
            max_age: 86_400,
            secure,
        };
        assert_eq!(
            cookies::serialize(&set(false)),
            concat!(
                "auth",
                "_token=TEST-TOKEN-ONLY; Path=/; Expires=Fri, 11 Dec 2026 10:47:58 GMT; Max-Age=86400; HttpOnly; SameSite=lax"
            ),
        );
        assert_eq!(
            cookies::serialize(&set(true)),
            concat!(
                "auth",
                "_token=TEST-TOKEN-ONLY; Path=/; Expires=Fri, 11 Dec 2026 10:47:58 GMT; Max-Age=86400; Secure; HttpOnly; SameSite=lax"
            ),
        );
        assert_eq!(
            cookies::serialize(&CookieAction::Delete { name: "auth_token" }),
            "auth_token=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT"
        );
    }

    #[test]
    fn secure_flag_sources() {
        let headers = HashMap::from([("x-forwarded-proto".to_owned(), "https".to_owned())]);
        let body = serde_json::json!({"password": "TEST-PASSWORD-ONLY"});
        let settings = serde_json::json!({});
        let input = super::testkit_for_tests::InputRef::login(&headers, "");
        let mut r = login(
            &request(&input, Body::Json(&body), &settings),
            &mut LoginLimiter::default(),
        );
        assert!(matches(
            concat!(
                "auth",
                "_token=[..]; Path=/; Expires=[..] [..] GMT; Max-Age=86400; Secure; HttpOnly; SameSite=lax"
            ),
            &cookies::serialize(&r.cookies[0])
        ));
        assert!(cookies::serialize(&r.cookies[0]).contains("; Secure; HttpOnly"));
        let plain = HashMap::new();
        let input = super::testkit_for_tests::InputRef::login(&plain, "");
        r = login(
            &request(&input, Body::Json(&body), &settings),
            &mut LoginLimiter::default(),
        );
        assert!(!cookies::serialize(&r.cookies[0]).contains("Secure"));
    }

    #[test]
    fn status_bodies() {
        let recorded_default = recorded("auth-status").body;
        // A truthy non-string label or SSO field throws: the catch returns the default body.
        for settings in [
            serde_json::json!({"oidcLoginLabel": 5}),
            serde_json::json!({"samlLoginLabel": true}),
            serde_json::json!({"oidcIssuerUrl": "https://id.example.com", "oidcClientId": 5}),
        ] {
            assert_eq!(status(Ok(&settings), None).body, recorded_default);
        }
        // `String(claim || "")`: a numeric claim is its JavaScript string, not an error.
        let session = serde_json::json!({"oidc": true, "oidcName": 5, "oidcEmail": [1, 2]});
        let body: Value =
            serde_json::from_str(&status(Ok(&serde_json::json!({})), Some(&session)).body).unwrap();
        assert_eq!(body["displayName"], "5");
        assert_eq!(body["oidcEmail"], "1,2");
        assert_eq!(body["loginMethod"], "OIDC");
        // Truthy `saml` beats `oidc`; values pass through untouched.
        let session = serde_json::json!({"saml": 1, "oidc": true, "samlName": "Ada"});
        let settings = serde_json::json!({"authMode": 5, "ssoType": {"x": 1}, "requireLogin": false, "password": 0});
        let body: Value =
            serde_json::from_str(&status(Ok(&settings), Some(&session)).body).unwrap();
        assert_eq!(body["loginMethod"], "SAML");
        assert_eq!(body["displayName"], "Ada");
        assert_eq!(body["authMode"], 5);
        assert_eq!(body["ssoType"], serde_json::json!({"x": 1}));
        assert_eq!(body["requireLogin"], false);
        assert_eq!(body["hasPassword"], false);
        assert_eq!(body["authenticated"], true);
    }

    #[test]
    fn javascript_strings() {
        for (value, expected) in [
            (serde_json::json!(5), "5"),
            (serde_json::json!(-0.0), "0"),
            (serde_json::json!(0.000001), "0.000001"),
            (serde_json::json!(1e-7), "1e-7"),
            (serde_json::json!(123.456), "123.456"),
            (serde_json::json!(true), "true"),
            (serde_json::json!([1, null, "x"]), "1,,x"),
            (serde_json::json!([[1, 2], 3]), "1,2,3"),
            (serde_json::json!({"a": 1}), "[object Object]"),
            (serde_json::json!(null), "null"),
        ] {
            assert_eq!(js_to_string(&value), expected, "{value}");
        }
    }

    #[test]
    fn wildcard_matcher() {
        assert!(matches(
            concat!("auth", "_token=[..] GMT"),
            "auth_token=abc Path=/; Expires=Tue GMT"
        ));
        assert!(!matches(
            concat!("auth", "_token=[..]; HttpOnly"),
            "auth_token=x Path=/"
        ));
        assert!(!matches("a[..]", "a"));
        assert!(matches("a[..]", "ab"));
        assert!(!matches("b[..]c", "abc"));
    }
}

/// Test-only adapters kept out of the public modules.
#[cfg(test)]
pub(crate) mod testkit_for_tests {
    pub(crate) struct InputRef<'a> {
        pub method: &'a str,
        pub path: &'a str,
        pub url: String,
        pub headers: &'a std::collections::HashMap<String, String>,
    }

    impl<'a> InputRef<'a> {
        pub(crate) fn new(input: &'a super::testkit::Input) -> Self {
            Self {
                method: &input.method,
                path: &input.path,
                url: format!("http://localhost{}", input.path),
                headers: &input.headers,
            }
        }

        pub(crate) fn login(
            headers: &'a std::collections::HashMap<String, String>,
            _body: &str,
        ) -> Self {
            Self {
                method: "POST",
                path: "/api/auth/login",
                url: "http://localhost/api/auth/login".to_owned(),
                headers,
            }
        }
    }
}
