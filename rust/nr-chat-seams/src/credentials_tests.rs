//! Unit tests for the F4d credential-selection port (src/sse/services/auth.js:45-267).
//! Fake ordered repositories, mirroring the repo's priority-sorted rows; no real data. The
//! crate forbids `unsafe`, so the shared model-lock ports cannot be pinned through
//! `RUST_ANYTHING_NOW_MS` here — their expiry fixtures are computed relative to the real clock
//! they read, at now + 91s: `formatRetryAfter` ceils that to 91s → "reset after 1m 31s", and
//! the text stays stable for any sub-second drift between reading the clock and the assertion.
//! The service's own clock is the `now_ms` parameter, so the round-robin `lastUsedAt` write is
//! asserted byte-exactly. Exact bytes across both runtimes are the F4d differential
//! harness's job.

use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn real_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// A lock 91s ahead of the clock the shared ports read: inside (90s, 91s] the formatted text
/// is always "reset after 1m 31s" (Math.ceil), never the truncated "1m 30s".
fn lock_91s() -> String {
    iso_of_ms(real_now_ms() + 91_000)
}

fn lock_in(ms: i64) -> String {
    iso_of_ms(real_now_ms() + ms)
}

fn conn(id: &str, priority: i64) -> Value {
    json!({
        "id": id,
        "provider": "p",
        "authType": "oauth",
        "name": format!("conn-{id}"),
        "isActive": true,
        "priority": priority,
    })
}

/// `{ ...base, ...extra }` for the row fixtures (`json!` has no struct-update syntax).
fn row(base: Value, extra: Value) -> Value {
    let mut out = base;
    if let (Some(object), Some(over)) = (out.as_object_mut(), extra.as_object()) {
        for (key, value) in over {
            object.insert(key.clone(), value.clone());
        }
    }
    out
}

/// Ordered fake repositories: the real `getProviderConnections` returns provider rows sorted
/// by priority, so tests seed rows already in that order.
#[derive(Default)]
struct FakeDb {
    rows: Vec<Value>,
    settings: Value,
    updates: Vec<(Value, Value)>,
}

impl FakeDb {
    fn with_rows(rows: &[Value]) -> Self {
        Self {
            rows: rows.to_vec(),
            settings: json!({}),
            updates: Vec::new(),
        }
    }

    fn with_settings(mut self, settings: Value) -> Self {
        self.settings = settings;
        self
    }
}

impl Db for FakeDb {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        match name {
            "getProviderConnections" => {
                let want = args
                    .first()
                    .and_then(|query| query.get("provider"))
                    .and_then(Value::as_str);
                Ok(Value::Array(
                    self.rows
                        .iter()
                        .filter(|row| row.get("provider").and_then(Value::as_str) == want)
                        .cloned()
                        .collect(),
                ))
            }
            "getSettings" => Ok(self.settings.clone()),
            "updateProviderConnection" => {
                self.updates.push((
                    args.first().cloned().unwrap_or(Value::Null),
                    args.get(1).cloned().unwrap_or(Value::Null),
                ));
                Ok(Value::Bool(true))
            }
            _ => Err(format!("repository function not ported: {name}")),
        }
    }
}

// src/sse/services/auth.js:144-167 with the shared ports.
#[test]
fn all_rate_limited_reports_ceil_text_and_earliest() {
    let soon = lock_91s();
    let later = lock_in(7_200_000);
    let mut db = FakeDb::with_rows(&[
        row(
            conn("a", 1),
            json!({"modelLock_probe": later, "lastError": "late", "errorCode": 429}),
        ),
        row(conn("b", 2), json!({"modelLock_probe": soon})),
    ]);
    let out =
        get_provider_credentials(&mut db, "p", None, Some("probe"), &json!({}), 0.0).expect("call");
    assert_eq!(out["allRateLimited"], json!(true));
    // auth.js:156-162: the earliest expiry across connections, re-encoded, with the shared
    // Math.ceil — 91s, not a truncated 90s.
    assert_eq!(out["retryAfter"], json!(soon));
    assert_eq!(out["retryAfterHuman"], "reset after 1m 31s");
    // auth.js:158, 164-165: the error fields come from the FIRST locked connection (a), not
    // the one holding the earliest expiry (b).
    assert_eq!(out["lastError"], "late");
    assert_eq!(out["lastErrorCode"], 429);
}

