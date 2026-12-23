//! Pure dashboard authentication primitives. HTTP cookie serialization is intentionally out
//! of scope; callers apply `CookieSpec` to their framework's cookie API.
//!
//! Known deviations from the JS original (`jose` `jwtVerify` with a symmetric secret),
//! documented and intentionally not changed:
//! - jose also accepts HS384 and HS512 tokens signed with the same secret; this crate
//!   accepts HS256 only. The server never issues HS384/HS512.
//! - jose validates an `nbf` claim when present (rejects a token not yet valid); this
//!   crate ignores `nbf`. The server never issues an `nbf` claim.
use bcrypt::verify as bcrypt_verify;
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation, decode, encode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{fs, io, path::Path};

pub const DEFAULT_PASSWORD: &str = "123456";
pub const SESSION_MAX_AGE_SEC: u64 = 86_400;
pub const COOKIE_NAME: &str = "auth_token";

pub enum AuthError {
    Io(io::Error),
    InvalidPasswordHash,
    Jwt(jsonwebtoken::errors::Error),
}

impl std::fmt::Debug for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Io(_) => "AuthError::Io",
            Self::InvalidPasswordHash => "AuthError::InvalidPasswordHash",
            Self::Jwt(_) => "AuthError::Jwt",
        })
    }
}
impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Io(_) => "authentication storage error",
            Self::InvalidPasswordHash => "invalid password hash",
            Self::Jwt(_) => "authentication token error",
        })
    }
}
impl std::error::Error for AuthError {}
impl From<io::Error> for AuthError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<jsonwebtoken::errors::Error> for AuthError {
    fn from(e: jsonwebtoken::errors::Error) -> Self {
        Self::Jwt(e)
    }
}

/// Loads the source-compatible secret. `random` is injected to make tests deterministic.
pub fn load_jwt_secret<F>(
    jwt_secret_env: Option<&str>,
    data_dir: &Path,
    mut random: F,
) -> Result<String, AuthError>
where
    F: FnMut() -> Result<[u8; 32], AuthError>,
{
    if let Some(secret) = jwt_secret_env {
        return Ok(secret.to_owned());
    }
    let file = data_dir.join("jwt-secret");
    match fs::read_to_string(&file) {
        Ok(secret) => Ok(secret.trim().to_owned()),
        Err(_) => {
            fs::create_dir_all(data_dir)?;
            let bytes = random()?;
            let secret = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
            fs::write(&file, &secret)?;
            set_private_mode(&file)?;
            Ok(secret)
        }
    }
}

/// Production secret loader using operating-system randomness.
pub fn load_jwt_secret_os(
    jwt_secret_env: Option<&str>,
    data_dir: &Path,
) -> Result<String, AuthError> {
    load_jwt_secret(jwt_secret_env, data_dir, || {
        let mut bytes = [0_u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| AuthError::Io(io::Error::other(e.to_string())))?;
        Ok(bytes)
    })
}

