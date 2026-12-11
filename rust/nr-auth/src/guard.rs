//! Pure decision core of the dashboard guard (`src/dashboardGuard.js` `proxy(request)`).
//!
//! No I/O and no DB: the caller supplies the settings row the source would re-read per
//! request (`loadSettings`, which turns any read error into `None`), the expected CLI token
//! (`getConsistentMachineId("9r-cli-auth")`, machineId.js:49-54), the JWT secret the
//! `dashboardSession` module caches at import, `Date.now()` in seconds and the API-key
//! lookup (`validateApiKey`, apiKeysRepo.js:84-89 — caller owns the DB read). HTTP
//! framework objects are reduced to plain maps, so the request is exactly what the source
//! reads: `nextUrl.pathname` / `nextUrl.searchParams.get("key")` / `url` (redirect base),
//! lowercased headers, parsed cookies.
//!
//! Deviations are none: every branch mirrors the source under ADR-020, including the
//! quirks — `PROTECTED_API_PATHS` is dead code in the source (defined, never referenced by
//! `proxy()`), empty header values are falsy, `requireLogin !== false` treats null as
//! "login required", and a bad `tunnelUrl`/`tailscaleUrl` escapes the `try` after the
//! locals were already reassigned.
//!
//! `method` is part of the input for completeness only: the source never reads
//! `request.method`, so the decision ignores it (proven by the B1 matrix).

use std::collections::HashMap;

use url::Url;

use crate::dashboard_session::verify_dashboard_auth_token;
use crate::trusted_peer::has_trusted_peer_headers;

/// dashboardGuard.js:7
pub const CLI_TOKEN_HEADER: &str = "x-9r-cli-token";
/// dashboardGuard.js:23-34
pub const PUBLIC_API_PATHS: [&str; 10] = [
    "/api/health",
    "/api/init",
    "/api/locale",
    "/api/auth/login",
    "/api/auth/logout",
    "/api/auth/status",
    "/api/auth/oidc",
    "/api/auth/saml",
    "/api/version",
    "/api/settings/require-login",
];
/// dashboardGuard.js:38
pub const PUBLIC_PREFIXES: [&str; 6] = [
    "/v1",
    "/v1beta",
    "/api/v1",
    "/api/v1beta",
    "/codex",
    "/responses",
];
/// dashboardGuard.js:41-51
pub const ALWAYS_PROTECTED: [&str; 9] = [
    "/api/shutdown",
    "/api/settings/database",
    "/api/version/shutdown",
    "/api/version/update",
    "/api/oauth/cursor/auto-import",
    "/api/oauth/kiro/auto-import",
    "/api/oauth/zed/auto-import",
    "/api/oauth/minimax-code/lease",
    "/api/oauth/minimax-code-global/lease",
];
/// dashboardGuard.js:75-94
pub const LOCAL_ONLY_PATHS: [&str; 18] = [
    "/api/cli-tools/cowork-settings",
    "/api/cli-tools/antigravity-mitm",
    "/api/mcp/",
    "/api/tunnel/tailscale-install",
    "/api/tunnel/tailscale-enable",
    "/api/tunnel/tailscale-disable",
    "/api/tunnel/tailscale-check",
    "/api/tunnel/enable",
    "/api/tunnel/disable",
    "/api/oauth/cursor/auto-import",
    "/api/oauth/kiro/auto-import",
    "/api/oauth/zed/auto-import",
    "/api/oauth/minimax-code/lease",
    "/api/oauth/minimax-code-global/lease",
    "/api/auth/reset-password",
    "/api/headroom/start",
    "/api/headroom/stop",
    "/api/headroom/proxy",
];
/// dashboardGuard.js:96
pub const LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];
/// dashboardGuard.js:175,270 — the only cookie the guard reads.
pub const AUTH_COOKIE: &str = "auth_token";

/// The request reduced to what the guard reads.
pub struct GuardRequest<'a> {
    /// `request.method` — never read by the source; kept for signature completeness.
    pub method: &'a str,
    /// `request.nextUrl.pathname`
    pub path: &'a str,
    /// `request.url` — the base of every `NextResponse.redirect(new URL(.., request.url))`.
    pub url: &'a str,
    /// `request.nextUrl.searchParams.get("key")` (extractApiKey's last fallback).
    pub query_key: Option<&'a str>,
    /// Lowercased header names, as `request.headers.get(name)` returns them (value or
    /// absent; an empty value is present and falsy, exactly like the source's checks).
    pub headers: &'a HashMap<String, String>,
    /// Parsed cookies; the guard reads only `auth_token`.
    pub cookies: &'a HashMap<String, String>,
    /// `process.env.NODE_ENV === "development"` (isLoopbackPeer's Host fallback).
    pub node_env_development: bool,
    /// `process.env.NINEROUTER_PEER_TOKEN` (hasTrustedPeerHeaders; empty counts as unset).
    pub peer_token_env: Option<&'a str>,
}

