//! `open-sse/utils/sessionManager.js:15-66,75`: the module-level `runtimeSessionStore` and
//! `deriveSessionId`, driven through the injected `Hooks` so the fake clock and the seeded
//! uuid stream of a harness advance exactly as the original's `Date.now()` / `crypto.randomUUID()`.
use crate::seams::Hooks;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

fn store() -> &'static Mutex<HashMap<String, String>> {
    static STORE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// `generateBinaryStyleId` (sessionManager.js:75): `crypto.randomUUID() + Date.now().toString()`
/// — the crypto shim draws 16 seeded values for the uuid, then one clock read.
fn generate_binary_style_id(hooks: &mut dyn Hooks) -> String {
    let uuid = hooks.uuid();
    let now = hooks.now_ms();
    format!("{uuid}{}", now as i64)
}

fn key_of(connection_id: &Value) -> Option<String> {
    nr_jsw::truthy(connection_id).then(|| connection_id.as_str().unwrap_or_default().to_owned())
}

/// `deriveSessionId` (sessionManager.js:45-66): a falsy connectionId generates without storing
/// (:46-48); an existing entry updates `lastUsed` (:52, one clock read) and answers the stored
/// id; otherwise it generates (:75) and stores it with `lastUsed: Date.now()` (:64, one more
/// read). `lastUsed` itself is not observable, so only its clock reads are mirrored.
pub fn derive_session_id(connection_id: &Value, hooks: &mut dyn Hooks) -> String {
    let Some(key) = key_of(connection_id) else {
        return generate_binary_style_id(hooks);
    };
    let mut store = store().lock().expect("session store");
    if let Some(existing) = store.get(&key) {
        let _existing_last_used = hooks.now_ms(); // sessionManager.js:52
        return existing.clone();
    }
    let id = generate_binary_style_id(hooks); // sessionManager.js:47 -> :75
    let _store_last_used = hooks.now_ms(); // sessionManager.js:64
    store.insert(key, id.clone());
    id
}

/// `captureSessionId` (sessionManager.js:245-248) as `translator/index.js:95-99` calls it: the
/// same lookup once the entry exists — one `lastUsed` read (:52) and the stored id. A connection
/// without a stored entry generates without storing, as `deriveSessionId` does.
pub fn capture_session_id(connection_id: &Value, hooks: &mut dyn Hooks) -> String {
    let Some(key) = key_of(connection_id) else {
        return generate_binary_style_id(hooks);
    };
    let mut store = store().lock().expect("session store");
    if let Some(existing) = store.get(&key) {
        let _existing_last_used = hooks.now_ms(); // sessionManager.js:52
        return existing.clone();
    }
    let id = generate_binary_style_id(hooks);
    let _store_last_used = hooks.now_ms(); // sessionManager.js:64
    store.insert(key, id.clone());
    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorders::HooksState;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    fn hooks() -> HooksState {
        HooksState {
            now: 1000.0,
            rng: 1,
            next_timer: 1,
            trace: crate::recorders::Trace(Arc::new(Mutex::new(Vec::new()))),
        }
    }

    #[test]
    fn first_sight_generates_and_stores_then_capture_reuses_with_one_read() {
        let mut hooks = hooks();
        let connection = json!("f4-connection");
        let before = hooks.now;
        let id = derive_session_id(&connection, &mut hooks);
        // generate read + store lastUsed read
        assert_eq!(hooks.now, before + 2.0);
        assert!(
            id.ends_with("1001"),
            "the id carries the generate read: {id}"
        );
        let before = hooks.now;
        let captured = capture_session_id(&connection, &mut hooks);
        assert_eq!(captured, id);
        assert_eq!(hooks.now, before + 1.0, "the capture reads lastUsed once");
        let before = hooks.now;
        let again = derive_session_id(&connection, &mut hooks);
        assert_eq!(again, id);
        assert_eq!(
            hooks.now,
            before + 1.0,
            "an existing entry reads lastUsed once"
        );
    }

    #[test]
    fn a_falsy_connection_id_generates_without_storing() {
        let mut hooks = hooks();
        let first = derive_session_id(&Value::Null, &mut hooks);
        let second = capture_session_id(&Value::Null, &mut hooks);
        assert_ne!(first, second, "nothing is stored for a falsy connectionId");
    }
}