#[cfg(unix)]
fn set_private_mode(path: &Path) -> Result<(), AuthError> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o600);
    fs::set_permissions(path, permissions)?;
    Ok(())
}
#[cfg(not(unix))]
fn set_private_mode(_path: &Path) -> Result<(), AuthError> {
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Claims {
    #[serde(flatten)]
    pub values: Map<String, Value>,
}
impl Claims {
    pub fn new(mut caller_claims: Map<String, Value>, issued_at: u64) -> Self {
        let mut values = Map::new();
        values.insert("authenticated".into(), Value::Bool(true));
        values.append(&mut caller_claims);
        values.insert("iat".into(), Value::from(issued_at));
        values.insert("exp".into(), Value::from(issued_at + SESSION_MAX_AGE_SEC));
        Self { values }
    }
}

pub fn create_dashboard_auth_token(
    secret: &str,
    caller_claims: Map<String, Value>,
    now_sec: u64,
) -> Result<String, AuthError> {
    let claims = Claims::new(caller_claims, now_sec);
    let mut header = Header::new(Algorithm::HS256);
    header.typ = None;
    Ok(encode(
        &header,
        &claims,
        &(EncodingKey::from_secret(secret.as_bytes())?),
    )?)
}

pub fn verify_dashboard_auth_token(secret: &str, token: Option<&str>, now_sec: u64) -> bool {
    get_dashboard_auth_session(secret, token, now_sec).is_some()
}

pub fn get_dashboard_auth_session(
    secret: &str,
    token: Option<&str>,
    now_sec: u64,
) -> Option<Claims> {
    let token = token?;
    let mut validation = Validation::new(Algorithm::HS256);
    validation.validate_exp = false;
    validation.leeway = 0;
    validation.reject_tokens_expiring_in_less_than = 0;
    validation.required_spec_claims.clear();
    validation.validate_nbf = false;
    let decoded = decode::<Claims>(
        token,
        &(DecodingKey::from_secret(secret.as_bytes()).ok()?),
        &validation,
    )
    .ok()?;
    if let Some(exp) = decoded.claims.values.get("exp") {
        // jose: a present `exp` that is not a JSON number is a claim-validation failure.
        let exp = exp.as_f64()?;
        // jose: expired when `exp <= now`, so the exp second itself is rejected.
        if exp <= now_sec as f64 {
            return None;
        }
    }
    Some(decoded.claims)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CookieSpec {
    pub name: &'static str,
    pub http_only: bool,
    pub secure: bool,
    pub same_site_lax: bool,
    pub path: &'static str,
    pub max_age: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CookieAction {
    Delete { name: &'static str },
}
pub fn secure_cookie(force_secure_env_is_true: bool, forwarded_proto: Option<&str>) -> bool {
    force_secure_env_is_true || forwarded_proto == Some("https")
}
pub fn auth_cookie_spec(secure: bool) -> CookieSpec {
    CookieSpec {
        name: COOKIE_NAME,
        http_only: true,
        secure,
        same_site_lax: true,
        path: "/",
        max_age: SESSION_MAX_AGE_SEC,
    }
}
/// Delete action for framework cookie stores; the framework owns deletion syntax.
pub fn clear_cookie_action() -> CookieAction {
    CookieAction::Delete { name: COOKIE_NAME }
}

/// `bcrypt.hash(password, await bcrypt.genSalt(10))`
pub fn hash_password(password: &str) -> Option<String> {
    bcrypt::hash(password, 10).ok()
}

pub fn verify_password(
    password: Option<&str>,
    stored_hash: Option<&str>,
    initial_password_env: Option<&str>,
) -> Result<bool, AuthError> {
    let Some(password) = password.filter(|p| !p.is_empty()) else {
        return Ok(false);
    };
    if let Some(hash) = stored_hash.filter(|h| !h.is_empty()) {
        // bcryptjs `compare`: any stored hash whose length is not 60 resolves `false` before
        // salt validation. A 60-char hash throws only for the salt errors the helper names
        // (bcryptjs 3.0.3, probe-verified) — the login route turns that into a 500.
        if bcryptjs_salt_error(hash).is_some() {
            return Err(AuthError::InvalidPasswordHash);
        }
        if hash.chars().count() != 60 {
            return Ok(false);
        }
        // bcryptjs then hashes with lenient decoding and string-compares the stored hash, so a
        // hash it accepts but the Rust verifier rejects (e.g. a space inside the salt) simply
        // compared unequal: `false`, never an error.
        return Ok(bcrypt_verify(password, hash).unwrap_or(false));
    }
    // JS `process.env.INITIAL_PASSWORD || "123456"`: an empty value falls back to the default.
    let initial = initial_password_env
        .filter(|p| !p.is_empty())
        .unwrap_or(DEFAULT_PASSWORD);
    Ok(password == initial)
}

/// bcryptjs 3.0.3 salt validation for a stored hash, so the login route can reproduce the exact
/// 500 body the JS original produces when `bcrypt.compare` throws. Mirrors bcryptjs `hash()`
/// (index.js: version, revision, `$2$$` NUL-minor layout, separator, rounds) and returns the
/// byte-identical `Error` message, or `None` when bcryptjs does not throw: the hash is not 60
/// characters, or the salt validates, or the rounds are non-numeric (bcryptjs' `parseInt` then
/// yields NaN, which passes its rounds guard, so `compare` hashes and resolves `false`).
/// Every message below is probe-verified against the installed bcryptjs.
pub fn bcryptjs_salt_error(hash: &str) -> Option<String> {
    // JS `.length` counts UTF-16 units; bcrypt hashes are ASCII, where both counts agree.
    let chars: Vec<char> = hash.chars().collect();
    if chars.len() != 60 {
        return None;
    }
    let text = |from: usize, to: usize| chars[from..to].iter().collect::<String>();
    if chars[0] != '$' || chars[1] != '2' {
        return Some(format!("Invalid salt version: {}", text(0, 2)));
    }
    // `$2$$` is the pre-2a "NUL minor" layout: rounds start one character earlier.
    let offset = if chars[2] == '$' {
        3
    } else {
        // Only the a/b/y revisions are accepted; `$2x$` is rejected.
        if !matches!(chars[2], 'a' | 'b' | 'y') || chars[3] != '$' {
            return Some(format!("Invalid salt revision: {}", text(2, 4)));
        }
        4
    };
    if chars[offset + 2] > '$' {
        return Some("Missing salt rounds".into());
    }
    let (Some(tens), Some(units)) = (chars[offset].to_digit(10), chars[offset + 1].to_digit(10))
    else {
        return None;
    };
    let rounds = tens * 10 + units;
    if (4..=31).contains(&rounds) {
        None
    } else {
        Some(format!("Illegal number of rounds (4-31): {rounds}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    #[test]
    fn secret_precedence_trim_and_generation() {
        let dir = TempDir::new().unwrap();
        let dir = dir.path();
        assert_eq!(
            load_jwt_secret(Some(" x "), dir, || unreachable!()).unwrap(),
            " x "
        );
        let file = dir.join("jwt-secret");
        fs::write(&file, "  saved \n").unwrap();
        assert_eq!(
            load_jwt_secret(None, dir, || unreachable!()).unwrap(),
            "saved"
        );
        let generated_dir = TempDir::new().unwrap();
        let secret = load_jwt_secret(None, generated_dir.path(), || Ok([0xab; 32])).unwrap();
        assert_eq!(secret.len(), 64);
        assert!(
            secret
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(generated_dir.path().join("jwt-secret"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
    }
    #[test]
    fn jwt_claims_override_and_expiry() {
        let mut map = Map::new();
        map.insert("authenticated".into(), Value::Bool(false));
        map.insert("x".into(), Value::from(1));
        let token = create_dashboard_auth_token("test", map, 100).unwrap();
        let claims = get_dashboard_auth_session("test", Some(&token), 101).unwrap();
        assert_eq!(
            claims.values.get("authenticated"),
            Some(&Value::Bool(false))
        );
        assert!(verify_dashboard_auth_token(
            "test",
            Some(&token),
            100 + SESSION_MAX_AGE_SEC - 1
        ));
        assert!(!verify_dashboard_auth_token(
            "test",
            Some(&token),
            100 + SESSION_MAX_AGE_SEC
        ));
        assert!(!verify_dashboard_auth_token(
            "test",
            Some(&token),
            100 + SESSION_MAX_AGE_SEC + 1
        ));
        let header: Value = serde_json::from_slice(
            &base64::Engine::decode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                token.split('.').next().unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(header, serde_json::json!({"alg": "HS256"}));
        assert!(!verify_dashboard_auth_token("test", Some("bad"), 101));
    }

    #[test]
    fn signed_token_without_exp_matches_jose_optional_expiration() {
        let header = Header::new(Algorithm::HS256);
        let claims = serde_json::json!({"authenticated": true});
        let token = jsonwebtoken::encode(
            &header,
            &claims,
            &jsonwebtoken::EncodingKey::from_secret(b"test").unwrap(),
        )
        .unwrap();
        let mut validation = Validation::new(Algorithm::HS256);
        validation.validate_exp = false;
        validation.required_spec_claims.clear();
        let decoded = jsonwebtoken::decode::<Claims>(
            &token,
            &jsonwebtoken::DecodingKey::from_secret(b"test").unwrap(),
            &validation,
        );
        assert!(decoded.is_ok(), "decode failed: {:?}", decoded.err());
        assert!(verify_dashboard_auth_token("test", Some(&token), 999));
        assert_eq!(
            get_dashboard_auth_session("test", Some(&token), 999)
                .unwrap()
                .values
                .get("authenticated"),
            Some(&Value::Bool(true))
        );
    }

    #[test]
    fn payload_key_order_matches_jose() {
        let mut map = Map::new();
        map.insert("x".into(), Value::from(1));
        map.insert("authenticated".into(), Value::Bool(false));
        let token = create_dashboard_auth_token("test", map, 100).unwrap();
        let payload = base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            token.split('.').nth(1).unwrap(),
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&payload).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["authenticated", "x", "iat", "exp"]);
        assert_eq!(value["authenticated"], Value::Bool(false));
        assert_eq!(value["iat"], Value::from(100));
        // jose overwrites a caller-supplied `iat` in place: the key is not moved, and the
        // issued-at value wins (probed against jose 6.3.1: `new SignJWT({iat: 5})` +
        // `.setIssuedAt(1000)` yields `["authenticated","iat","exp"]` with iat 1000).
        let mut with_iat = Map::new();
        with_iat.insert("iat".into(), Value::from(5));
        with_iat.insert("authenticated".into(), Value::Bool(true));
        let token = create_dashboard_auth_token("test", with_iat, 100).unwrap();
        let payload = base64::Engine::decode(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD,
            token.split('.').nth(1).unwrap(),
        )
        .unwrap();
        let value: Value = serde_json::from_slice(&payload).unwrap();
        let keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["authenticated", "iat", "exp"]);
        assert_eq!(value["iat"], Value::from(100));
        assert_eq!(value["exp"], Value::from(100 + SESSION_MAX_AGE_SEC));
    }

    #[test]
    fn non_numeric_exp_is_rejected_like_jose() {
        for exp in [serde_json::json!("99999999999"), serde_json::json!("abc")] {
            let claims = serde_json::json!({"authenticated": true, "exp": exp});
            let token = jsonwebtoken::encode(
                &Header::new(Algorithm::HS256),
                &claims,
                &jsonwebtoken::EncodingKey::from_secret(b"test").unwrap(),
            )
            .unwrap();
            assert!(!verify_dashboard_auth_token("test", Some(&token), 1));
        }
    }

    #[test]
    fn empty_initial_password_env_falls_back_to_default() {
        assert!(verify_password(Some("123456"), None, Some("")).unwrap());
        assert!(!verify_password(Some(""), None, Some("")).unwrap());
        assert!(verify_password(Some("custom"), None, Some("custom")).unwrap());
        assert!(!verify_password(Some("123456"), None, Some("custom")).unwrap());
    }

    #[test]
    fn clear_action_names_cookie_only() {
        assert_eq!(
            clear_cookie_action(),
            CookieAction::Delete { name: COOKIE_NAME }
        );
    }

    #[test]
    fn malformed_stored_hash_matches_bcryptjs_compare() {
        // bcryptjs: `hash.length !== 60` resolves false — no error for short hashes.
        assert!(!verify_password(Some("x"), Some("not-a-real-hash"), None).unwrap());
        // A 60-char hash with an invalid salt is where bcryptjs throws; redacted here.
        let hash = format!("$2a$99${}", "a".repeat(53));
        assert_eq!(hash.len(), 60);
        let error = verify_password(Some("x"), Some(&hash), None).unwrap_err();
        assert_eq!(error.to_string(), "invalid password hash");
        assert_eq!(format!("{error:?}"), "AuthError::InvalidPasswordHash");
        assert_eq!(
            verify_password(Some("x"), Some(&format!("$2a$12x{}", "a".repeat(53))), None)
                .unwrap_err()
                .to_string(),
            "invalid password hash"
        );
        // bcryptjs accepts these and compares unequal: false, never an error (probe-verified).
        assert!(
            !verify_password(Some("x"), Some(&format!("$2a$4x${}", "a".repeat(53))), None).unwrap()
        );
        assert!(
            !verify_password(Some("x"), Some(&format!("$2a$12 {}", "a".repeat(53))), None).unwrap()
        );
    }

    #[test]
    fn bcryptjs_salt_error_messages_are_byte_identical() {
        let fill = |prefix: &str| format!("{prefix}{}", "a".repeat(60 - prefix.len()));
        assert_eq!(
            bcryptjs_salt_error(&fill("xx")).as_deref(),
            Some("Invalid salt version: xx")
        );
        assert_eq!(
            bcryptjs_salt_error(&fill("$2x$04$")).as_deref(),
            Some("Invalid salt revision: x$")
        );
        assert_eq!(
            bcryptjs_salt_error(&fill("$2a$99$")).as_deref(),
            Some("Illegal number of rounds (4-31): 99")
        );
        for (prefix, message) in [
            ("$2a$00$", "Illegal number of rounds (4-31): 0"),
            ("$2a$03$", "Illegal number of rounds (4-31): 3"),
            ("$2a$32$", "Illegal number of rounds (4-31): 32"),
            ("$2a$12x", "Missing salt rounds"),
            ("$2$$12$", "Missing salt rounds"),
        ] {
            assert_eq!(
                bcryptjs_salt_error(&fill(prefix)).as_deref(),
                Some(message),
                "{prefix}"
            );
        }
        // A valid hash validates cleanly; short hashes never reach salt validation.
        let valid = bcrypt::hash("secret", 4).unwrap();
        assert_eq!(bcryptjs_salt_error(&valid), None);
        assert_eq!(bcryptjs_salt_error("not-a-real-hash"), None);
        // bcryptjs resolves false for non-numeric rounds (NaN passes its guard) and for a
        // separator character it tolerates: no error.
        for prefix in ["$2a$xy$", "$2a$!2$", "$2a$12 "] {
            assert_eq!(bcryptjs_salt_error(&fill(prefix)), None, "{prefix}");
        }
    }

    #[test]
    fn cookies_passwords() {
        assert!(secure_cookie(false, Some("https")));
        assert!(!secure_cookie(false, Some("HTTPS")));
        assert!(secure_cookie(true, None));
        assert!(!verify_password(None, None, None).unwrap());
        assert!(verify_password(Some("123456"), None, None).unwrap());
        assert!(!verify_password(Some("x"), None, None).unwrap());
        let hash = bcrypt::hash("secret", 4).unwrap();
        assert!(verify_password(Some("secret"), Some(&hash), None).unwrap());
        assert!(!verify_password(Some("wrong"), Some(&hash), None).unwrap());
        // Short stored hash: bcryptjs resolves false instead of throwing.
        assert!(!verify_password(Some("secret"), Some("bad"), None).unwrap());
    }
}
