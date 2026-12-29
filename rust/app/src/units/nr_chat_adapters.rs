//! The live side of the seams of `nr-chat-handler`: accounts, settings, models, token refresh,
//! key access and logging, on the front door's database.

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::time::{SystemTime, UNIX_EPOCH};

use nr_executors::error::ExecFailure;
use nr_executors::token_refresh::refresh_provider_credentials;
use serde_json::{Value, json};

use super::super::nr_console_log as console;
use super::nr_chat_live::{LiveExecHooks, ReqwestTransport};
use super::nr_chat_state::{Live, Phase, Shared, now_ms, with_db};
use super::{nr_chat_gate, nr_chat_live};

/// `console.warn` / `console.error` of src/sse/services/auth.js; account-state lines carry no
/// credentials.
struct StderrSink;
impl nr_chat_seams::LogSink for StderrSink {
    fn warn(&mut self, line: &str) {
        eprintln!("[{}] {line}", console::time());
    }
    fn error(&mut self, line: &str) {
        eprintln!("{line}");
    }
}

/// The placeholder a deferred request carries through the inert seams; it is never used.
fn deferred_credentials(provider: &str, model: &str) -> Option<Value> {
    Some(
        json!({"connectionId": "deferred", "connectionName": "deferred", "provider": provider, "model": model}),
    )
}

/// The eligibility gate at the commit point: read-only reads of the settings and the provider's
/// active connections, then `nr_chat_gate::eligible`.
pub(super) fn gate(
    db: &mut dyn nr_chat_seams::Db,
    live: &Live,
    provider: &str,
    model: &str,
) -> Result<Result<(), String>, String> {
    let settings = nr_chat_seams::get_settings(db)?;
    let connections = db.call(
        "getProviderConnections",
        &[json!({"provider": provider, "isActive": true})],
    )?;
    let connections = connections.as_array().cloned().unwrap_or_default();
    Ok(nr_chat_gate::eligible(&nr_chat_gate::GateInput {
        enabled: live.gate.enabled,
        env_proxy: live.gate.env_proxy,
        logins: live.gate.logins,
        url: &live.url,
        body: &live.body,
        settings: &settings,
        provider,
        model,
        connections: &connections,
    }))
}

pub(super) struct Auth(pub(super) Shared);
impl nr_chat_handler::seams::AuthProvider for Auth {
    fn extract_api_key(&mut self, request: &Value) -> Option<String> {
        nr_chat_seams::extract_api_key(&request["headers"])
    }
    fn is_valid_api_key(&mut self, key: &str) -> bool {
        with_db(&self.0, false, |db, _| {
            nr_chat_seams::is_valid_api_key(db, Some(key)).map(|valid| nr_jsw::truthy(&valid))
        })
    }
    /// src/sse/services/auth.js:40-180 getProviderCredentials. Selection WRITES round-robin
    /// state, so this is the commit point: the gate runs first, and a refused request never
    /// reaches the write (Node then selects and writes once).
    fn get_provider_credentials(
        &mut self,
        provider: &str,
        exclude: &BTreeSet<String>,
        model: &str,
        opts: &Value,
    ) -> Option<Value> {
        let phase = self.0.borrow().phase;
        if phase == Phase::Pending {
            let mut decision = with_db(&self.0, None, |db, live| {
                gate(db, live, provider, model).map(Some)
            });
            // auth.js:113-116. Without Node behind it, Rust answers the 404 of a provider that has
            // no account; one that needs none is still selected there and stays refused.
            let alone = self.0.borrow().gate.alone;
            if alone
                && matches!(&decision, Some(Err(reason)) if reason == nr_chat_gate::NO_CONNECTIONS)
            {
                let absent = with_db(&self.0, false, |db, _| {
                    let none = Value::Array(Vec::new());
                    nr_chat_seams::get_provider_credentials(
                        db,
                        provider,
                        Some(&none),
                        Some(model),
                        opts,
                        now_ms(),
                    )
                    .map(|selected| selected.is_null())
                });
                if absent {
                    console::warn("AUTH", &format!("No credentials for {provider}"));
                    decision = Some(Ok(()));
                }
            }
            let mut live = self.0.borrow_mut();
            match decision {
                Some(Ok(())) => {
                    // Terminal only, as the next one: the console page has the request's line.
                    std::eprintln!("[RUST-CHAT] answered by Rust: {provider}/{model}");
                    live.phase = Phase::Committed;
                    live.gate.committed.store(true, Ordering::SeqCst);
                }
                Some(Err(reason)) => {
                    std::eprintln!("[RUST-CHAT] deferred to Node: {reason}");
                    live.phase = Phase::Deferred;
                    live.deferred = Some(reason);
                }
                // A failed read already marked the request for Node.
                None => live.phase = Phase::Deferred,
            }
        }
        if self.0.borrow().phase != Phase::Committed {
            return deferred_credentials(provider, model);
        }
        let excluded = Value::Array(exclude.iter().cloned().map(Value::String).collect());
        with_db(&self.0, None, |db, _| {
            let selected = nr_chat_seams::get_provider_credentials(
                db,
                provider,
                Some(&excluded),
                Some(model),
                opts,
                now_ms(),
            )?;
            Ok((!selected.is_null()).then_some(selected))
        })
    }
    fn mark_account_unavailable(&mut self, args: Value) -> Value {
        let inert = json!({"shouldFallback": false, "cooldownMs": 0});
        if self.0.borrow().phase != Phase::Committed {
            return inert;
        }
        let arg = |index: usize| args.get(index).cloned().unwrap_or_else(nr_jsw::undefined);
        with_db(&self.0, inert, |db, _| {
            nr_chat_seams::mark_account_unavailable(
                db,
                &mut StderrSink,
                &arg(0),
                &arg(1),
                &arg(2),
                &arg(3),
                &arg(4),
                &arg(5),
                now_ms(),
            )
        })
    }
    fn clear_account_error(&mut self, args: Value) {
        if self.0.borrow().phase != Phase::Committed {
            return;
        }
        let arg = |index: usize| args.get(index).cloned().unwrap_or_else(nr_jsw::undefined);
        with_db(&self.0, (), |db, _| {
            nr_chat_seams::clear_account_error(
                db,
                &mut StderrSink,
                &arg(0),
                &arg(1),
                &arg(2),
                now_ms(),
            )
            .map(|_| ())
        });
    }
}

