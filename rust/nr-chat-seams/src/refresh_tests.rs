//! F4e unit tests for `check_and_refresh_token` / `update_provider_credentials` over fake
//! seams: no network, no real data, one pinned clock for every statement the port reads.

use super::*;
use serde_json::json;
use std::collections::VecDeque;

const NOW: f64 = 1_700_000_000_000.0; // 2023-11-14T22:13:20.000Z
const ISO_FAR: &str = "2023-11-15T23:13:20.000Z"; // NOW + 25h: beyond every refresh lead

struct FakeDb {
    row: Value,
    applied: Vec<Value>,
}
impl Db for FakeDb {
    fn call(&mut self, name: &str, args: &[Value]) -> Result<Value, String> {
        match name {
            "getProviderConnectionById" => Ok(self.row.clone()),
            "updateProviderConnection" => {
                // The repository cannot persist without a connection id.
                if args.first().map(nr_jsw::truthy).unwrap_or(false) {
                    self.applied
                        .push(args.get(1).cloned().unwrap_or(Value::Null));
                    Ok(json!(true))
                } else {
                    Err("missing connection id".into())
                }
            }
            _ => Err(format!("unexpected seam call: {name}")),
        }
    }
}

/// The recorder from the probe: records `refresh-loader` rows, pops one scenario step per call.
struct StepClients {
    refresh_steps: VecDeque<Value>,
    copilot_steps: VecDeque<Value>,
    rows: Vec<Value>,
}
impl StepClients {
    fn new(refresh: Value, copilot: Value) -> Self {
        let queue = |value: Value| -> VecDeque<Value> {
            value
                .as_array()
                .map(|steps| steps.iter().cloned().collect())
                .unwrap_or_default()
        };
        Self {
            refresh_steps: queue(refresh),
            copilot_steps: queue(copilot),
            rows: Vec::new(),
        }
    }
}
impl RefreshClients for StepClients {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        credentials: &Value,
    ) -> Result<Option<Value>, String> {
        self.rows.push(json!({
            "ev": "refresh-loader",
            "fn": "refreshProviderCredentials",
            "args": [provider, credentials],
        }));
        match self.refresh_steps.pop_front() {
            None => Ok(None),
            Some(step) => {
                if nr_jsw::truthy(step.get("throw").unwrap_or(&Value::Null)) {
                    Err(step
                        .get("message")
                        .and_then(Value::as_str)
                        .filter(|message| !message.is_empty())
                        .unwrap_or("offline refresh failure")
                        .to_owned())
                } else {
                    Ok(Some(step.get("result").cloned().unwrap_or(Value::Null)))
                }
            }
        }
    }
    fn refresh_copilot_token(&mut self, token: &Value) -> Option<Value> {
        self.rows.push(json!({
            "ev": "refresh-loader",
            "fn": "refreshCopilotToken",
            "args": [token],
        }));
        self.copilot_steps
            .pop_front()
            .map(|step| step.get("result").cloned().unwrap_or(Value::Null))
    }
}

fn drive(
    provider: &str,
    credentials: Value,
    options: Value,
    row: Value,
    clients: &mut StepClients,
) -> (Result<Value, String>, Vec<Value>) {
    let mut db = FakeDb {
        row,
        applied: Vec::new(),
    };
    let result = check_and_refresh_token(&mut db, clients, provider, &credentials, &options, NOW);
    (result, db.applied)
}

fn db_row(refresh_token: &str, last_refresh_at: Value) -> Value {
    let mut row = json!({
        "id": "c1",
        "provider": "claude",
        "authType": "oauth",
        "accessToken": "db-access",
        "refreshToken": refresh_token,
        "expiresAt": "2023-11-14T22:13:21.000Z",
        "isActive": true,
    });
    if nr_jsw::truthy(&last_refresh_at) {
        js_set(&mut row, "lastRefreshAt", last_refresh_at);
    }
    row
}

