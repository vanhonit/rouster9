//! Provider-independent OAuth 2.0 authorization-code + PKCE S256 session core.
//! No HTTP is performed here: callers receive the URL and exchange parameters.
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use getrandom::fill as random_fill;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use url::Url;

const MAX_SESSIONS: usize = 1024;
const MAX_AGE: Duration = Duration::from_secs(600);

#[derive(Clone, PartialEq, Eq)]
pub struct OAuthConfig {
    pub provider: String,
    pub client_id: String,
    pub authorization_url: String,
    pub token_url: String,
    pub redirect_uri: String,
    pub scopes: Vec<String>,
    /// Parameters the provider wants in the link besides the standard ones.
    pub extra_params: Vec<(String, String)>,
}
impl OAuthConfig {
    /// A `PROVIDER_OAUTH` entry of the provider registry (`authorizeUrl`, `tokenUrl`, `clientId`,
    /// `scope`, `extraParams`).
    pub fn from_registry(
        provider: &str,
        entry: &serde_json::Value,
        redirect_uri: &str,
    ) -> Result<Self, String> {
        let text = |key: &str| {
            let value = entry[key].as_str();
            value.ok_or_else(|| format!("{provider} has no {key}"))
        };
        let extra = entry["extraParams"].as_object().into_iter().flatten();
        Ok(Self {
            provider: provider.to_owned(),
            client_id: text("clientId")?.to_owned(),
            authorization_url: text("authorizeUrl")?.to_owned(),
            token_url: text("tokenUrl")?.to_owned(),
            redirect_uri: redirect_uri.to_owned(),
            scopes: text("scope")?.split(' ').map(str::to_owned).collect(),
            extra_params: extra
                .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
                .collect(),
        })
    }
}
impl fmt::Debug for OAuthConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthConfig")
            .field("provider", &self.provider)
            .field("client_id", &"[REDACTED]")
            .field("authorization_url", &self.authorization_url)
            .field("token_url", &self.token_url)
            .field("redirect_uri", &self.redirect_uri)
            .field("scopes", &self.scopes)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct ExchangeParameters {
    pub token_url: String,
    pub client_id: String,
    pub code: String,
    pub redirect_uri: String,
    pub code_verifier: String,
}
impl fmt::Debug for ExchangeParameters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ExchangeParameters([REDACTED])")
    }
}

struct Session {
    config: OAuthConfig,
    initiating_session: String,
    verifier: String,
    expires: Instant,
}