pub(super) struct Settings(pub(super) Shared);
impl nr_chat_handler::seams::SettingsStore for Settings {
    fn get_settings(&mut self) -> Value {
        with_db(&self.0, Value::Null, |db, _| {
            nr_chat_seams::get_settings(db)
        })
    }
}

pub(super) struct Models(pub(super) Shared);
impl nr_chat_handler::seams::ModelService for Models {
    fn get_model_info(&mut self, model: &str) -> Value {
        with_db(&self.0, Value::Null, |db, _| {
            nr_chat_seams::get_model_info(db, model)
        })
    }
    fn get_combo_models(&mut self, model: &str) -> Option<Vec<String>> {
        with_db(&self.0, None, |db, _| {
            let models = nr_chat_seams::get_combo_models(db, model)?;
            Ok(models.map(|models| {
                models
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .map(|item| {
                                item.as_str()
                                    .map_or_else(|| item.to_string(), str::to_owned)
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            }))
        })
    }
}

/// The refresh before a request (`checkAndRefreshToken`). Codex is ported; another provider's
/// login ends the request. A refresh token is single use, and Node's background refresh would spend
/// the same one: the gate admits a login only when this process owns it (`owns_logins`).
pub(in crate::units) struct LiveRefreshClients(pub(in crate::units) tokio::runtime::Handle);
impl nr_chat_seams::RefreshClients for LiveRefreshClients {
    fn refresh_provider_credentials(
        &mut self,
        provider: &str,
        credentials: &Value,
    ) -> Result<Option<Value>, String> {
        let mut transport = ReqwestTransport::new()?;
        let mut hooks = LiveExecHooks::new(self.0.clone());
        let refreshed = self.0.block_on(refresh_provider_credentials(
            provider,
            credentials,
            &mut hooks,
            &mut transport,
        ));
        match refreshed {
            Ok(value) => Ok((!value.is_null()).then_some(value)),
            Err(ExecFailure::Thrown(error)) => Err(error.to_string_js()),
            Err(ExecFailure::Unsupported(reason)) => Err(reason),
        }
    }
    fn refresh_copilot_token(&mut self, _token: &Value) -> Option<Value> {
        None
    }
}

pub(super) struct Refresh(pub(super) Shared);
impl nr_chat_handler::seams::TokenRefresh for Refresh {
    /// chat.js:316 `checkAndRefreshToken(provider, credentials)`.
    fn check_and_refresh_token(&mut self, provider: &str, credentials: Value) -> Value {
        if self.0.borrow().phase != Phase::Committed {
            return credentials;
        }
        let fallback = credentials.clone();
        with_db(&self.0, fallback, |db, live| {
            nr_chat_seams::check_and_refresh_token(
                db,
                &mut LiveRefreshClients(live.gate.handle.clone()),
                provider,
                &credentials,
                &json!({}),
                now_ms(),
            )
        })
    }
    fn update_provider_credentials(&mut self, id: &str, value: Value) {
        if self.0.borrow().phase != Phase::Committed {
            return;
        }
        with_db(&self.0, (), |db, _| {
            nr_chat_seams::update_provider_credentials(db, &json!(id), &value, now_ms());
            Ok(())
        });
    }
}

pub(super) struct Bypass;
impl nr_chat_handler::seams::Bypass for Bypass {
    fn handle_bypass_request(
        &mut self,
        body: &Value,
        model: &str,
        user_agent: &str,
        cc_filter_naming: bool,
    ) -> nr_chat_handler::seams::BypassDecision {
        let mut clock = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |duration| duration.as_millis() as f64)
        };
        match nr_chat_seams::bypass::handle_bypass_request(
            body,
            model,
            user_agent,
            cc_filter_naming,
            &mut clock,
        ) {
            Ok(None) => nr_chat_handler::seams::BypassDecision::Pass,
            Ok(Some(response)) => nr_chat_handler::seams::BypassDecision::Response(json!({
                "status": response.status,
                "headers": response.headers,
                "body": response.body,
            })),
            Err(error) => nr_chat_handler::seams::BypassDecision::Unsupported(error),
        }
    }
}