#[test]
fn iso_helpers_round_trip() {
    assert_eq!(iso_of_ms(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(iso_of_ms(1_700_003_600_000), "2023-11-14T23:13:20.000Z");
    assert_eq!(
        js_date_get_time(&json!("2023-11-14T22:13:20.000Z")),
        Some(1_700_000_000_000.0)
    );
    assert_eq!(js_date_get_time(&json!("")), None);
    assert_eq!(js_date_get_time(&json!("not-a-date")), None);
    assert_eq!(js_date_get_time(&json!(20991231)), Some(20991231.0));
}

#[test]
fn adopts_newer_db_refresh_token() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "old-access",
        "refreshToken": "old-refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
        "lastRefreshAt": "2023-11-14T22:13:20.000Z",
    });
    let row = db_row("db-rotated-refresh", json!("2023-11-14T22:13:25.000Z"));
    let mut clients = StepClients::new(
        json!([{ "result": { "accessToken": "new-access", "refreshToken": "new-refresh" } }]),
        json!([]),
    );
    let (result, applied) = drive("nous", credentials, json!({}), row, &mut clients);
    let creds = result.expect("refresh succeeds");
    // The recorder saw the adopted snapshot: the DB's rotated refresh token wins.
    assert_eq!(clients.rows.len(), 1);
    assert_eq!(
        clients.rows[0]["args"][1]["refreshToken"],
        "db-rotated-refresh"
    );
    assert_eq!(clients.rows[0]["args"][1]["accessToken"], "db-access");
    assert_eq!(creds["refreshToken"], "new-refresh");
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0]["refreshToken"], "new-refresh");
    // Only fields present in the refresh result are written.
    assert!(prop(&applied[0], "lastRefreshAt").is_null());
}

#[test]
fn stale_db_snapshot_is_not_adopted() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "old-access",
        "refreshToken": "old-refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
        "lastRefreshAt": "2023-11-14T22:13:30.000Z",
    });
    let row = db_row("db-stale-refresh", json!("2023-11-14T22:13:25.000Z"));
    let mut clients = StepClients::new(json!([]), json!([]));
    let (result, applied) = drive("nous", credentials, json!({}), row, &mut clients);
    let creds = result.expect("no refresh step, no error");
    assert_eq!(creds["refreshToken"], "old-refresh");
    assert!(applied.is_empty());
}

#[test]
fn gate_skips_far_expiry_without_force() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "access",
        "refreshToken": "refresh",
        "expiresAt": ISO_FAR,
    });
    let row = db_row("refresh", Value::Null);
    let mut clients = StepClients::new(json!([]), json!([]));
    let (result, applied) = drive("nous", credentials, json!({}), row, &mut clients);
    let creds = result.expect("call succeeds");
    assert!(clients.rows.is_empty(), "no refresh call beyond the lead");
    assert!(applied.is_empty(), "no database write without a refresh");
    assert_eq!(creds["accessToken"], "access");
    assert_eq!(creds["expiresAt"], ISO_FAR);
}

#[test]
fn force_option_bypasses_the_gate() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "access",
        "refreshToken": "refresh",
        "expiresAt": ISO_FAR,
    });
    let row = db_row("refresh", Value::Null);
    let mut clients = StepClients::new(json!([{ "result": { "apiKey": "fresh-key" } }]), json!([]));
    let (result, applied) = drive(
        "nous",
        credentials,
        json!({ "force": true }),
        row,
        &mut clients,
    );
    let creds = result.expect("refresh succeeds");
    assert_eq!(
        clients.rows.len(),
        1,
        "force refreshes a far-from-expiry token"
    );
    assert_eq!(creds["apiKey"], "fresh-key");
    assert_eq!(applied[0]["apiKey"], "fresh-key");
}