/// The settings flags the guard reads, pre-resolved by the caller (`loadSettings()`).
pub struct GuardSettings {
    /// `settings.requireLogin` — `None` for null/absent (the `!== false` quirk).
    pub require_login: Option<bool>,
    /// `settings.tunnelDashboardAccess` — only `Some(true)` counts (`=== true`).
    pub tunnel_dashboard_access: Option<bool>,
    /// `settings.tunnelUrl` — empty string is falsy (`tunnelUrl ? new URL(..) : ""`).
    pub tunnel_url: String,
    /// `settings.tailscaleUrl` — same.
    pub tailscale_url: String,
}

/// Everything the decision takes from the process instead of the request.
pub struct GuardEnv<'a> {
    /// `getConsistentMachineId("9r-cli-auth")` (the module-level cache is irrelevant here).
    pub cli_token: &'a str,
    /// The `dashboardSession` module-level secret (`process.env.JWT_SECRET` or the data file).
    pub jwt_secret: &'a str,
    /// `Date.now() / 1000` at verification time.
    pub now_sec: u64,
    /// `validateApiKey(key)` — caller owns the DB read.
    pub api_key_lookup: &'a dyn Fn(&str) -> bool,
}

/// What `proxy(request)` returns, reduced to the observable response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    /// `NextResponse.next()` — status 200, `x-middleware-next: 1`, empty body.
    Next,
    /// `NextResponse.redirect(new URL(target, request.url))` — 307, `location` header.
    Redirect { status: u16, location: String },
    /// `NextResponse.json(body, { status })` — `content-type: application/json`.
    Json { status: u16, body: &'static str },
}

/// dashboardGuard.js:217 — exact `JSON.stringify` text of the local-only body.
pub const BODY_LOCAL_ONLY: &str = "{\"error\":\"Local only: CLI token required\"}";
/// dashboardGuard.js:225,238
pub const BODY_UNAUTHORIZED: &str = "{\"error\":\"Unauthorized\"}";
/// dashboardGuard.js:230
pub const BODY_API_KEY_REQUIRED: &str = "{\"error\":\"API key required for remote API access\"}";
/// `NextResponse.redirect` default status.
pub const REDIRECT_STATUS: u16 = 307;
/// `NextResponse.next()` status.
pub const NEXT_STATUS: u16 = 200;

/// dashboardGuard.js:101-113 `isLoopbackHostname`: bracketed IPv6 first, then strip a port
/// only when the name holds exactly one colon (IPv4:host form), then the `::ffff:` mapped
/// prefix, then the loopback set.
pub fn is_loopback_hostname(h: Option<&str>) -> bool {
    let Some(h) = h.filter(|s| !s.is_empty()) else {
        return false;
    };
    let mut name = h.trim().to_lowercase();
    if let Some(rest) = name.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return false;
        };
        name = rest[..end].to_lowercase();
    } else {
        match name.find(':') {
            Some(first) if Some(first) == name.rfind(':') => name = name[..first].to_lowercase(),
            _ => {}
        }
    }
    if let Some(mapped) = name.strip_prefix("::ffff:") {
        name = mapped.to_lowercase();
    }
    LOOPBACK_HOSTS.contains(&name.as_str())
}

/// `new URL(u).hostname` — the `url` crate implements the same WHATWG URL Standard as
/// Node's `new URL`, so it fails exactly where the source's constructor throws: an
/// invalid port (`http://host:abc`), a bracket-mismatched IPv6 (`http://[::1/x`), a
/// forbidden host code point (`http://a<b`), or a baseless relative (`//evil.com`,
/// `not a url`). Opaque-path URLs (`mailto:x@localhost`) parse with the empty hostname —
/// `Ok("")`, not `Err`, because that is what the source's `hostname` property holds.
/// Domains come back lowercased and IPv6 hosts bracketed (`"[::1]"`), byte-identical to
/// Node; non-special opaque hosts keep their case (`foo://LOCALHOST`), as in Node.
fn url_hostname(u: &str) -> Result<String, ()> {
    match Url::parse(u) {
        Ok(parsed) => Ok(parsed.host_str().unwrap_or("").to_string()),
        Err(_) => Err(()),
    }
}

