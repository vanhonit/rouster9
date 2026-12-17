//! Unit tests for the F4f account-state port (src/sse/services/auth.js:14-21, 279-379).
//! Fake repositories and a captured log sink; no clock pinning and no real data: the
//! model-lock expiry strings are written through `build_model_lock_update`, which reads the
//! real clock, so the tests assert the deterministic fields (cooldown, lock key, error state,
//! patch shape, log lines) and only sanity-check expiry values. Exact bytes are the F4f
//! differential harness's job.

use super::*;
use std::collections::HashMap;

// src/sse/services/auth.js:19-20 semantics with the harness's frozen instant: 2026-12-10T12:00:00Z.
fn fake_now() -> f64 {
    days_from_civil(2026, 12, 10) as f64 * 86_400_000.0 + 43_200_000.0
}

/// The next-UTC-month boundary `githubMonthlyResetMs` returns for fake_now(): 2027-01-01.
fn github_reset() -> f64 {
    days_from_civil(2027, 1, 1) as f64 * 86_400_000.0
}

#[derive(Default)]
struct FakeDb {
    rows: HashMap<String, Value>,
    updates: Vec<Value>,
    calls: Vec<String>,
}

impl FakeDb {
    fn with_rows(rows: &[Value]) -> Self {
        Self {
            rows: rows
                .iter()
                .cloned()
                .map(|row| {
                    (
                        row.get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned(),
                        row,
                    )
                })
                .collect(),
            updates: Vec::new(),
            calls: Vec::new(),
        }
    }

    fn row_of(&self, id: &str) -> Value {
        self.rows.get(id).cloned().unwrap_or(Value::Null)
    }

