//! In-memory progressive login lockout with an injected clock.
use crate::trusted_peer::has_trusted_peer_headers;
use std::collections::HashMap;

pub const MAX_FAILS_BEFORE_LOCK: u32 = 5;
pub const LOCK_STEPS_MS: [u64; 4] = [30_000, 120_000, 600_000, 1_800_000];
pub const FAIL_WINDOW_MS: u64 = 3_600_000;

#[derive(Clone, Copy, Debug, Default)]
pub struct Entry {
    pub fails: u32,
    pub lock_until_ms: u64,
    pub lock_level: usize,
    pub last_fail_at_ms: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockStatus {
    pub locked: bool,
    pub retry_after: Option<u64>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FailStatus {
    pub remaining_before_lock: u32,
}

#[derive(Default)]
pub struct LoginLimiter {
    entries: HashMap<String, Entry>,
}
impl LoginLimiter {
    fn entry(&mut self, ip: &str, now_ms: u64) -> Option<Entry> {
        let expired = self.entries.get(ip).is_some_and(|e| {
            e.last_fail_at_ms > 0
                && now_ms.saturating_sub(e.last_fail_at_ms) > FAIL_WINDOW_MS
                && (e.lock_until_ms == 0 || now_ms >= e.lock_until_ms)
        });
        if expired {
            self.entries.remove(ip);
        }
        self.entries.get(ip).copied()
    }
    pub fn check_lock(&mut self, ip: &str, now_ms: u64) -> LockStatus {
        let Some(entry) = self.entry(ip, now_ms) else {
            return LockStatus {
                locked: false,
                retry_after: None,
            };
        };
        let remaining = entry.lock_until_ms.saturating_sub(now_ms);
        if remaining == 0 {
            LockStatus {
                locked: false,
                retry_after: None,
            }
        } else {
            LockStatus {
                locked: true,
                retry_after: Some(remaining.saturating_add(999) / 1000),
            }
        }
    }
    pub fn record_fail(&mut self, ip: &str, now_ms: u64) -> FailStatus {
        let mut entry = self.entry(ip, now_ms).unwrap_or_default();
        entry.fails += 1;
        entry.last_fail_at_ms = now_ms;
        if entry.fails >= MAX_FAILS_BEFORE_LOCK {
            let step = LOCK_STEPS_MS[entry.lock_level.min(LOCK_STEPS_MS.len() - 1)];
            entry.lock_until_ms = now_ms.saturating_add(step);
            entry.lock_level += 1;
            entry.fails = 0;
        }
        let result = FailStatus {
            remaining_before_lock: (MAX_FAILS_BEFORE_LOCK - entry.fails).min(MAX_FAILS_BEFORE_LOCK),
        };
        self.entries.insert(ip.to_owned(), entry);
        result
    }
    pub fn record_success(&mut self, ip: &str) {
        self.entries.remove(ip);
    }
}

/// Uses the stamped real IP only when the peer proof matches. Header keys are canonical lowercase.
pub fn select_client_ip(
    peer_token_env: Option<&str>,
    headers: &HashMap<String, String>,
    trust_proxy: bool,
) -> String {
    if has_trusted_peer_headers(
        peer_token_env,
        headers.get("x-9r-peer-token").map(String::as_str),
    ) && let Some(ip) = headers.get("x-9r-real-ip").filter(|v| !v.is_empty())
    {
        return ip.clone();
    }
    if trust_proxy
        && let Some(xff) = headers.get("x-forwarded-for")
        && let Some(ip) = xff
            .split(',')
            .next()
            .map(str::trim)
            .filter(|v| !v.is_empty())
    {
        return ip.to_owned();
    }
    "unknown".to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn locks_use_all_durations_and_retry_ceiling() {
        let mut l = LoginLimiter::default();
        let mut now = 0;
        for (level, duration) in LOCK_STEPS_MS.into_iter().enumerate() {
            for attempt in 0..5 {
                let status = l.record_fail("x", now + attempt + 1);
                if attempt == 4 {
                    assert_eq!(status.remaining_before_lock, 5);
                }
            }
            assert_eq!(
                l.check_lock("x", now + 5).retry_after,
                Some(duration / 1000)
            );
            now += duration + 5;
            assert!(!l.check_lock("x", now).locked);
            if level + 1 < LOCK_STEPS_MS.len() {
                now += 1;
            }
        }
        l.record_success("x");
        assert!(!l.check_lock("x", now).locked);
    }

    #[test]
    fn window_boundary_and_active_lock_behave_like_javascript() {
        let mut l = LoginLimiter::default();
        for i in 0..4 {
            l.record_fail("x", i + 1);
        }
        assert_eq!(
            l.record_fail("x", FAIL_WINDOW_MS + 4).remaining_before_lock,
            5
        );
        assert_eq!(
            l.record_fail("x", FAIL_WINDOW_MS + 5).remaining_before_lock,
            4
        );
        let mut locked = LoginLimiter::default();
        for i in 0..5 {
            locked.record_fail("x", i + 1);
        }
        assert!(locked.check_lock("x", 1_000).locked);
    }
    #[test]
    fn selection() {
        let mut h = HashMap::new();
        h.insert("x-forwarded-for".into(), " a, b".into());
        assert_eq!(select_client_ip(None, &h, false), "unknown");
        assert_eq!(select_client_ip(None, &h, true), "a");
        h.insert("x-9r-peer-token".into(), "t".into());
        h.insert("x-9r-real-ip".into(), "real".into());
        assert_eq!(select_client_ip(Some("t"), &h, false), "real");
    }
}