/// dashboardGuard.js:115-125 `isLoopbackPeer`.
fn is_loopback_peer(req: &GuardRequest<'_>) -> bool {
    let received = req.headers.get("x-9r-peer-token").map(String::as_str);
    if has_trusted_peer_headers(req.peer_token_env, received) {
        return is_loopback_hostname(req.headers.get("x-9r-real-ip").map(String::as_str));
    }
    if req.node_env_development {
        return is_loopback_hostname(req.headers.get("host").map(String::as_str));
    }
    false
}

/// dashboardGuard.js:127-139 `isLocalRequest` — also exported by the source. The effective
/// client IP is the `x-9r-real-ip` header custom-server.js:70 stamps from the TCP socket
/// (read only when `hasTrustedPeerHeaders` proves it); without peer headers the stand-in is
/// the `host` header, and only under `NODE_ENV=development`. The source reads no socket or
/// framework IP property; middleware never sees one.
pub fn is_local_request(req: &GuardRequest<'_>) -> bool {
    // Falsy in JS: a present-but-empty `x-9r-via-proxy` does NOT mark the request remote.
    if req
        .headers
        .get("x-9r-via-proxy")
        .is_some_and(|v| !v.is_empty())
    {
        return false;
    }
    if !is_loopback_peer(req) {
        return false;
    }
    // `const origin = request.headers.get("origin"); if (origin)` — empty is falsy too.
    if let Some(origin) = req.headers.get("origin").filter(|v| !v.is_empty()) {
        let hostname = url_hostname(origin);
        match hostname {
            Ok(h) if is_loopback_hostname(Some(&h)) => {}
            _ => return false,
        }
    }
    true
}

/// dashboardGuard.js:141-143 `isPublicLlmApi`.
pub fn is_public_llm_api(pathname: &str) -> bool {
    PUBLIC_PREFIXES
        .iter()
        .any(|p| pathname == *p || pathname.starts_with(&format!("{p}/")))
}

/// dashboardGuard.js:145-153 `extractApiKey` — Bearer wins, then x-api-key, then
/// x-goog-api-key (empty header values are falsy and fall through), then `?key=` (empty
/// becomes null via `|| null`).
pub fn extract_api_key<'a>(req: &'a GuardRequest<'a>) -> Option<&'a str> {
    if let Some(rest) = req
        .headers
        .get("authorization")
        .and_then(|auth| auth.strip_prefix("Bearer "))
    {
        return Some(rest);
    }
    if let Some(v) = req.headers.get("x-api-key").filter(|v| !v.is_empty()) {
        return Some(v);
    }
    if let Some(v) = req.headers.get("x-goog-api-key").filter(|v| !v.is_empty()) {
        return Some(v);
    }
    req.query_key.filter(|k| !k.is_empty())
}

/// dashboardGuard.js:16-20 `hasValidCliToken`.
pub fn has_valid_cli_token(req: &GuardRequest<'_>, env: &GuardEnv<'_>) -> bool {
    req.headers
        .get(CLI_TOKEN_HEADER)
        .filter(|t| !t.is_empty())
        .is_some_and(|t| t == env.cli_token)
}

/// dashboardGuard.js:174-177 `hasValidToken`.
pub fn has_valid_token(req: &GuardRequest<'_>, env: &GuardEnv<'_>) -> bool {
    let token = req.cookies.get(AUTH_COOKIE).map(String::as_str);
    verify_dashboard_auth_token(env.jwt_secret, token, env.now_sec)
}

/// dashboardGuard.js:188-193 `isAuthenticated` — JWT first, then the `requireLogin ===
/// false` settings bypass.
pub fn is_authenticated(
    req: &GuardRequest<'_>,
    settings: Option<&GuardSettings>,
    env: &GuardEnv<'_>,
) -> bool {
    if has_valid_token(req, env) {
        return true;
    }
    settings.is_some_and(|s| s.require_login == Some(false))
}

/// dashboardGuard.js:161-165 `canAccessPublicLlmApi` — the source never reads settings here.
fn can_access_public_llm_api(req: &GuardRequest<'_>, env: &GuardEnv<'_>) -> bool {
    if is_local_request(req) {
        return true;
    }
    if has_valid_cli_token(req, env) {
        return true;
    }
    extract_api_key(req).is_some_and(|key| (env.api_key_lookup)(key))
}

/// dashboardGuard.js:167-172 `canAccessLocalOnlyRoute`.
fn can_access_local_only_route(
    req: &GuardRequest<'_>,
    settings: Option<&GuardSettings>,
    env: &GuardEnv<'_>,
) -> bool {
    if has_valid_cli_token(req, env) {
        return true;
    }
    is_local_request(req) && is_authenticated(req, settings, env)
}