    fn last_patch(&self) -> Value {
        self.updates
            .last()
            .and_then(|entry| entry.get("patch"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn wrote(&self) -> bool {
        self.calls
            .iter()
            .any(|name| name == "updateProviderConnection")
    }
}

impl Db for FakeDb {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        self.calls.push(name.to_owned());
        match name {
            "getProviderConnections" => {
                let want = args
                    .first()
                    .and_then(|query| query.get("provider"))
                    .and_then(Value::as_str);
                let list: Vec<Value> = self
                    .rows
                    .values()
                    .filter(|row| row.get("provider").and_then(Value::as_str) == want)
                    .cloned()
                    .collect();
                Ok(Value::Array(list))
            }
            "getProviderConnectionById" => {
                Ok(self.row_of(args.first().and_then(Value::as_str).unwrap_or("")))
            }
            "updateProviderConnection" => {
                let id = args
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let patch = args.get(1).cloned().unwrap_or(Value::Null);
                self.updates.push(json!({ "id": id, "patch": patch }));
                let row = self
                    .rows
                    .entry(id.clone())
                    .or_insert_with(|| json!({ "id": id }));
                if let (Some(row), Some(patch)) = (row.as_object_mut(), patch.as_object()) {
                    for (key, value) in patch {
                        row.insert(key.clone(), value.clone());
                    }
                }
                Ok(json!(true))
            }
            other => Err(format!("unexpected db call: {other}")),
        }
    }
}

#[derive(Default)]
struct Sink {
    warn: Vec<String>,
    error: Vec<String>,
}
impl LogSink for Sink {
    fn warn(&mut self, line: &str) {
        self.warn.push(line.to_owned());
    }
    fn error(&mut self, line: &str) {
        self.error.push(line.to_owned());
    }
}

fn connection(id: &str, provider: &str, extra: &Value) -> Value {
    let mut row = json!({
        "id": id,
        "provider": provider,
        "authType": "oauth",
        "name": format!("name-{id}"),
        "accessToken": "***",
        "isActive": true,
        "backoffLevel": 0,
    });
    if let (Some(row), Some(extra)) = (row.as_object_mut(), extra.as_object()) {
        for (key, value) in extra {
            row.insert(key.clone(), value.clone());
        }
    }
    row
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors markAccountUnavailable's six source parameters plus the db and log sink"
)]
fn mark(
    db: &mut FakeDb,
    sink: &mut Sink,
    id: &str,
    status: i64,
    error_text: &str,
    provider: &str,
    model: &str,
    resets_at_ms: Value,
) -> Result<Value, String> {
    mark_account_unavailable(
        db,
        sink,
        &json!(id),
        &json!(status),
        &json!(error_text),
        &json!(provider),
        &json!(model),
        &resets_at_ms,
        fake_now(),
    )
}

#[test]
fn github_monthly_reset_only_for_github_402_with_monthly_text() {
    let text = "You've reached your additional usage limit for your plan. Your limit will reset on January 1.";
    let now = fake_now();
    assert_eq!(
        github_monthly_reset_ms(&json!(402), &json!(text), &json!("github"), now),
        Some(github_reset())
    );
    // Wrong status, provider, or text all return null; Number("402") === 402 in the source.
    assert_eq!(
        github_monthly_reset_ms(&json!(429), &json!(text), &json!("github"), now),
        None
    );
    assert_eq!(
        github_monthly_reset_ms(&json!(402), &json!(text), &json!("f4f-mark"), now),
        None
    );
    assert_eq!(
        github_monthly_reset_ms(
            &json!(402),
            &json!("rate limit exceeded"),
            &json!("github"),
            now
        ),
        None
    );
    assert_eq!(
        github_monthly_reset_ms(&json!("402"), &json!(text), &json!("github"), now),
        Some(github_reset())
    );
}

#[test]
fn mark_noauth_and_falsy_id_write_nothing() {
    let mut db = FakeDb::default();
    let mut sink = Sink::default();
    for id in [json!("noauth"), json!(""), Value::Null] {
        let out = mark_account_unavailable(
            &mut db,
            &mut sink,
            &id,
            &json!(429),
            &json!("rate limit exceeded"),
            &json!("f4f-mark"),
            &json!("gpt-4"),
            &Value::Null,
            fake_now(),
        )
        .unwrap();
        assert_eq!(out, json!({ "shouldFallback": false, "cooldownMs": 0 }));
    }
    assert!(db.calls.is_empty() && db.updates.is_empty());
    assert!(sink.warn.is_empty() && sink.error.is_empty());
}

#[test]
fn mark_429_locks_model_and_raises_backoff() {
    let mut db = FakeDb::with_rows(&[connection("a", "f4f-mark", &json!({}))]);
    let mut sink = Sink::default();
    let out = mark(
        &mut db,
        &mut sink,
        "a",
        429,
        "Rate limit exceeded, slow down",
        "f4f-mark",
        "gpt-4",
        Value::Null,
    )
    .unwrap();
    assert_eq!(out, json!({ "shouldFallback": true, "cooldownMs": 2000 }));
    // The lock update object comes first, then the fixed fields, in the source's order.
    let patch = db.last_patch();
    let keys: Vec<&str> = patch
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "modelLock_gpt-4",
            "testStatus",
            "lastError",
            "errorCode",
            "lastErrorAt",
            "backoffLevel"
        ]
    );
    assert_eq!(patch.get("testStatus"), Some(&json!("unavailable")));
    assert_eq!(
        patch.get("lastError"),
        Some(&json!("Rate limit exceeded, slow down"))
    );
    assert_eq!(patch.get("errorCode"), Some(&json!(429)));
    assert_eq!(patch.get("backoffLevel"), Some(&json!(1)));
    assert_eq!(
        patch.get("lastErrorAt"),
        Some(&json!(iso_of_ms(fake_now() as i64)))
    );
    // The expiry rides the real clock through build_model_lock_update: a string that parses
    // to roughly real-now + cooldown (the service clock is only pinned in the probe).
    let expiry = js_date_get_time(patch.get("modelLock_gpt-4").unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.0;
    assert!(
        (expiry - (now + 2000.0)).abs() < 5000.0,
        "expiry {expiry} vs now+2000"
    );
    assert_eq!(
        sink.warn,
        ["⚠️  [AUTH] name-a locked modelLock_gpt-4 for 2s [429]"]
    );
    assert_eq!(
        sink.error,
        ["❌ f4f-mark [429]: Rate limit exceeded, slow down"]
    );
}

