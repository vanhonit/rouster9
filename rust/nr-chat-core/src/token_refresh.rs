//! `refreshWithRetry` of `open-sse/services/tokenRefresh.js:273-295`.
use serde_json::Value;

const MAX_ATTEMPTS: u32 = 3;
const RETRY_STEP_MS: f64 = 1000.0;

/// Up to three attempts, with one second before the second and two before the third.
pub fn refresh_with_retry(
    refresh: &mut dyn FnMut() -> Option<Value>,
    wait: &mut dyn FnMut(f64),
) -> Option<Value> {
    (0..MAX_ATTEMPTS).find_map(|attempt| {
        if attempt > 0 {
            wait(f64::from(attempt) * RETRY_STEP_MS);
        }
        refresh()
    })
}

#[cfg(test)]
mod tests {
    use super::refresh_with_retry;
    use serde_json::json;

    fn run(answer_at: usize) -> (Option<serde_json::Value>, usize, Vec<f64>) {
        let (mut calls, mut waits) = (0, Vec::new());
        let result = refresh_with_retry(
            &mut || {
                calls += 1;
                (calls == answer_at).then(|| json!({"accessToken": "new"}))
            },
            &mut |ms| waits.push(ms),
        );
        (result, calls, waits)
    }

    #[test]
    fn returns_first_success() {
        let (result, calls, waits) = run(2);
        assert_eq!(result, Some(json!({"accessToken": "new"})));
        assert_eq!((calls, waits), (2, vec![1000.0]));
    }

    #[test]
    fn stops_after_three_attempts() {
        let (result, calls, waits) = run(9);
        assert_eq!(result, None);
        assert_eq!((calls, waits), (3, vec![1000.0, 2000.0]));
    }
}