#[test]
fn refresh_merges_expires_in_and_specific_data() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "old-access",
        "refreshToken": "old-refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
        "providerSpecificData": { "keep": "yes" },
    });
    let row = db_row("refresh", Value::Null);
    let mut clients = StepClients::new(
        json!([{
            "result": {
                "accessToken": "new-access",
                "expiresIn": 3600,
                "idToken": "new-id",
                "providerSpecificData": { "added": "yes" },
            }
        }]),
        json!([]),
    );
    let (result, applied) = drive("claude", credentials, json!({}), row, &mut clients);
    let creds = result.expect("refresh succeeds");
    // expiresIn spreads into the returned credentials and recomputes expiresAt.
    assert_eq!(creds["accessToken"], "new-access");
    assert_eq!(creds["expiresIn"], 3600);
    assert_eq!(creds["expiresAt"], iso_of_ms(1_700_003_600_000));
    assert_eq!(
        creds["providerSpecificData"],
        json!({ "keep": "yes", "added": "yes" })
    );
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0]["accessToken"], "new-access");
    assert_eq!(applied[0]["expiresAt"], iso_of_ms(1_700_003_600_000));
    assert_eq!(applied[0]["expiresIn"], 3600);
    assert_eq!(applied[0]["idToken"], "new-id");
    assert_eq!(
        applied[0]["providerSpecificData"],
        json!({ "keep": "yes", "added": "yes" })
    );
    assert!(prop(&applied[0], "refreshToken").is_null());
}

#[test]
fn expires_at_result_normalizes_and_derives_expires_in() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "old-access",
        "refreshToken": "old-refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
    });
    let row = db_row("refresh", Value::Null);
    let mut clients = StepClients::new(
        json!([{ "result": { "accessToken": "new-access", "expiresAt": "2099-01-01T00:00:00Z" } }]),
        json!([]),
    );
    let (result, applied) = drive("nous", credentials, json!({}), row, &mut clients);
    let creds = result.expect("refresh succeeds");
    assert_eq!(creds["expiresAt"], "2099-01-01T00:00:00.000Z");
    let expected = js_date_get_time(&json!("2099-01-01T00:00:00.000Z"))
        .map(|ms| ((ms - NOW) / 1000.0).floor().max(1.0))
        .unwrap() as i64;
    assert_eq!(applied[0]["expiresAt"], "2099-01-01T00:00:00.000Z");
    assert_eq!(applied[0]["expiresIn"], expected);
}

#[test]
fn expires_in_zero_falls_through_to_expires_at() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "old-access",
        "refreshToken": "old-refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
    });
    let row = db_row("refresh", Value::Null);
    let mut clients = StepClients::new(
        json!([{ "result": { "accessToken": "new-access", "expiresIn": 0, "expiresAt": "2099-01-01T00:00:00Z" } }]),
        json!([]),
    );
    let (result, applied) = drive("nous", credentials, json!({}), row, &mut clients);
    let creds = result.expect("refresh succeeds");
    assert_eq!(creds["expiresAt"], "2099-01-01T00:00:00.000Z");
    assert_eq!(applied[0]["expiresAt"], "2099-01-01T00:00:00.000Z");
}

#[test]
fn refresh_failure_surfaces_the_same_message() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "access",
        "refreshToken": "refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
    });
    let row = db_row("refresh", Value::Null);
    let mut clients = StepClients::new(
        json!([{ "throw": true, "message": "offline refresh failure" }]),
        json!([]),
    );
    let (result, applied) = drive("nous", credentials, json!({}), row, &mut clients);
    assert_eq!(result.unwrap_err(), "offline refresh failure");
    assert_eq!(clients.rows.len(), 1, "the call itself is still recorded");
    assert!(applied.is_empty(), "a failed refresh writes nothing");
}