#[test]
fn mark_second_429_raises_level_again() {
    let mut db = FakeDb::with_rows(&[connection("b", "f4f-mark", &json!({}))]);
    let mut sink = Sink::default();
    let first = mark(
        &mut db,
        &mut sink,
        "b",
        429,
        "Rate limit exceeded, slow down",
        "f4f-mark",
        "gpt-4",
        Value::Null,
    )
    .unwrap();
    assert_eq!(first.get("cooldownMs"), Some(&json!(2000)));
    let second = mark(
        &mut db,
        &mut sink,
        "b",
        429,
        "Rate limit exceeded, slow down",
        "f4f-mark",
        "gpt-4",
        Value::Null,
    )
    .unwrap();
    assert_eq!(
        second,
        json!({ "shouldFallback": true, "cooldownMs": 4000 })
    );
    assert_eq!(db.last_patch().get("backoffLevel"), Some(&json!(2)));
    assert_eq!(
        sink.warn[1],
        "⚠️  [AUTH] name-b locked modelLock_gpt-4 for 4s [429]"
    );
}

#[test]
fn mark_request_scoped_writes_nothing() {
    let mut db = FakeDb::with_rows(&[connection(
        "c",
        "f4f-mark",
        &json!({ "lastError": "seed-marker", "errorCode": 500 }),
    )]);
    let mut sink = Sink::default();
    let out = mark(
        &mut db,
        &mut sink,
        "c",
        400,
        "context length exceeded",
        "f4f-mark",
        "gpt-4",
        Value::Null,
    )
    .unwrap();
    assert_eq!(out, json!({ "shouldFallback": false, "cooldownMs": 0 }));
    assert!(!db.wrote());
    assert!(sink.warn.is_empty() && sink.error.is_empty());
    // The seeded error marker is untouched.
    assert_eq!(
        db.row_of("c").get("lastError").and_then(Value::as_str),
        Some("seed-marker")
    );
}

#[test]
fn mark_resets_at_caps_non_claude() {
    let mut db = FakeDb::with_rows(&[connection("r", "f4f-reset", &json!({}))]);
    let mut sink = Sink::default();
    let out = mark(
        &mut db,
        &mut sink,
        "r",
        429,
        "usage limit reached",
        "f4f-reset",
        "gpt-4",
        json!(fake_now() + 7_200_000.0),
    )
    .unwrap();
    assert_eq!(
        out,
        json!({ "shouldFallback": true, "cooldownMs": 1_800_000 })
    );
    assert_eq!(db.last_patch().get("backoffLevel"), Some(&json!(0)));
    assert_eq!(
        sink.warn,
        ["⚠️  [AUTH] name-r locked modelLock_gpt-4 for 1800s [429]"]
    );
    assert_eq!(sink.error, ["❌ f4f-reset [429]: usage limit reached"]);
}

#[test]
fn mark_resets_at_full_window_for_claude() {
    let mut db = FakeDb::with_rows(&[connection("rc", "claude", &json!({}))]);
    let mut sink = Sink::default();
    let out = mark(
        &mut db,
        &mut sink,
        "rc",
        429,
        "usage limit reached",
        "claude",
        "gpt-4",
        json!(fake_now() + 7_200_000.0),
    )
    .unwrap();
    assert_eq!(out.get("cooldownMs"), Some(&json!(7_200_000)));
    assert_eq!(db.last_patch().get("backoffLevel"), Some(&json!(0)));
    assert_eq!(
        sink.warn,
        ["⚠️  [AUTH] name-rc locked modelLock_gpt-4 for 7200s [429]"]
    );
}

