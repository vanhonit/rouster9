//! The `smart` strategy of `handleComboChat` (open-sse/services/combo.js:373-450) without the
//! asking: when a router model is needed, which order its answer gives, and which conversation
//! stays on which model. Proof: rust/testkit/combo-diff.mjs.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use nr_xlate_shared::services_systemone_router::order_models_by_choice;
use serde_json::{Value, json};

/// `STICKY_SESSION_TTL_MS` and `MAX_STICKY_SESSIONS` (systemoneRouter.js).
const TTL_MS: f64 = 2.0 * 60.0 * 60.0 * 1000.0;
const MAX_SESSIONS: usize = 5000;
const DEFAULT_THRESHOLD: f64 = 0.8;

/// Combo and conversation.
type Key = (String, String);

/// `comboSessionModelStore`: the model of a conversation and when it was last used. One table for
/// the process; the ported `get_sticky_combo_model` keeps it per thread.
static STICKY: LazyLock<Mutex<HashMap<Key, (String, f64)>>> = LazyLock::new(Mutex::default);

fn sticky() -> MutexGuard<'static, HashMap<Key, (String, f64)>> {
    STICKY.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `clearStickyComboSession(name)`.
pub(crate) fn forget_combo(name: &str) {
    sticky().retain(|(combo, _), _| combo != name);
}

/// `clearStickyComboSession()`.
pub(crate) fn forget_all() {
    sticky().clear();
}

/// `getStickyComboModel`.
fn held_model(key: &Key, models: &[String], now_ms: f64) -> Option<String> {
    let mut table = sticky();
    let (model, used) = table.get_mut(key)?;
    if now_ms - *used > TTL_MS || !models.contains(model) {
        table.remove(key);
        return None;
    }
    *used = now_ms;
    Some(model.clone())
}

/// `setStickyComboModel`, with `pruneStickyComboSessions`.
fn hold(key: &Key, model: &str, now_ms: f64) {
    let mut table = sticky();
    if table.len() >= MAX_SESSIONS {
        table.retain(|_, (_, used)| now_ms - *used <= TTL_MS);
    }
    if table.len() >= MAX_SESSIONS {
        let mut oldest: Vec<(f64, Key)> = table
            .iter()
            .map(|(key, (_, used))| (*used, key.clone()))
            .collect();
        oldest.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, key) in oldest.into_iter().take(MAX_SESSIONS / 4) {
            table.remove(&key);
        }
    }
    table.insert(key.clone(), (model.to_owned(), now_ms));
}

/// The model a conversation stays on until it fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    key: Key,
    model: String,
}

impl Held {
    /// The next request of the conversation asks the router again.
    pub(crate) fn release_if(&self, failed: &str) {
        if self.model == failed {
            sticky().remove(&self.key);
        }
    }
}

/// The order to try the members in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ordered {
    pub models: Vec<String>,
    pub held: Option<Held>,
    /// For the log.
    pub why: String,
}

/// One request to a smart combo.
#[derive(Debug, Clone, PartialEq)]
pub struct Smart {
    /// `None` when every request is routed anew, or the conversation cannot be told apart.
    key: Option<Key>,
    held: Option<String>,
    strict: bool,
    threshold: f64,
    models: Vec<String>,
}

impl Smart {
    /// `own` is `settings.comboStrategies[name]`, read as chat.js:167-184 reads it.
    pub fn new(
        name: &str,
        models: Vec<String>,
        session: Option<&str>,
        own: &Value,
        now_ms: f64,
    ) -> Self {
        let policy = own["smartPolicy"].as_str().filter(|name| !name.is_empty());
        let policy = policy.unwrap_or("smart").to_lowercase();
        let per_turn = policy == "per-turn" || own["sessionSticky"] == false;
        let threshold = match policy.as_str() {
            "smart-switch-70" => 0.7,
            "smart-switch-90" => 0.9,
            "custom" | "smart" => custom_threshold(own),
            other if other.starts_with("smart-switch") => custom_threshold(own),
            _ => DEFAULT_THRESHOLD,
        };
        let session = session.filter(|id| !per_turn && !id.is_empty());
        let key = session.map(|id| (name.to_owned(), id.to_owned()));
        let held = key
            .as_ref()
            .and_then(|key| held_model(key, &models, now_ms));
        Self {
            key,
            held,
            strict: policy == "strict",
            threshold,
            models,
        }
    }