#[derive(Default)]
pub struct OAuthSessions {
    sessions: Mutex<HashMap<String, Session>>,
}
impl OAuthSessions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin(&self, config: &OAuthConfig, initiating_session: &str) -> Result<String, String> {
        self.begin_at(config, initiating_session, Instant::now())
    }

    fn begin_at(
        &self,
        config: &OAuthConfig,
        initiating_session: &str,
        now: Instant,
    ) -> Result<String, String> {
        validate_config(config)?;
        if initiating_session.is_empty() {
            return Err("initiating session must not be empty".into());
        }
        let state = random_token(32)?;
        let verifier = random_token(32)?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let mut store = self
            .sessions
            .lock()
            .map_err(|_| "session store unavailable")?;
        store.retain(|_, s| s.expires > now);
        if store.len() >= MAX_SESSIONS {
            return Err("OAuth session store full".into());
        }
        store.insert(
            state.clone(),
            Session {
                config: config.clone(),
                initiating_session: initiating_session.to_owned(),
                verifier,
                expires: now + MAX_AGE,
            },
        );
        let mut url =
            Url::parse(&config.authorization_url).map_err(|_| "invalid authorization URL")?;
        url.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &config.client_id)
            .append_pair("redirect_uri", &config.redirect_uri)
            .append_pair("scope", &config.scopes.join(" "))
            .append_pair("code_challenge", &challenge)
            .append_pair("code_challenge_method", "S256")
            .extend_pairs(&config.extra_params)
            .append_pair("state", &state);
        // A space as `%20`, like `encodeURIComponent`; a real plus sign is `%2B` here.
        Ok(String::from(url).replace('+', "%20"))
    }

    /// Validate and consume state before returning the future adapter's exchange parameters.
    pub fn complete(
        &self,
        config: &OAuthConfig,
        initiating_session: &str,
        state: &str,
        code: &str,
    ) -> Result<ExchangeParameters, String> {
        self.complete_at(config, initiating_session, state, code, Instant::now())
    }

    fn complete_at(
        &self,
        config: &OAuthConfig,
        initiating_session: &str,
        state: &str,
        code: &str,
        now: Instant,
    ) -> Result<ExchangeParameters, String> {
        validate_config(config)?;
        if code.is_empty() {
            return Err("authorization code must not be empty".into());
        }
        let mut store = self
            .sessions
            .lock()
            .map_err(|_| "session store unavailable")?;
        let session = store
            .remove(state)
            .ok_or("unknown, expired, or replayed OAuth state")?;
        if session.expires <= now {
            return Err("unknown, expired, or replayed OAuth state".into());
        }
        if session.config != *config || session.initiating_session != initiating_session {
            return Err("OAuth state binding mismatch".into());
        }
        Ok(ExchangeParameters {
            token_url: config.token_url.clone(),
            client_id: config.client_id.clone(),
            code: code.into(),
            redirect_uri: session.config.redirect_uri,
            code_verifier: session.verifier,
        })
    }
}