#[test]
fn mark_github_402_monthly_locks_all() {
    let mut db = FakeDb::with_rows(&[connection("gh", "github", &json!({}))]);
    let mut sink = Sink::default();
    let text = "You've reached your additional usage limit for your plan. Your limit will reset on January 1.";
    let out = mark(
        &mut db,
        &mut sink,
        "gh",
        402,
        text,
        "github",
        "claude-sonnet-4",
        Value::Null,
    )
    .unwrap();
    assert_eq!(
        out,
        json!({ "shouldFallback": true, "cooldownMs": 1_857_600_000 })
    );
    let patch = db.last_patch();
    let keys: Vec<&str> = patch
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "modelLock___all",
            "testStatus",
            "lastError",
            "errorCode",
            "lastErrorAt",
            "backoffLevel"
        ]
    );
    assert_eq!(patch.get("backoffLevel"), Some(&json!(0)));
    assert_eq!(patch.get("lastError"), Some(&json!(text)));
    assert_eq!(
        sink.warn,
        ["⚠️  [AUTH] name-gh locked modelLock___all for 1857600s [402]"]
    );
    assert_eq!(sink.error, [format!("❌ github [402]: {text}")]);
    // Without a pinned service clock the expiry is real-now + cooldown: sanity window only.
    let cooldown = github_reset() - fake_now();
    let expiry = js_date_get_time(patch.get("modelLock___all").unwrap()).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
        * 1000.0;
    assert!(
        (expiry - (now + cooldown)).abs() < 5000.0,
        "expiry {expiry} vs now+{cooldown}"
    );
}

#[test]
fn mark_truncates_reason_to_200_utf16_units() {
    let long = "x".repeat(300);
    let mut db = FakeDb::with_rows(&[connection("t", "f4f-mark", &json!({}))]);
    let mut sink = Sink::default();
    mark(
        &mut db,
        &mut sink,
        "t",
        429,
        &long,
        "f4f-mark",
        "gpt-4",
        Value::Null,
    )
    .unwrap();
    let patch = db.last_patch();
    assert_eq!(
        patch.get("lastError").and_then(Value::as_str).map(str::len),
        Some(200)
    );
    // The console.error line carries the truncated reason only.
    assert_eq!(
        sink.error[0],
        format!("❌ f4f-mark [429]: {}", "x".repeat(200))
    );
}

#[test]
fn mark_conn_name_prefers_display_name_then_name_then_email_then_id() {
    let cases = [
        (
            json!({ "displayName": "disp", "name": "nm", "email": "em" }),
            "disp",
        ),
        (json!({ "name": "nm", "email": "em" }), "nm"),
        // JS ||: the truthy base name wins, so the email fallback needs a falsy name first.
        (json!({ "name": "", "email": "em" }), "em"),
        (json!({ "name": "", "email": "" }), "abcdefgh"),
    ];
    for (extra, expected) in cases {
        let mut db = FakeDb::with_rows(&[connection("abcdefghij", "f4f-mark", &extra)]);
        let mut sink = Sink::default();
        mark(
            &mut db,
            &mut sink,
            "abcdefghij",
            429,
            "Rate limit exceeded, slow down",
            "f4f-mark",
            "m",
            Value::Null,
        )
        .unwrap();
        let expected_prefix = format!("⚠️  [AUTH] {expected} locked ");
        assert!(
            sink.warn[0].starts_with(&expected_prefix),
            "warn was: {}",
            sink.warn[0]
        );
    }
}

#[test]
fn clear_noauth_and_clean_rows_write_nothing() {
    let mut db = FakeDb::default();
    let mut sink = Sink::default();
    let out = clear_account_error(
        &mut db,
        &mut sink,
        &json!("noauth"),
        &json!({}),
        &json!("m1"),
        fake_now(),
    )
    .unwrap();
    assert_eq!(out, Value::Null);
    assert!(db.calls.is_empty());

    let mut db = FakeDb::with_rows(&[connection("clean", "f4f-clear", &json!({}))]);
    let row = db.row_of("clean");
    let out = clear_account_error(
        &mut db,
        &mut sink,
        &json!("clean"),
        &row,
        &json!("m1"),
        fake_now(),
    )
    .unwrap();
    assert_eq!(out, Value::Null);
    assert!(!db.wrote());
    assert!(sink.warn.is_empty() && sink.error.is_empty());
}

