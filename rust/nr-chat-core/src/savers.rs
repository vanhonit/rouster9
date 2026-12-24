//! The token savers after the translation: `open-sse/handlers/chatCore.js:290-349`. RTK runs
//! before them, in `core`. "REA allow" of the same block is not here: it saves nothing and takes
//! the security rules out of the client's prompt, so the gate refuses a request with it.
use nr_savers::{HeadroomOptions, compress_with_headroom, compress_with_pxpipe};
use serde_json::{Value, json};

use crate::core::prop;
use crate::seams::{Hooks, Logger, PendingHandle, SaverClients, UsageStore};

/// What the savers read of a request.
pub(crate) struct SaverInput<'a> {
    pub call: &'a Value,
    /// The client's body.
    pub body: &'a Value,
    /// The client's body as it came, which names the session.
    pub received: &'a Value,
    pub session_seed: &'a str,
    pub provider: &'a str,
    pub model: &'a Value,
    pub format: &'a str,
    /// False when the client switched the savers off with its header.
    pub enabled: bool,
}

impl SaverInput<'_> {
    fn is_on(&self, name: &str) -> bool {
        nr_jsw::truthy(&prop(self.call, name))
    }

    fn word(&self, name: &str) -> &str {
        self.call
            .get(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }

    /// `chatCore.js:290-300`. Answers whether the request got shorter messages.
    pub fn headroom(
        &self,
        translated: &mut Value,
        savers: &mut dyn SaverClients,
        logger: Option<&mut (dyn Logger + '_)>,
    ) -> bool {
        if !self.enabled || !self.is_on("headroomEnabled") {
            return false;
        }
        let Some(fetch) = savers.headroom() else {
            return false;
        };
        let options = HeadroomOptions {
            enabled: true,
            url: self.word("headroomUrl").to_owned(),
            model: self.model.clone(),
            format: self.format.to_owned(),
            compress_user_messages: self.is_on("headroomCompressUserMessages"),
            timeout_ms: prop(self.call, "headroomTimeoutMs"),
        };
        let mut seen = json!({});
        let stats = compress_with_headroom(translated, &options, fetch, &mut seen);
        if let Some(logger) = logger {
            log_headroom(logger, &stats, &seen);
        }
        !stats.is_null()
    }

    /// Caveman and Ponytail, `chatCore.js:312-322`.
    pub fn styles(&self, translated: &mut Value, used: &mut Vec<String>) {
        if !self.enabled {
            return;
        }
        type Inject = fn(&mut Value, &str, &str);
        let styles: [(&str, &str, &str, Inject); 2] = [
            (
                "CAVEMAN",
                "cavemanEnabled",
                "cavemanLevel",
                nr_savers::inject_caveman,
            ),
            (
                "PONYTAIL",
                "ponytailEnabled",
                "ponytailLevel",
                nr_savers::inject_ponytail,
            ),
        ];
        for (label, switch, level, inject) in styles {
            let level = self.word(level);
            if self.is_on(switch) && !level.is_empty() {
                inject(translated, self.format, level);
                used.push(format!("{label}:{level}"));
            }
        }
    }

    /// `chatCore.js:324-336`. The client's header does not switch it off: it saves no tokens.
    pub fn custom_prompt(&self, translated: &mut Value, used: &mut Vec<String>) {
        if !self.is_on("customPromptEnabled") {
            return;
        }
        let continues = ["previous_response_id", "conversation"]
            .iter()
            .any(|key| nr_jsw::truthy(&prop(self.body, key)));
        let pairs = if continues {
            Value::Null
        } else {
            prop(self.call, "customPromptPairs")
        };
        let prompt = prop(self.call, "customPrompt");
        let input = translated.get("input").cloned();
        if !nr_savers::inject_custom_prompt(translated, self.format, &prompt, &pairs) {
            return;
        }
        let length = prompt
            .as_str()
            .map_or(0, |prompt| nr_jsw::trim(prompt).encode_utf16().count());
        let count = pairs.as_array().map_or(0, Vec::len);
        let count = if count > 0 {
            format!("+{count}pairs")
        } else {
            String::new()
        };
        used.push(format!("CUSTOMPROMPT:{length}c{count}"));
        if !count.is_empty() && input.as_ref() != translated.get("input") {
            self.keep_codex_session(translated);
        }
    }

    /// Codex names the cache after the first answer in the input. With examples in front that is
    /// the same for every conversation, so the session of the original request is named instead.
    fn keep_codex_session(&self, translated: &mut Value) {
        if self.provider != "codex" || nr_jsw::truthy(&prop(translated, "prompt_cache_key")) {
            return;
        }
        let connection = prop(self.call, "connectionId");
        let session = json!(
            nr_xlate_shared::utils_session_manager::conversation_session(
                &prop(&prop(self.call, "clientRawRequest"), "headers"),
                self.received,
                &connection,
                self.provider,
            )
            .unwrap_or_else(|| self.session_seed.to_owned())
        );
        if nr_jsw::truthy(&session)
            && session != connection
            && let Some(object) = translated.as_object_mut()
        {
            object.insert("prompt_cache_key".into(), session);
        }
    }

    /// `chatCore.js:338-349`. Answers what happened, null when PXPipe is off.
    pub fn pxpipe(
        &self,
        translated: &mut Value,
        savers: &mut dyn SaverClients,
        hooks: &mut dyn Hooks,
        used: &mut Vec<String>,
    ) -> Value {
        if !self.is_on("pxpipeEnabled") {
            return Value::Null;
        }
        let (new, summary) = compress_with_pxpipe(
            translated,
            self.format,
            self.model,
            &prop(self.call, "pxpipeMinChars"),
            &prop(self.call, "pxpipeTimeoutMs"),
            savers.pxpipe(),
            &mut || hooks.now_ms(),
        );
        if let Some(new) = new {
            *translated = new;
            used.push(format!(
                "PXPIPE:{}img",
                nr_jsw::to_string(&summary["imageCount"])
            ));
        }
        savers.on_pxpipe(self.provider, self.model, &summary);
        summary
    }
}

fn log_headroom(logger: &mut dyn Logger, stats: &Value, seen: &Value) {
    let sizes = nr_savers::format_headroom_size_log(seen);
    let Some(line) = nr_savers::format_headroom_log(stats) else {
        let reason = seen["reason"].as_str().unwrap_or("compression unavailable");
        let endpoint = seen["endpoint"].as_str();
        let endpoint = endpoint.map_or(String::new(), |endpoint| format!(" ({endpoint})"));
        return logger.warn("HEADROOM", &format!("skipped: {reason}{endpoint}"));
    };
    logger.info("HEADROOM", &format!("{line} | {sizes}"));
    if nr_savers::is_headroom_phantom_savings(stats, seen) {
        let note = "reported token delta, but messages and outbound JSON shrank <5%";
        logger.warn("HEADROOM", &format!("{note} | {sizes}"));
    }
}

/// Puts what PXPipe did into the request details the core saves.
pub(crate) struct WithPxpipe<'a> {
    pub inner: &'a mut dyn UsageStore,
    pub summary: Value,
}

impl UsageStore for WithPxpipe<'_> {
    fn track_pending(&mut self, args: Value) -> Option<PendingHandle> {
        self.inner.track_pending(args)
    }
    fn pending_finish(&mut self, id: u64, failed: bool) {
        self.inner.pending_finish(id, failed);
    }
    fn pending_touch(&mut self, id: u64) {
        self.inner.pending_touch(id);
    }
    fn append_request_log(&mut self, args: Value) {
        self.inner.append_request_log(args);
    }
    fn save_request_detail(&mut self, mut args: Value) {
        let detail = args.get_mut(0).and_then(Value::as_object_mut);
        if let Some(detail) = detail.filter(|_| !self.summary.is_null()) {
            detail.insert("pxpipe".into(), self.summary.clone());
        }
        self.inner.save_request_detail(args);
    }
    fn save_request_usage(&mut self, args: Value) {
        self.inner.save_request_usage(args);
    }
    fn save_usage_stats(&mut self, args: Value) {
        self.inner.save_usage_stats(args);
    }
    fn defer_stream_placeholder(&mut self) -> bool {
        self.inner.defer_stream_placeholder()
    }
}