fn random_token(size: usize) -> Result<String, String> {
    let mut bytes = vec![0; size];
    random_fill(&mut bytes).map_err(|_| "OS randomness unavailable")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn validate_config(c: &OAuthConfig) -> Result<(), String> {
    if c.provider.trim().is_empty() || c.client_id.trim().is_empty() {
        return Err("provider and client ID are required".into());
    }
    for (name, value) in [
        ("authorization", &c.authorization_url),
        ("token", &c.token_url),
    ] {
        let u = Url::parse(value).map_err(|_| format!("invalid {name} URL"))?;
        if u.scheme() != "https"
            || u.host_str().is_none()
            || !u.username().is_empty()
            || u.password().is_some()
            || u.fragment().is_some()
        {
            return Err(format!("{name} URL must be trusted HTTPS without userinfo"));
        }
    }
    let r = Url::parse(&c.redirect_uri).map_err(|_| "invalid redirect URI")?;
    // RFC 8252 permits HTTP callbacks on loopback for native apps. It prefers the literal
    // addresses; `localhost` is what OpenAI has registered for the Codex client.
    let loopback = matches!(r.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
    if !(r.scheme() == "https" || (r.scheme() == "http" && loopback))
        || r.host_str().is_none()
        || !r.username().is_empty()
        || r.password().is_some()
        || r.fragment().is_some()
    {
        return Err(
            "redirect URI must be HTTPS or HTTP on loopback, without userinfo or fragment".into(),
        );
    }
    let authorization =
        Url::parse(&c.authorization_url).map_err(|_| "invalid authorization URL")?;
    const RESERVED: [&str; 7] = [
        "response_type",
        "client_id",
        "redirect_uri",
        "scope",
        "state",
        "code_challenge",
        "code_challenge_method",
    ];
    let mut extra = c.extra_params.iter();
    if authorization
        .query_pairs()
        .any(|(key, _)| RESERVED.contains(&key.as_ref()))
        || extra.any(|(key, _)| RESERVED.contains(&key.as_str()))
    {
        return Err("authorization URL contains reserved OAuth parameters".into());
    }
    if c.scopes
        .iter()
        .any(|s| s.trim().is_empty() || s.chars().any(char::is_whitespace))
    {
        return Err("scopes must be non-empty tokens".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> OAuthConfig {
        OAuthConfig {
            provider: "test-provider".into(),
            client_id: "trusted-client".into(),
            authorization_url: "https://auth.example/authorize".into(),
            token_url: "https://auth.example/token".into(),
            redirect_uri: "https://app.example/callback".into(),
            scopes: vec!["openid".into(), "profile".into()],
            extra_params: vec![],
        }
    }
    fn query(url: &str, key: &str) -> String {
        Url::parse(url)
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == key)
            .unwrap()
            .1
            .into_owned()
    }
    #[test]
    fn challenge_matches_rfc7636_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
    #[test]
    fn begin_emits_pkce_and_exchange_is_one_time() {
        let c = config();
        let sessions = OAuthSessions::new();
        let u = sessions.begin(&c, "browser-1").unwrap();
        assert_eq!(query(&u, "code_challenge_method"), "S256");
        assert_eq!(query(&u, "response_type"), "code");
        let state = query(&u, "state");
        let exchange = sessions
            .complete(&c, "browser-1", &state, "auth-code")
            .unwrap();
        assert_eq!(
            URL_SAFE_NO_PAD.encode(Sha256::digest(exchange.code_verifier.as_bytes())),
            query(&u, "code_challenge")
        );
        assert!(
            sessions
                .complete(&c, "browser-1", &state, "auth-code")
                .is_err()
        );
    }
    #[test]
    fn mismatched_state_bindings_are_rejected_and_consumed() {
        for mismatch in ["provider", "session", "redirect"] {
            let c = config();
            let sessions = OAuthSessions::new();
            let u = sessions.begin(&c, "browser-1").unwrap();
            let state = query(&u, "state");
            let mut other = c.clone();
            let who = match mismatch {
                "provider" => {
                    other.provider = "elsewhere".into();
                    "browser-1"
                }
                "redirect" => {
                    other.redirect_uri = "https://other.example/cb".into();
                    "browser-1"
                }
                _ => "browser-2",
            };
            assert!(sessions.complete(&other, who, &state, "code").is_err());
            assert!(sessions.complete(&c, "browser-1", &state, "code").is_err());
        }
    }
    #[test]
    fn binds_token_endpoint_and_client_and_redacts_exchange() {
        let sessions = OAuthSessions::new();
        let c = config();
        for endpoint in [true, false] {
            let state = query(&sessions.begin(&c, "browser").unwrap(), "state");
            let mut other = c.clone();
            if endpoint {
                other.token_url = "https://other.example/token".into();
            } else {
                other.client_id = "other-client".into();
            }
            assert!(
                sessions
                    .complete(&other, "browser", &state, "code")
                    .is_err()
            );
        }
        let state = query(&sessions.begin(&c, "browser").unwrap(), "state");
        let exchange = sessions
            .complete(&c, "browser", &state, "private-code")
            .unwrap();
        let debug = format!("{exchange:?}");
        assert!(!debug.contains("private-code"));
        assert!(!debug.contains(&exchange.code_verifier));
    }

    #[test]
    fn loopback_allowed_but_parameter_collision_rejected() {
        let mut c = config();
        c.redirect_uri = "http://127.0.0.1:8080/callback".into();
        assert!(OAuthSessions::new().begin(&c, "browser").is_ok());
        c.authorization_url.push_str("?state=bad");
        assert!(OAuthSessions::new().begin(&c, "browser").is_err());
    }

    #[test]
    fn expires_and_redirect_must_be_https() {
        let c = config();
        let sessions = OAuthSessions::new();
        let now = Instant::now();
        let u = sessions.begin_at(&c, "s", now).unwrap();
        assert!(
            sessions
                .complete_at(&c, "s", &query(&u, "state"), "code", now + MAX_AGE)
                .is_err()
        );
        for uri in [
            "http://app.example/cb",
            "http://localhost.evil.example/cb",
            "javascript:alert(1)",
            "https://user:pass@app.example/cb",
        ] {
            let mut bad = c.clone();
            bad.redirect_uri = uri.into();
            assert!(validate_config(&bad).is_err());
        }
    }
}
