use serde_json::Value;

/// `src/app/api/version/route.js:4`: package name queried from npm.
pub const NPM_PACKAGE_NAME: &str = "9router";

/// `src/app/api/version/route.js:5`: one-hour version cache lifetime.
pub const VERSION_CACHE_TTL_MS: i64 = 3_600_000;

/// `src/app/api/version/route.js:13-15`: upstream request timeout.
pub const REQUEST_TIMEOUT_MS: u64 = 4_000;

/// `src/app/api/version/route.js:14`: build the npm latest-version URL.
pub fn registry_url(base: Option<&str>) -> String {
    match base {
        Some(value) => format!("{}/{NPM_PACKAGE_NAME}/latest", value.trim_end_matches('/')),
        None => format!("https://registry.npmjs.org/{NPM_PACKAGE_NAME}/latest"),
    }
}

/// `src/app/api/version/route.js:33-41`: compare the first three dotted numeric parts.
pub fn compare_versions(a: &str, b: &str) -> i8 {
    let parts_a: Vec<Option<f64>> = a.split('.').map(js_number).collect();
    let parts_b: Vec<Option<f64>> = b.split('.').map(js_number).collect();
    for index in 0..3 {
        let left = parts_a.get(index).copied().flatten();
        let right = parts_b.get(index).copied().flatten();
        if let (Some(left), Some(right)) = (left, right) {
            if left > right {
                return 1;
            }
            if left < right {
                return -1;
            }
        }
    }
    0
}

/// `src/app/api/version/route.js:34-35`: JavaScript `Number(string)` for version parts.
fn js_number(value: &str) -> Option<f64> {
    let value =
        value.trim_matches(|character: char| character.is_whitespace() || character == '\u{feff}');
    if value.is_empty() {
        return Some(0.0);
    }
    if value == "Infinity" || value == "+Infinity" {
        return Some(f64::INFINITY);
    }
    if value == "-Infinity" {
        return Some(f64::NEG_INFINITY);
    }
    let lowercase = value.to_ascii_lowercase();
    if lowercase.starts_with("inf")
        || lowercase == "nan"
        || (lowercase.starts_with("nan") && lowercase[3..].trim().is_empty())
    {
        return None;
    }
    if value.starts_with("0x") || value.starts_with("0X") {
        return u64::from_str_radix(&value[2..], 16)
            .ok()
            .map(|number| number as f64);
    }
    value.parse::<f64>().ok()
}

/// `src/app/api/version/route.js:21-24`: parse the npm response and extract its version.
pub fn latest_from_body(body: &str) -> Option<String> {
    let value: Value = serde_json::from_str(body).ok()?;
    let version = value.as_object()?.get("version")?;
    if !is_truthy(version) {
        return None;
    }
    // The original would throw when a truthy non-string reaches compareVersions; keep the
    // library pure and represent that npm-invalid response as no usable version.
    version.as_str().map(ToOwned::to_owned)
}

/// `src/app/api/version/route.js:8`: in-process latest-version cache.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct VersionCache {
    pub value: Option<String>,
    pub fetched_at_ms: i64,
}

impl VersionCache {
    /// `src/app/api/version/route.js:44-45`: return an unexpired cached value.
    pub fn cached(&self, now_ms: i64) -> Option<&str> {
        if self.value.is_some() && now_ms - self.fetched_at_ms < VERSION_CACHE_TTL_MS {
            return self.value.as_deref();
        }
        None
    }

    /// `src/app/api/version/route.js:48-51`: store only successful lookups.
    pub fn store(&mut self, latest: Option<&str>, now_ms: i64) {
        if let Some(latest) = latest {
            self.value = Some(latest.to_owned());
            self.fetched_at_ms = now_ms;
        }
    }
}

