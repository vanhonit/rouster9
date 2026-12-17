//! Retry seam corresponding to `open-sse/services/tokenRefresh.js`.
use serde_json::Value;

/// Run a refresh closure with the source's bounded retry count.
pub fn refresh_with_retry<F>(mut refresh: F) -> Option<Value>
where
    F: FnMut() -> Option<Value>,
{
    for _attempt in 0..3 {
        if let Some(credentials) = refresh() {
            return Some(credentials);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::refresh_with_retry;
    use serde_json::json;

    #[test]
    fn returns_first_success() {
        let mut calls = 0;
        let result = refresh_with_retry(|| {
            calls += 1;
            (calls == 2).then(|| json!({"accessToken":"new"}))
        });
        assert_eq!(result, Some(json!({"accessToken":"new"})));
        assert_eq!(calls, 2);
    }

    #[test]
    fn stops_after_three_attempts() {
        let mut calls = 0;
        let result = refresh_with_retry(|| {
            calls += 1;
            None
        });
        assert_eq!(result, None);
        assert_eq!(calls, 3);
    }
}
