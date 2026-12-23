//! What the dashboard guard reads besides the request: the two per-process secrets, the
//! cookies and the settings flags. Shared by the auth routes (`units::nr_auth`) and the
//! standalone guard layer (`standalone::guard_request`), so both decide on the same inputs.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

/// `dashboardSession.js` keeps the secret in a module variable: load it once per process,
/// from `JWT_SECRET` or the data directory (`dashboard_session::load_jwt_secret_os`).
/// `None` means the load failed: no caller may admit a session then.
pub(crate) fn jwt_secret(data_dir: &str) -> Option<String> {
    static SECRET: OnceLock<Result<String, ()>> = OnceLock::new();
    SECRET
        .get_or_init(|| {
            nr_auth::dashboard_session::load_jwt_secret_os(
                std::env::var("JWT_SECRET").ok().as_deref(),
                std::path::Path::new(data_dir),
            )
            .map_err(|_| ())
        })
        .as_ref()
        .ok()
        .cloned()
}

/// `getConsistentMachineId("9r-cli-auth")` (machineId.js:49-54), cached per process like
/// the original's `cachedCliToken` module variable.
pub(crate) fn cli_token(host: &nr_paths::Host, data_dir: &str) -> Option<String> {
    static TOKEN: OnceLock<Result<String, ()>> = OnceLock::new();
    TOKEN
        .get_or_init(|| {
            nr_paths::MachineIdentity::new(host.clone(), data_dir)
                .get_consistent_machine_id(Some(nr_paths::machine_id::CLI_AUTH_SALT))
                .map_err(|_| ())
        })
        .as_ref()
        .ok()
        .cloned()
}

/// src/proxy.js: any `9r_mimo_login` cookie means the request takes the mimo branch, which
/// also appends a clearing Set-Cookie header.
pub(crate) fn has_mimo_login_cookie(cookie_header: &str) -> bool {
    cookie_header.contains("9r_mimo_login=")
}

/// The `cookie` header as `request.cookies`: `name=value` pairs separated by `;`,
/// whitespace around a pair ignored.
pub(crate) fn parse_cookies(cookie_header: &str) -> HashMap<String, String> {
    let mut cookies = HashMap::new();
    for pair in cookie_header.split(';') {
        let pair = pair.trim();
        if let Some((name, value)) = pair.split_once('=')
            && !name.is_empty()
        {
            cookies.insert(name.to_owned(), value.to_owned());
        }
    }
    cookies
}

/// `nextUrl.searchParams.get(name)` of a raw query string, first occurrence wins, a name
/// without `=` is the empty string. The value stays percent-encoded: a generated API key
/// holds no character that needs encoding, and an encoded one is refused, never admitted.
pub(crate) fn query_value(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let (key, value) = match pair.split_once('=') {
            Some((key, value)) => (key, value),
            None => (pair, ""),
        };
        (key == name).then(|| value.to_owned())
    })
}

/// The settings flags the guard reads, exactly like the probe example's `guard_settings`.
pub(crate) fn guard_settings(settings: &Value) -> nr_auth::guard::GuardSettings {
    let text = |name: &str| {
        settings
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned()
    };
    nr_auth::guard::GuardSettings {
        require_login: settings.get("requireLogin").and_then(Value::as_bool),
        tunnel_dashboard_access: settings
            .get("tunnelDashboardAccess")
            .and_then(Value::as_bool),
        tunnel_url: text("tunnelUrl"),
        tailscale_url: text("tailscaleUrl"),
    }
}