    /// A strict conversation that has its model needs no router.
    pub fn asks_router(&self) -> bool {
        !self.strict || self.held.is_none()
    }

    /// `choice` is the router's answer (`parseSystemOneRouteAnswer`), or `null` without one.
    pub fn order(self, choice: &Value, now_ms: f64) -> Result<Ordered, String> {
        let confidence = choice["confidence"].as_f64();
        let chosen = choice["choice"].as_str();
        let chosen = chosen.filter(|name| self.models.iter().any(|model| model == name));
        let sure = confidence.is_some_and(|value| value >= self.threshold);
        // A held model is left only for a sure answer; the first choice may come without a number.
        let accepted = match &self.held {
            Some(held) => chosen.filter(|name| *name != held && sure),
            None => chosen.filter(|_| sure || confidence.is_none()),
        };
        if let Some(name) = accepted {
            let ordered = order_models_by_choice(json!(self.models), choice.clone())?;
            let models = serde_json::from_value(ordered).map_err(|error| error.to_string())?;
            if let Some(key) = &self.key {
                hold(key, name, now_ms);
            }
            let sure = confidence.map_or_else(|| "N/A".to_owned(), nr_jsw::number_to_string);
            let why = match &self.held {
                Some(held) => format!("switched from {held} to {name} (confidence: {sure})"),
                None => format!("selected {name} (confidence: {sure})"),
            };
            return Ok(Ordered {
                models,
                held: self.holding(name),
                why,
            });
        }
        if let Some(held) = self.held.clone() {
            let others = self.models.iter().filter(|model| **model != held).cloned();
            return Ok(Ordered {
                models: std::iter::once(held.clone()).chain(others).collect(),
                why: format!("stays on {held}"),
                held: self.holding(&held),
            });
        }
        let why = if chosen.is_some() {
            "not sure enough, normal order"
        } else {
            "no decision, normal order"
        };
        Ok(Ordered {
            models: self.models,
            held: None,
            why: why.to_owned(),
        })
    }

    fn holding(&self, model: &str) -> Option<Held> {
        self.key.clone().map(|key| Held {
            key,
            model: model.to_owned(),
        })
    }
}

/// A `confidenceThreshold` that is a number above zero.
fn custom_threshold(own: &Value) -> f64 {
    let value = own["confidenceThreshold"].as_f64();
    value
        .filter(|value| *value > 0.0)
        .unwrap_or(DEFAULT_THRESHOLD)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each request runs on a thread of its own, and a full table drops its oldest entries.
    #[test]
    fn conversations_are_shared_between_threads_and_bounded() {
        let models = || vec!["a/1".to_owned(), "b/2".to_owned()];
        let own = json!({"smartPolicy": "strict"});
        let choice = json!({"choice": "b/2", "confidence": 0.9, "probabilities": null});
        for turn in 0..=MAX_SESSIONS {
            let session = format!("s{turn}");
            let smart = Smart::new("bounded", models(), Some(&session), &own, turn as f64);
            assert!(smart.asks_router());
            smart.order(&choice, turn as f64).unwrap();
        }
        let asks = |session: &str| {
            let session = session.to_owned();
            let own = own.clone();
            let ask =
                move || Smart::new("bounded", models(), Some(&session), &own, 6000.0).asks_router();
            std::thread::spawn(ask).join().unwrap()
        };
        assert!(asks("s0"), "the oldest is gone");
        assert!(!asks(&format!("s{MAX_SESSIONS}")), "the newest is kept");
        forget_combo("bounded");
        assert!(asks(&format!("s{MAX_SESSIONS}")));
    }
}
