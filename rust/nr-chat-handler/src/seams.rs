use serde_json::Value;
use std::collections::BTreeSet;

/// `src/sse/services/auth.js:384-397`.
pub trait AuthProvider {
    fn extract_api_key(&mut self, request: &Value) -> Option<String>;
    fn is_valid_api_key(&mut self, key: &str) -> bool;
    fn get_provider_credentials(
        &mut self,
        provider: &str,
        exclude: &BTreeSet<String>,
        model: &str,
        opts: &Value,
    ) -> Option<Value>;
    fn mark_account_unavailable(&mut self, args: Value) -> Value;
    fn clear_account_error(&mut self, args: Value);
}
/// `src/lib/localDb.js:getSettings`.
pub trait SettingsStore {
    fn get_settings(&mut self) -> Value;
}
/// `src/sse/services/model.js`.
pub trait ModelService {
    fn get_model_info(&mut self, model: &str) -> Value;
    fn get_combo_models(&mut self, model: &str) -> Option<Vec<String>>;
}
/// `src/sse/services/tokenRefresh.js`.
pub trait TokenRefresh {
    fn check_and_refresh_token(&mut self, provider: &str, credentials: Value) -> Value;
    fn update_provider_credentials(&mut self, id: &str, value: Value);
}
/// `src/sse/services/keyAccess.js`.
pub trait KeyAccess {
    fn get_key_access_context(&mut self, request: &Value) -> Value;
    fn enforce_key_access(&mut self, context: &Value, model: &str) -> Option<Value>;
}
/// `open-sse/utils/bypassHandler.js:handleBypassRequest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BypassDecision {
    Pass,
    Response(Value),
    Unsupported(String),
}
pub trait Bypass {
    fn handle_bypass_request(
        &mut self,
        body: &Value,
        model: &str,
        user_agent: &str,
        cc_filter_naming: bool,
    ) -> BypassDecision;
}
/// `src/sse/services/systemoneRouter.js`.
pub trait SmartRouter {
    fn resolve_smart_choice(&mut self, body: &Value, models: &[String]) -> Option<String>;
}
/// `src/sse/utils/logger.js`.
pub trait Logger {
    fn debug(&mut self, source: &str, args: &[Value]);
    fn warn(&mut self, source: &str, args: &[Value]);
    fn info(&mut self, source: &str, args: &[Value]);
    fn error_line(&mut self, source: &str, args: &[Value]);
}
/// `src/lib/pxpipe` and `src/lib/headroom`.
pub trait Savers {
    fn pxpipe(&mut self) -> Value {
        Value::Null
    }
    fn headroom(&mut self) -> Value {
        Value::Null
    }
    fn disabled(&self) -> bool {
        true
    }
}
/// `open-sse/handlers/chatCore.js`.
pub trait ChatCore {
    fn handle_chat_core(&mut self, args: Value) -> Value;
}
/// `src/sse/handlers/chat.js:62`: shared clock and UUID seam for session identity.
pub trait Clock {
    fn now_ms(&mut self) -> f64;
    fn uuid(&mut self) -> String;
}

pub struct HandlerSeams<'a> {
    pub auth: &'a mut dyn AuthProvider,
    pub settings: &'a mut dyn SettingsStore,
    pub models: &'a mut dyn ModelService,
    pub refresh: &'a mut dyn TokenRefresh,
    pub key_access: &'a mut dyn KeyAccess,
    pub bypass: &'a mut dyn Bypass,
    pub router: &'a mut dyn SmartRouter,
    pub logger: &'a mut dyn Logger,
    pub savers: &'a mut dyn Savers,
    pub chat_core: &'a mut dyn ChatCore,
    pub clock: &'a mut dyn Clock,
}