#[test]
fn github_copilot_branch_updates_specific_and_top_level() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "gh-access",
        "refreshToken": "gh-refresh",
        "expiresAt": ISO_FAR,
        "providerSpecificData": { "copilotToken": "old-copilot", "copilotTokenExpiresAt": 1 },
    });
    let row = db_row("gh-refresh", Value::Null);
    let mut clients = StepClients::new(
        json!([]),
        json!([{ "result": { "token": "new-copilot", "expiresAt": 20991231 } }]),
    );
    let (result, applied) = drive("github", credentials, json!({}), row, &mut clients);
    let creds = result.expect("call succeeds");
    // No regular refresh: the access token is far from expiry for github's default lead.
    assert_eq!(clients.rows.len(), 1);
    assert_eq!(clients.rows[0]["fn"], "refreshCopilotToken");
    assert_eq!(clients.rows[0]["args"][0], "gh-access");
    assert_eq!(
        creds["providerSpecificData"],
        json!({ "copilotToken": "new-copilot", "copilotTokenExpiresAt": 20991231 })
    );
    assert_eq!(
        creds["copilotToken"], "new-copilot",
        "the top-level field is set"
    );
    assert_eq!(
        applied[0],
        json!({ "providerSpecificData": { "copilotToken": "new-copilot", "copilotTokenExpiresAt": 20991231 } })
    );
}

#[test]
fn fresh_copilot_token_is_left_alone() {
    let credentials = json!({
        "connectionId": "c1",
        "accessToken": "gh-access",
        "refreshToken": "gh-refresh",
        "expiresAt": ISO_FAR,
        "providerSpecificData": {
            "copilotToken": "live-copilot",
            "copilotTokenExpiresAt": (NOW as i64) / 1000 + 3_600_000,
        },
    });
    let row = db_row("gh-refresh", Value::Null);
    let mut clients = StepClients::new(json!([]), json!([]));
    let (result, applied) = drive("github", credentials, json!({}), row, &mut clients);
    let creds = result.expect("call succeeds");
    assert!(
        clients.rows.is_empty(),
        "a fresh copilot token is not refreshed"
    );
    assert!(applied.is_empty());
    assert_eq!(
        creds["providerSpecificData"]["copilotToken"],
        "live-copilot"
    );
}

#[test]
fn update_provider_credentials_merges_copilot_fields() {
    let mut db = FakeDb {
        row: Value::Null,
        applied: Vec::new(),
    };
    let ok = update_provider_credentials(
        &mut db,
        &json!("c1"),
        &json!({
            "copilotToken": "t",
            "copilotTokenExpiresAt": 5,
            "existingProviderSpecificData": { "keep": 1 },
        }),
        NOW,
    );
    assert!(ok);
    assert_eq!(db.applied.len(), 1);
    assert_eq!(
        db.applied[0],
        json!({ "providerSpecificData": { "keep": 1, "copilotToken": "t", "copilotTokenExpiresAt": 5 } })
    );
}

#[test]
fn update_provider_credentials_swallows_seam_errors() {
    struct BrokenDb;
    impl Db for BrokenDb {
        fn call(&mut self, _: &str, _: &[Value]) -> Result<Value, String> {
            Err("database gone".into())
        }
    }
    let mut db = BrokenDb;
    let ok =
        update_provider_credentials(&mut db, &json!("c1"), &json!({ "accessToken": "a" }), NOW);
    assert!(
        !ok,
        "a repository failure logs and returns false, like the source"
    );
}

#[test]
fn missing_connection_id_still_refreshes_without_writing() {
    let credentials = json!({
        "accessToken": "access",
        "refreshToken": "refresh",
        "expiresAt": "2023-11-14T22:13:20.500Z",
    });
    let mut clients = StepClients::new(
        json!([{ "result": { "accessToken": "new-access" } }]),
        json!([]),
    );
    let mut db = FakeDb {
        row: Value::Null,
        applied: Vec::new(),
    };
    let result =
        check_and_refresh_token(&mut db, &mut clients, "nous", &credentials, &json!({}), NOW);
    let creds = result.expect("refresh succeeds");
    assert_eq!(creds["accessToken"], "new-access");
    assert!(db.applied.is_empty(), "no connection id, nothing persisted");
}