// src/sse/services/auth.js:113 + accountFallback.js:137-150: with no model the lock lives on
// `modelLock___all`, and that expiry still anchors the retry answer.
#[test]
fn account_wide_lock_anchors_retry_without_model() {
    let soon = lock_91s();
    let mut db = FakeDb::with_rows(&[row(
        conn("a", 1),
        json!({"modelLock___all": soon, "lastError": "acct", "errorCode": 429}),
    )]);
    let out = get_provider_credentials(&mut db, "p", None, None, &json!({}), 0.0).expect("call");
    assert_eq!(out["allRateLimited"], json!(true));
    assert_eq!(out["retryAfter"], json!(soon));
    assert_eq!(out["retryAfterHuman"], "reset after 1m 31s");
    assert_eq!(out["lastError"], "acct");
    assert_eq!(out["lastErrorCode"], 429);
}

// src/sse/services/auth.js:226-229: fill-first keeps the repo's priority order.
#[test]
fn fill_first_returns_first_available_with_row() {
    let mut db = FakeDb::with_rows(&[conn("a", 1), conn("b", 2)]);
    let out = get_provider_credentials(&mut db, "p", None, None, &json!({}), 0.0).expect("call");
    assert!(out.get("allRateLimited").is_none());
    assert_eq!(out["connectionId"], "a");
    assert_eq!(out["availableAccountCount"], 2);
    assert_eq!(out["connectionName"], "conn-a");
    assert_eq!(out["_connection"]["id"], "a");
}

// accountFallback.js:145-150: an expired lock is no longer active, so the account is usable.
#[test]
fn expired_lock_is_available_again() {
    let past = lock_in(-3_600_000);
    let mut db = FakeDb::with_rows(&[row(conn("a", 1), json!({"modelLock_probe": past}))]);
    let out =
        get_provider_credentials(&mut db, "p", None, Some("probe"), &json!({}), 0.0).expect("call");
    assert_eq!(out["connectionId"], "a");
}

// src/sse/services/auth.js:93-101: the empty authType filter returns null BEFORE the lock
// branch — a locked-but-wrong-auth connection never produces allRateLimited.
#[test]
fn no_matching_auth_type_is_null() {
    let soon = lock_91s();
    let mut db = FakeDb::with_rows(&[row(
        conn("a", 1),
        json!({"authType": "apikey", "modelLock___all": soon}),
    )]);
    let out = get_provider_credentials(
        &mut db,
        "p",
        None,
        None,
        &json!({ "authType": "oauth" }),
        0.0,
    )
    .expect("call");
    assert_eq!(out, Value::Null);
}

// src/sse/services/auth.js:205-208: the sticky write stamps `new Date().toISOString()` from the
// pinned `now_ms`, byte-exactly.
#[test]
fn round_robin_stamps_last_used_from_the_pinned_clock() {
    let now = days_from_civil(2027, 1, 10) as f64 * 86_400_000.0 + 43_200_000.0;
    let mut db = FakeDb::with_rows(&[conn("a", 1), conn("b", 2)]).with_settings(json!({
        "fallbackStrategy": "round-robin",
        "stickyRoundRobinLimit": 3,
        "providerStrategies": {},
    }));
    let out = get_provider_credentials(&mut db, "p", None, None, &json!({}), now).expect("call");
    assert_eq!(out["connectionId"], "a");
    assert_eq!(db.updates.len(), 1);
    assert_eq!(db.updates[0].0, json!("a"));
    assert_eq!(
        db.updates[0].1,
        json!({"lastUsedAt":"2027-01-10T12:00:00.000Z","consecutiveUseCount":1})
    );
}