/// `src/app/api/version/route.js:60`: serialize the version response with stable key order.
pub fn response_json(current_version: &str, latest_version: Option<&str>) -> String {
    let current = serde_json::to_string(current_version).unwrap_or_else(|_| "null".to_owned());
    let latest = latest_version
        .map(|value| serde_json::to_string(value).unwrap_or_else(|_| "null".to_owned()))
        .unwrap_or_else(|| "null".to_owned());
    let has_update =
        latest_version.is_some_and(|latest| compare_versions(latest, current_version) > 0);
    format!(
        "{{\"currentVersion\":{current},\"latestVersion\":{latest},\"hasUpdate\":{has_update}}}"
    )
}

/// `src/app/api/version/route.js:21`: JavaScript truthiness used by `version || null`.
fn is_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(value) => value.as_f64().is_some_and(|number| number != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert_eq!(compare_versions("0.6.1", "0.5.131"), 1);
        assert_eq!(compare_versions("0.5.131", "0.6.1"), -1);
        assert_eq!(compare_versions("1.0", "1.0.0"), 0);
        assert_eq!(compare_versions("1.2.3", "1.2.3"), 0);
        assert_eq!(compare_versions("1.10.0", "1.9.0"), 1);
        assert_eq!(compare_versions("1.x.0", "1.0.0"), 0);
        assert_eq!(compare_versions("1.inf.0", "1.0.0"), 0);
        assert_eq!(compare_versions("06.1.0", "6.0.0"), 1);
        assert_eq!(compare_versions("", "0.0.0"), 0);
        assert_eq!(compare_versions("1.0.0-beta", "1.0.0"), 0);
    }

    #[test]
    fn converts_js_numbers() {
        assert_eq!(js_number(" 2 "), Some(2.0));
        assert_eq!(js_number("1e2"), Some(100.0));
        assert_eq!(js_number("0x10"), Some(16.0));
        assert_eq!(js_number("Infinity"), Some(f64::INFINITY));
        assert_eq!(js_number("Infinity "), Some(f64::INFINITY));
        assert!(js_number("inf").is_none());
        assert!(js_number("nan").is_none());
        assert!(js_number("\u{feff}2\u{feff}").is_some());
        assert!(js_number("abc").is_none());
        assert_eq!(js_number("+3"), Some(3.0));
        assert_eq!(js_number("-0"), Some(-0.0));
        assert_eq!(js_number("5."), Some(5.0));
    }

    #[test]
    fn parses_latest_versions() {
        assert_eq!(
            latest_from_body(r#"{"version":"1.2.3"}"#),
            Some("1.2.3".to_owned())
        );
        assert_eq!(latest_from_body(r#"{"version":""}"#), None);
        assert_eq!(latest_from_body(r#"{"version":null}"#), None);
        assert_eq!(latest_from_body(r#"{}"#), None);
        assert_eq!(latest_from_body("[]"), None);
        assert_eq!(latest_from_body("null"), None);
        assert_eq!(latest_from_body("not json"), None);
    }

    #[test]
    fn caches_versions() {
        let mut cache = VersionCache::default();
        assert_eq!(cache.cached(0), None);
        cache.store(Some("1.2.3"), 100);
        assert_eq!(cache.cached(100 + VERSION_CACHE_TTL_MS - 1), Some("1.2.3"));
        assert_eq!(cache.cached(100 + VERSION_CACHE_TTL_MS), None);
        cache.store(None, 999);
        assert_eq!(cache.value, Some("1.2.3".to_owned()));
        assert_eq!(cache.fetched_at_ms, 100);
    }

    #[test]
    fn builds_registry_urls() {
        assert_eq!(
            registry_url(None),
            "https://registry.npmjs.org/9router/latest"
        );
        assert_eq!(
            registry_url(Some("https://example.test")),
            "https://example.test/9router/latest"
        );
        assert_eq!(
            registry_url(Some("https://example.test///")),
            "https://example.test/9router/latest"
        );
    }

    #[test]
    fn serializes_responses_exactly() {
        assert_eq!(
            response_json("0.5.131", Some("0.6.1")),
            r#"{"currentVersion":"0.5.131","latestVersion":"0.6.1","hasUpdate":true}"#
        );
        assert_eq!(
            response_json("0.5.131", None),
            r#"{"currentVersion":"0.5.131","latestVersion":null,"hasUpdate":false}"#
        );
    }
}