/// dashboardGuard.js:195-198 `isPublicApi`.
fn is_public_api(pathname: &str) -> bool {
    if is_public_llm_api(pathname) {
        return true;
    }
    PUBLIC_API_PATHS
        .iter()
        .any(|p| pathname == *p || pathname.starts_with(&format!("{p}/")))
}

/// `new URL(target, request.url).toString()` — the exact value `NextResponse.redirect`
/// sets as `location` (`validateURL` re-stringifies an href, which is the identity).
/// WHATWG parsing normalizes what a scheme+authority splice would keep verbatim: the
/// host lowercases, a default port (`:80`/`:443`) drops, userinfo survives, and the
/// absolute-path target replaces the base's path, query and fragment. A base the URL
/// Standard rejects is unreachable for a real `NextRequest.url` (the source would throw
/// a middleware 500); the bare target is returned for it, as before.
fn redirect_location(url: &str, target: &str) -> String {
    match Url::parse(url).and_then(|base| base.join(target)) {
        Ok(joined) => joined.to_string(),
        Err(_) => target.to_owned(),
    }
}

/// The dashboard branch, dashboardGuard.js:242-280. The `try`'s URL-parse failure escapes
/// AFTER `requireLogin`/`tunnelDashboardAccess` were already reassigned from settings — the
/// comment says "keep defaults", the code keeps the assigned values (mirrored exactly).
fn decide_dashboard(
    req: &GuardRequest<'_>,
    settings: Option<&GuardSettings>,
    env: &GuardEnv<'_>,
) -> Decision {
    let mut require_login = true;
    if let Some(s) = settings {
        require_login = s.require_login != Some(false);
        // `tunnelDashboardAccess = settings.tunnelDashboardAccess === true`.
        if s.tunnel_dashboard_access != Some(true) {
            let host = req
                .headers
                .get("host")
                .map(|h| h.split(':').next().unwrap_or("").to_lowercase())
                .unwrap_or_default();
            // JS parses tunnelHost, then tailscaleHost, then compares: the first bad URL
            // throws out of the try before any redirect. Falsy URLs resolve to ""; a
            // parsed one gets the source's `.hostname.toLowerCase()`.
            let tunnel_host = if s.tunnel_url.is_empty() {
                Ok(String::new())
            } else {
                url_hostname(&s.tunnel_url).map(|h| h.to_lowercase())
            };
            let tailscale_host = if s.tailscale_url.is_empty() {
                Ok(String::new())
            } else {
                url_hostname(&s.tailscale_url).map(|h| h.to_lowercase())
            };
            if let (Ok(tunnel), Ok(tailscale)) = (tunnel_host, tailscale_host) {
                let tunnel_hit = !tunnel.is_empty() && host == tunnel;
                let tailscale_hit = !tailscale.is_empty() && host == tailscale;
                if tunnel_hit || tailscale_hit {
                    return Decision::Redirect {
                        status: REDIRECT_STATUS,
                        location: redirect_location(req.url, "/login"),
                    };
                }
            }
        }
    }
    if !require_login {
        return Decision::Next;
    }
    match req.cookies.get(AUTH_COOKIE) {
        Some(token) if verify_dashboard_auth_token(env.jwt_secret, Some(token), env.now_sec) => {
            Decision::Next
        }
        _ => Decision::Redirect {
            status: REDIRECT_STATUS,
            location: redirect_location(req.url, "/login"),
        },
    }
}