#[test]
fn clear_resets_error_state_when_no_active_lock_remains() {
    let mut db = FakeDb::with_rows(&[connection(
        "reset",
        "f4f-clear",
        &json!({
            "modelLock_m1": "2020-01-01T00:00:00.000Z",
            "modelLock_m2": "2020-01-02T00:00:00.000Z",
            "testStatus": "unavailable",
            "lastError": "seeded boom",
            "errorCode": 429,
            "lastErrorAt": "2020-01-01T00:00:00.000Z",
            "backoffLevel": 3,
        }),
    )]);
    let mut sink = Sink::default();
    let row = db.row_of("reset");
    let out = clear_account_error(
        &mut db,
        &mut sink,
        &json!("reset"),
        &row,
        &json!("m2"),
        fake_now(),
    )
    .unwrap();
    assert_eq!(out, Value::Null);
    assert_eq!(
        db.last_patch(),
        json!({
            "modelLock_m1": Value::Null,
            "modelLock_m2": Value::Null,
            "testStatus": "active",
            "lastError": Value::Null,
            "errorCode": Value::Null,
            "lastErrorAt": Value::Null,
            "backoffLevel": 0,
        })
    );
}

#[test]
fn clear_reads_wrapped_connection() {
    let mut db = FakeDb::with_rows(&[connection(
        "w",
        "f4f-clear",
        &json!({
            "modelLock_m1": "2020-01-01T00:00:00.000Z",
            "testStatus": "unavailable",
            "lastError": "seeded boom",
        }),
    )]);
    let mut sink = Sink::default();
    let current = json!({ "_connection": db.row_of("w") });
    let out = clear_account_error(
        &mut db,
        &mut sink,
        &json!("w"),
        &current,
        &json!("m1"),
        fake_now(),
    )
    .unwrap();
    assert_eq!(out, Value::Null);
    assert_eq!(
        db.last_patch(),
        json!({
            "modelLock_m1": Value::Null,
            "testStatus": "active",
            "lastError": Value::Null,
            "errorCode": Value::Null,
            "lastErrorAt": Value::Null,
            "backoffLevel": 0,
        })
    );
}

#[test]
fn clear_keeps_error_state_when_other_lock_is_active() {
    let mut db = FakeDb::with_rows(&[connection(
        "keep",
        "f4f-clear",
        &json!({
            "modelLock_m2": "2030-01-01T00:00:00.000Z",
            "modelLock_m3": "2030-01-02T00:00:00.000Z",
            "testStatus": "unavailable",
            "lastError": "seeded boom",
            "errorCode": 429,
            "backoffLevel": 2,
        }),
    )]);
    let mut sink = Sink::default();
    let row = db.row_of("keep");
    let out = clear_account_error(
        &mut db,
        &mut sink,
        &json!("keep"),
        &row,
        &json!("m2"),
        fake_now(),
    )
    .unwrap();
    assert_eq!(out, Value::Null);
    // Only the cleared key is nulled; the error state is kept.
    assert_eq!(db.last_patch(), json!({ "modelLock_m2": Value::Null }));
}

#[test]
fn clear_returns_when_only_a_foreign_active_lock_and_no_error_state() {
    let mut db = FakeDb::with_rows(&[connection(
        "idle",
        "f4f-clear",
        &json!({ "modelLock_m9": "2030-01-01T00:00:00.000Z" }),
    )]);
    let mut sink = Sink::default();
    let row = db.row_of("idle");
    let out = clear_account_error(
        &mut db,
        &mut sink,
        &json!("idle"),
        &row,
        &json!("m1"),
        fake_now(),
    )
    .unwrap();
    assert_eq!(out, Value::Null);
    assert!(!db.wrote());
}