pub(super) struct KeyAccess(pub(super) Shared);
impl nr_chat_handler::seams::KeyAccess for KeyAccess {
    fn get_key_access_context(&mut self, request: &Value) -> Value {
        with_db(&self.0, Value::Null, |db, live| {
            let now = now_ms() as i64;
            live.key_access =
                nr_chat_seams::get_key_access_context(db, &request["headers"], &live.url, now)?;
            Ok(Value::Null)
        })
    }
    fn enforce_key_access(&mut self, _context: &Value, model: &str) -> Option<Value> {
        with_db(&self.0, None, |db, live| {
            let requested = Value::String(model.to_owned());
            let denied =
                nr_chat_seams::enforce_key_access(db, live.key_access.as_mut(), &requested)?;
            Ok(denied.map(|denied| {
                denied.limit_response().unwrap_or_else(|| {
                    nr_chat_handler::error_response(denied.status, &denied.message)
                })
            }))
        })
    }
}

pub(super) struct Router;
impl nr_chat_handler::seams::SmartRouter for Router {
    fn resolve_smart_choice(&mut self, _body: &Value, _models: &[String]) -> Option<String> {
        None
    }
}

pub(super) struct Logger;
impl nr_chat_handler::seams::Logger for Logger {
    fn debug(&mut self, source: &str, args: &[Value]) {
        console::debug(source, &console::with_data(args));
    }
    fn warn(&mut self, source: &str, args: &[Value]) {
        console::warn(source, &console::with_data(args));
    }
    fn info(&mut self, source: &str, args: &[Value]) {
        console::info(source, &console::with_data(args));
    }
    fn error_line(&mut self, source: &str, args: &[Value]) {
        console::error(source, &console::with_data(args));
    }
}

pub(super) struct Savers;
impl nr_chat_handler::seams::Savers for Savers {}

/// chat.js:338-359 `onCredentialsRefreshed` / `onRequestSuccess`, the same composition as the
/// proven rust/nr-chat-handler/examples/f4_handler_probe.rs:202-236.
pub(super) struct LiveCallbacks {
    pub(super) shared: Shared,
    pub(super) model: Value,
    pub(super) connection_id: Value,
    pub(super) provider_specific_data: Value,
}
impl nr_chat_core::seams::Callbacks for LiveCallbacks {
    fn on_request_success(&mut self, credentials: &Value) {
        let connection = credentials
            .get("connectionId")
            .cloned()
            .unwrap_or_else(nr_jsw::undefined);
        let model = self.model.clone();
        with_db(&self.shared, (), |db, _| {
            nr_chat_seams::clear_account_error(
                db,
                &mut StderrSink,
                &connection,
                credentials,
                &model,
                now_ms(),
            )
            .map(|_| ())
        });
    }
    fn on_credentials_refreshed(&mut self, new_credentials: &Value) {
        let mut value = new_credentials.clone();
        let specific = value
            .get("providerSpecificData")
            .cloned()
            .unwrap_or_else(|| self.provider_specific_data.clone());
        if let Some(object) = value.as_object_mut() {
            object.insert("existingProviderSpecificData".into(), specific);
            object.insert("testStatus".into(), json!("active"));
        }
        let connection = self.connection_id.clone();
        with_db(&self.shared, (), |db, _| {
            nr_chat_seams::update_provider_credentials(db, &connection, &value, now_ms());
            Ok(())
        });
    }
    fn on_disconnect(&mut self) {}
}

pub(super) struct Clock;
impl nr_chat_handler::seams::Clock for Clock {
    fn now_ms(&mut self) -> f64 {
        now_ms()
    }
    fn uuid(&mut self) -> String {
        nr_chat_live::uuid_v4()
    }
}