/// dashboardGuard.js:211-288 `proxy(request)` — the full decision, minus HTTP framing.
pub fn decide(
    req: &GuardRequest<'_>,
    settings: Option<&GuardSettings>,
    env: &GuardEnv<'_>,
) -> Decision {
    let pathname = req.path;
    // Local-only gate for spawn-capable / host-secret routes (214-219).
    let local_only = LOCAL_ONLY_PATHS.iter().any(|p| pathname.starts_with(p));
    if local_only && !can_access_local_only_route(req, settings, env) {
        return Decision::Json {
            status: 403,
            body: BODY_LOCAL_ONLY,
        };
    }
    // Always protected (222-226).
    if ALWAYS_PROTECTED.iter().any(|p| pathname.starts_with(p)) {
        if has_valid_cli_token(req, env) || has_valid_token(req, env) {
            return Decision::Next;
        }
        return Decision::Json {
            status: 401,
            body: BODY_UNAUTHORIZED,
        };
    }
    // Public LLM API, own key auth (228-231).
    if is_public_llm_api(pathname) {
        if can_access_public_llm_api(req, env) {
            return Decision::Next;
        }
        return Decision::Json {
            status: 401,
            body: BODY_API_KEY_REQUIRED,
        };
    }
    // Deny-by-default for /api/* (233-239).
    if pathname.starts_with("/api/") {
        if is_public_api(pathname) {
            return Decision::Next;
        }
        if has_valid_cli_token(req, env) || is_authenticated(req, settings, env) {
            return Decision::Next;
        }
        return Decision::Json {
            status: 401,
            body: BODY_UNAUTHORIZED,
        };
    }
    // Dashboard routes (241-280).
    if pathname.starts_with("/dashboard") {
        return decide_dashboard(req, settings, env);
    }
    // Root redirect (282-285).
    if pathname == "/" {
        return Decision::Redirect {
            status: REDIRECT_STATUS,
            location: redirect_location(req.url, "/dashboard"),
        };
    }
    Decision::Next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dashboard_session::create_dashboard_auth_token;

    const SECRET: &str = "b1-test-secret";
    const NOW: u64 = 1_800_000_000;

    fn headers(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Builds a request over owned maps; tests pass references to their own locals.
    fn simple_req<'a>(
        path: &'a str,
        headers_map: &'a HashMap<String, String>,
        dev: bool,
        peer: Option<&'a str>,
    ) -> GuardRequest<'a> {
        static EMPTY_COOKIES: std::sync::OnceLock<HashMap<String, String>> =
            std::sync::OnceLock::new();
        GuardRequest {
            method: "GET",
            path,
            url: "http://h.test",
            query_key: None,
            headers: headers_map,
            cookies: EMPTY_COOKIES.get_or_init(HashMap::new),
            node_env_development: dev,
            peer_token_env: peer,
        }
    }

    fn env() -> GuardEnv<'static> {
        GuardEnv {
            cli_token: "cli-token-value",
            jwt_secret: SECRET,
            now_sec: NOW,
            api_key_lookup: &|key| key == "sk-good",
        }
    }

    fn token(iat: u64) -> String {
        let mut claims = serde_json::Map::new();
        claims.insert("authenticated".into(), serde_json::Value::Bool(true));
        create_dashboard_auth_token(SECRET, claims, iat).unwrap()
    }

    #[test]
    fn loopback_hostname_forms() {
        for good in [
            "localhost",
            "LOCALHOST:3000",
            " 127.0.0.1 ",
            "::1",
            "[::1]",
            "[::1]:8080",
            "::ffff:127.0.0.1",
        ] {
            assert!(is_loopback_hostname(Some(good)), "{good}");
        }
        for bad in [
            "",
            "example.com",
            "10.0.0.1",
            "::1:8080",
            "[::1",
            "evil.com:80",
        ] {
            assert!(!is_loopback_hostname(Some(bad)), "{bad}");
        }
        assert!(!is_loopback_hostname(None));
    }

    /// `url_hostname` vs Node's `new URL(u).hostname`: same accept/reject set, same
    /// hostname bytes (checked against Node v24 in the B1 harness's origin scenarios).
    #[test]
    fn url_hostname_mirrors_node_url() {
        // WHATWG rejects these — the constructor throws and isLocalRequest's catch turns
        // that into "not local"; Err must mirror the throw, not a guessed hostname.
        for bad in [
            "http://localhost:abc", // invalid port (the old parser said localhost)
            "http://tunnel.example.com:abc", // invalid port in a settings URL
            "http://ts.example.net:zz", // ditto, tailscale
            "http://[::1/dashboard", // bracket mismatch
            "http://tu<nner.example.com", // forbidden host code point
            "not a url",
            "::bad::",
            "//evil.com", // relative: no base
        ] {
            assert!(url_hostname(bad).is_err(), "{bad}");
        }
        // Opaque-path URLs parse with the EMPTY hostname the source sees (host None ->
        // ""), not an error; a loopback word there must still fail the loopback check.
        assert_eq!(url_hostname("mailto:x@localhost").unwrap(), "");
        // Domains lowercase (case + explicit default port); IPv6 keeps Node's brackets
        // and WHATWG mapping; userinfo and ports never leak into the hostname.
        assert_eq!(url_hostname("http://LOCALHOST:80/x").unwrap(), "localhost");
        assert_eq!(url_hostname("HTTP://127.0.0.1:5173").unwrap(), "127.0.0.1");
        assert_eq!(url_hostname("http://[::1]:5173").unwrap(), "[::1]");
        assert_eq!(
            url_hostname("http://[::FFFF:127.0.0.1]").unwrap(),
            "[::ffff:7f00:1]"
        );
        assert_eq!(
            url_hostname("http://user:pw@tunnel.example.com:8443").unwrap(),
            "tunnel.example.com"
        );
        // Non-special opaque hosts keep their case, exactly like Node's `hostname`.
        assert_eq!(url_hostname("foo://LOCALHOST").unwrap(), "LOCALHOST");
    }

    /// `redirect_location` vs `new URL(target, request.url).toString()`: the base is
    /// WHATWG-normalized, not spliced scheme+authority.
    #[test]
    fn redirect_location_uses_whatwg_join() {
        // Host lowercases (the old splice kept `LOCALHOST` verbatim).
        assert_eq!(
            redirect_location("http://LOCALHOST:20128/dashboard", "/login"),
            "http://localhost:20128/login"
        );
        // Default port strips.
        assert_eq!(
            redirect_location("http://localhost:80/dashboard", "/login"),
            "http://localhost/login"
        );
        assert_eq!(
            redirect_location("http://LOCALHOST/dashboard", "/login"),
            "http://localhost/login"
        );
        // Userinfo survives; the base's path/query/fragment are replaced by the target.
        assert_eq!(
            redirect_location("http://user:pw@localhost:20128/dashboard", "/login"),
            "http://user:pw@localhost:20128/login"
        );
        assert_eq!(
            redirect_location(
                "http://localhost:20128/dashboard/deep?next=%2Fx#frag",
                "/login"
            ),
            "http://localhost:20128/login"
        );
        assert_eq!(
            redirect_location("http://user:pw@localhost:20128/?q=1", "/dashboard"),
            "http://user:pw@localhost:20128/dashboard"
        );
        // IPv6 base keeps the bracketed serialization.
        assert_eq!(
            redirect_location("http://[::1]:9/", "/dashboard"),
            "http://[::1]:9/dashboard"
        );
        // A base WHATWG rejects mirrors the source's middleware throw (unreachable for a
        // real NextRequest.url): bare target, as the previous fallback did.
        assert_eq!(redirect_location("not a url", "/login"), "/login");
    }

    #[test]
    fn local_request_needs_loopback_peer_and_origin() {
        // Dev mode, loopback Host, no origin.
        let host = headers(&[("host", "localhost:20128")]);
        assert!(is_local_request(&simple_req(
            "/v1/models",
            &host,
            true,
            None
        )));
        // Non-loopback Host in dev.
        let remote_host = headers(&[("host", "example.com")]);
        assert!(!is_local_request(&simple_req(
            "/v1/models",
            &remote_host,
            true,
            None
        )));
        // Production without peer headers: never local, loopback Host notwithstanding.
        let prod_host = headers(&[("host", "localhost")]);
        assert!(!is_local_request(&simple_req(
            "/v1/models",
            &prod_host,
            false,
            None
        )));
        // Empty x-9r-via-proxy is falsy: does not force remote.
        let empty_via = headers(&[("host", "localhost"), ("x-9r-via-proxy", "")]);
        assert!(is_local_request(&simple_req(
            "/v1/models",
            &empty_via,
            true,
            None
        )));
        // Non-empty via-proxy does.
        let via = headers(&[("host", "localhost"), ("x-9r-via-proxy", "1")]);
        assert!(!is_local_request(&simple_req(
            "/v1/models",
            &via,
            true,
            None
        )));
        // Trusted peer stamps: loopback real-ip is local, remote real-ip is not.
        let peer = headers(&[
            ("x-9r-peer-token", "pt"),
            ("x-9r-real-ip", "::ffff:127.0.0.1"),
        ]);
        assert!(is_local_request(&simple_req(
            "/v1/models",
            &peer,
            false,
            Some("pt")
        )));
        let peer_remote = headers(&[("x-9r-peer-token", "pt"), ("x-9r-real-ip", "10.1.2.3")]);
        assert!(!is_local_request(&simple_req(
            "/v1/models",
            &peer_remote,
            false,
            Some("pt")
        )));
        // Wrong peer token: header proof fails.
        let peer_wrong = headers(&[("x-9r-peer-token", "nope"), ("x-9r-real-ip", "127.0.0.1")]);
        assert!(!is_local_request(&simple_req(
            "/v1/models",
            &peer_wrong,
            false,
            Some("pt")
        )));
        // A loopback peer with a remote Origin is rejected; a bad Origin too; a loopback
        // Origin (bracketed IPv6 form) passes.
        let h_remote = headers(&[
            ("host", "localhost"),
            ("origin", "https://evil.example.com"),
        ]);
        assert!(!is_local_request(&simple_req("/v1", &h_remote, true, None)));
        let h_bad = headers(&[("host", "localhost"), ("origin", "not a url")]);
        assert!(!is_local_request(&simple_req("/v1", &h_bad, true, None)));
        let h_v6 = headers(&[("host", "localhost"), ("origin", "http://[::1]:5173")]);
        assert!(is_local_request(&simple_req("/v1", &h_v6, true, None)));
        let h_ok = headers(&[("host", "localhost"), ("origin", "http://127.0.0.1:5173")]);
        assert!(is_local_request(&simple_req("/v1", &h_ok, true, None)));
    }

    #[test]
    fn api_key_extraction_order_and_falsy_rules() {
        static EMPTY: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
        let cookies = EMPTY.get_or_init(HashMap::new);
        let h = headers(&[
            ("authorization", "Bearer sk-good"),
            ("x-api-key", "disabled-key"),
        ]);
        let r = simple_req("/v1", &h, false, None);
        assert_eq!(extract_api_key(&r), Some("sk-good"));
        let h2 = headers(&[("authorization", "bearer nope"), ("x-api-key", "sk-good")]);
        let r2 = simple_req("/v1", &h2, false, None);
        assert_eq!(extract_api_key(&r2), Some("sk-good"));
        // "Bearer" without the space falls through; empty x-api-key is falsy.
        let h3 = headers(&[("authorization", "Bearer"), ("x-api-key", "")]);
        let r3 = simple_req("/v1", &h3, false, None);
        assert_eq!(extract_api_key(&r3), None);
        // Empty ?key= becomes null like `|| null`.
        let h4 = headers(&[]);
        let mut r4 = simple_req("/v1", &h4, false, None);
        r4.query_key = Some("");
        assert_eq!(extract_api_key(&r4), None);
        r4.query_key = Some("sk-good");
        assert_eq!(extract_api_key(&r4), Some("sk-good"));
        let _ = cookies;
    }

    #[test]
    fn public_llm_paths_match_exact_and_slash_only() {
        assert!(is_public_llm_api("/v1"));
        assert!(is_public_llm_api("/v1/models"));
        assert!(is_public_llm_api("/codex/responses"));
        assert!(!is_public_llm_api("/v1x"));
        assert!(!is_public_llm_api("/V1/models"));
        assert!(!is_public_llm_api("/api/v12"));
    }

    #[test]
    fn decisions_over_the_tables() {
        let e = env();
        let empty_h = headers(&[]);
        let settings = GuardSettings {
            require_login: Some(true),
            tunnel_dashboard_access: Some(true),
            tunnel_url: String::new(),
            tailscale_url: String::new(),
        };
        let decide_at = |path: &str| {
            let r = simple_req(path, &empty_h, false, None);
            decide(&r, Some(&settings), &e)
        };
        // Public path, exact and sub, but not siblings (healthz).
        assert_eq!(decide_at("/api/health"), Decision::Next);
        assert_eq!(decide_at("/api/health/deep"), Decision::Next);
        assert_eq!(
            decide_at("/api/healthz"),
            Decision::Json {
                status: 401,
                body: BODY_UNAUTHORIZED
            }
        );
        // Bare /api escapes the deny branch (no /api/ prefix).
        assert_eq!(decide_at("/api"), Decision::Next);
        // Local-only denial beats everything for its paths.
        assert_eq!(
            decide_at("/api/mcp/list"),
            Decision::Json {
                status: 403,
                body: BODY_LOCAL_ONLY
            }
        );
        // /api/mcp without the trailing slash is not local-only.
        assert_eq!(
            decide_at("/api/mcp"),
            Decision::Json {
                status: 401,
                body: BODY_UNAUTHORIZED
            }
        );
        // Always-protected prefix runs past the slash: database-logs startsWith matches.
        assert_eq!(
            decide_at("/api/settings/database-logs"),
            Decision::Json {
                status: 401,
                body: BODY_UNAUTHORIZED
            }
        );
        // Root redirect carries the base URL's scheme + authority, query dropped.
        static COOKIES: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
        let r = GuardRequest {
            method: "GET",
            path: "/",
            url: "http://127.0.0.1:20128/?x=1",
            query_key: None,
            headers: &empty_h,
            cookies: COOKIES.get_or_init(HashMap::new),
            node_env_development: false,
            peer_token_env: None,
        };
        assert_eq!(
            decide(&r, Some(&settings), &e),
            Decision::Redirect {
                status: 307,
                location: "http://127.0.0.1:20128/dashboard".into()
            }
        );
        // Unknown non-api path falls through open.
        assert_eq!(decide_at("/login"), Decision::Next);
    }

    #[test]
    fn cli_token_and_jwt_unlock_always_protected() {
        let e = env();
        let cli = headers(&[("x-9r-cli-token", "cli-token-value")]);
        assert_eq!(
            decide(&simple_req("/api/shutdown", &cli, false, None), None, &e),
            Decision::Next
        );
        // Wrong CLI token does not.
        let cli_bad = headers(&[("x-9r-cli-token", "cli-token-wrong")]);
        assert_eq!(
            decide(
                &simple_req("/api/shutdown", &cli_bad, false, None),
                None,
                &e
            ),
            Decision::Json {
                status: 401,
                body: BODY_UNAUTHORIZED
            }
        );
        let valid = token(NOW - 3600);
        let expired = token(NOW - 25 * 3600);
        let plain = headers(&[]);
        let with_cookie = |value: &str| {
            let mut c = HashMap::new();
            c.insert(AUTH_COOKIE.to_string(), value.to_string());
            c
        };
        let good_cookies = with_cookie(&valid);
        let r = GuardRequest {
            method: "GET",
            path: "/api/shutdown",
            url: "http://h.test",
            query_key: None,
            headers: &plain,
            cookies: &good_cookies,
            node_env_development: false,
            peer_token_env: None,
        };
        assert_eq!(decide(&r, None, &e), Decision::Next);
        // Expired JWT does not.
        let expired_cookies = with_cookie(&expired);
        let r = GuardRequest {
            cookies: &expired_cookies,
            ..r
        };
        assert_eq!(
            decide(&r, None, &e),
            Decision::Json {
                status: 401,
                body: BODY_UNAUTHORIZED
            }
        );
    }

    #[test]
    fn dashboard_tunnel_block_precedes_everything() {
        let e = env();
        let empty_h = headers(&[]);
        let tunnel = GuardSettings {
            require_login: Some(false),
            tunnel_dashboard_access: Some(false),
            tunnel_url: "https://tunnel.example.com".into(),
            tailscale_url: "http://ts.example.net:8080".into(),
        };
        for host in [
            "tunnel.example.com",
            "TUNNEL.EXAMPLE.COM:8080",
            "ts.example.net:8080",
        ] {
            let h = headers(&[("host", host)]);
            let r = simple_req("/dashboard", &h, false, None);
            assert_eq!(
                decide(&r, Some(&tunnel), &e),
                Decision::Redirect {
                    status: 307,
                    location: "http://h.test/login".into()
                },
                "{host}"
            );
        }
        // Not a tunnel host: requireLogin=false lets it through.
        let h = headers(&[("host", "other.example.org")]);
        let r = simple_req("/dashboard", &h, false, None);
        assert_eq!(decide(&r, Some(&tunnel), &e), Decision::Next);
        // A bad tailscale URL throws out of the try after the locals were set: no block,
        // and requireLogin=false (already assigned) still applies.
        let bad_ts = GuardSettings {
            require_login: Some(false),
            tunnel_dashboard_access: Some(false),
            tunnel_url: "https://tunnel.example.com".into(),
            tailscale_url: ":: not a url".into(),
        };
        let h = headers(&[("host", "tunnel.example.com")]);
        let r = simple_req("/dashboard", &h, false, None);
        assert_eq!(decide(&r, Some(&bad_ts), &e), Decision::Next);
        // requireLogin null (the !== false quirk) counts as login required.
        let null_login = GuardSettings {
            require_login: None,
            tunnel_dashboard_access: Some(true),
            tunnel_url: String::new(),
            tailscale_url: String::new(),
        };
        let h = headers(&[("host", "localhost")]);
        let r = simple_req("/dashboard", &h, false, None);
        assert_eq!(
            decide(&r, Some(&null_login), &e),
            Decision::Redirect {
                status: 307,
                location: "http://h.test/login".into()
            }
        );
        // /dashboardX startsWith-matches the dashboard branch.
        let settings = GuardSettings {
            require_login: Some(true),
            tunnel_dashboard_access: Some(true),
            tunnel_url: String::new(),
            tailscale_url: String::new(),
        };
        let r = simple_req("/dashboardX", &empty_h, false, None);
        assert_eq!(
            decide(&r, Some(&settings), &e),
            Decision::Redirect {
                status: 307,
                location: "http://h.test/login".into()
            }
        );
    }

    #[test]
    fn settings_read_failure_yields_defaults() {
        // loadSettings catch -> null: dashboard keeps login-on defaults, /api requires auth.
        let e = env();
        let empty_h = headers(&[]);
        let r = simple_req("/dashboard", &empty_h, false, None);
        assert_eq!(
            decide(&r, None, &e),
            Decision::Redirect {
                status: 307,
                location: "http://h.test/login".into()
            }
        );
        let r = simple_req("/api/keys", &empty_h, false, None);
        assert_eq!(
            decide(&r, None, &e),
            Decision::Json {
                status: 401,
                body: BODY_UNAUTHORIZED
            }
        );
    }
}
