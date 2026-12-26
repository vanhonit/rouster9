use nr_jsw::{props::opt, truthy};
use nr_xlate_shared::formats::detect_format_by_endpoint;
use nr_xlate_shared::services_provider::detect_format;
use serde_json::{Value, json};

pub(crate) struct GateInput<'a> {
    pub enabled: bool,
    pub env_proxy: bool,
    /// This process alone owns the account logins (`owns_logins`).
    pub logins: bool,
    pub url: &'a str,
    pub body: &'a Value,
    pub settings: &'a Value,
    pub provider: &'a str,
    pub model: &'a str,
    pub connections: &'a [Value],
}

fn property_truthy(value: &Value, key: &str) -> bool {
    truthy(&opt(value, key))
}

/// OpenAI chat, Claude messages and the Responses API, streaming or not. `/v1/responses/compact`
/// stays refused.
fn valid_endpoint(url: &str, body: &Value) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    let path = parsed.path();
    // Claude Code asks for `/v1/messages?beta=true`; the original reads the path only.
    let query = match parsed.query() {
        None => true,
        Some(query) => path == "/v1/messages" && query == "beta=true",
    };
    if !query || parsed.fragment().is_some() {
        return false;
    }
    if !["/v1/chat/completions", "/v1/messages", "/v1/responses"].contains(&path) {
        return false;
    }
    let endpoint = detect_format_by_endpoint(json!(path), body.clone());
    let format = match endpoint {
        Ok(Value::Null) => detect_format(body.clone()),
        other => other,
    };
    format == Ok(json!("openai"))
        || (path == "/v1/messages" && format == Ok(json!("claude")))
        || (path == "/v1/responses" && format == Ok(json!("openai-responses")))
}

/// Source `open-sse/handlers/chatCore.js:134-349`: the token savers run in the Rust core. "REA
/// allow" does not and never will: it takes the security rules out of the client's prompt.
fn saver_disabled(settings: &Value) -> Option<&'static str> {
    property_truthy(settings, "reaAllowEnabled").then_some("reaAllowEnabled enabled")
}

/// Source `open-sse/handlers/chatCore.js:119`: provider thinking changes the body.
fn provider_setting_truthy(settings: &Value, key: &str, provider: &str) -> bool {
    truthy(&opt(&opt(settings, key), provider))
}

/// Whether an account must leave over a proxy of its own, which is not ported: going out directly
/// would show the user's address. Takes the `providerSpecificData` as stored.
pub(crate) fn has_own_proxy(specific: &Value) -> bool {
    let pool = opt(specific, "proxyPoolId");
    (truthy(&pool) && pool != "__none__")
        || [
            "connectionProxyEnabled",
            "connectionProxyUrl",
            "connectionProxyPoolId",
            "vercelRelayUrl",
        ]
        .iter()
        .any(|name| property_truthy(specific, name))
}

/// Source `open-sse/services/provider.js:28-40`: connection transport settings are unsupported.
fn valid_connection(connection: &Value, auth_types: &[&str]) -> bool {
    let auth_type = opt(connection, "authType");
    if !auth_types.iter().any(|allowed| auth_type == *allowed)
        || property_truthy(connection, "runtimeTransport")
    {
        return false;
    }
    let specific = opt(connection, "providerSpecificData");
    let mitm_host = opt(&specific, "baseUrl")
        .as_str()
        .is_some_and(super::nr_chat_live::mitm_bypass);
    !mitm_host
        && !has_own_proxy(&specific)
        && !property_truthy(&specific, "runtimeTransport")
        && (opt(&specific, "apiType") == nr_jsw::undefined()
            || opt(&specific, "apiType") == json!("chat"))
}

/// Registry providers served with an API key: those the original runs through its shared
/// executor in the OpenAI or Claude format (ADR-056). Each one is proved request by request by
/// rust/testkit/f2-provider-sweep.mjs: run it before adding an id here.
const REGISTRY_PROVIDERS: [&str; 62] = [
    "agnes",
    "alicode",
    "alicode-intl",
    "alims-intl",
    "alitp-intl",
    "anthropic",
    "api-airforce",
    "assemblyai",
    "atria",
    "bai",
    "baidu",
    "bazaarlink",
    "blackbox",
    "bluesminds",
    "byteplus",
    "cerebras",
    "chutes",
    "cline",
    "clinepass",
    "cloudflare-ai",
    "cohere",
    "dahl",
    "deepgram",
    "deeprelay",
    "deepseek",
    "featherless",
    "fireworks",
    "gitlab",
    "glm",
    "glm-cn",
    "groq",
    "hyperbolic",
    "kilo-gateway",
    "kilocode",
    "llm7",
    "minimax",
    "minimax-cn",
    "morph",
    "nanobanana",
    "nebius",
    "nous",
    "nvidia",
    "openai",
    "opendesign-go",
    "openrouter",
    "perplexity",
    "poolside",
    "qwencloud",
    "runcrate",
    "sambanova",
    "sensenova",
    "sensenova-intl",
    "siliconflow",
    "synthetic",
    "tencent",
    "together",
    "tokenharbor",
    "tokenrouter",
    "venice",
    "vercel-ai-gateway",
    "volcengine-ark",
    "xai",
];

/// Whether an API key of this provider can be used, for the route that saves keys.
pub(crate) fn takes_api_key(provider: &str) -> bool {
    REGISTRY_PROVIDERS.contains(&provider)
}

/// Providers used with an account login, by the connection kinds each one has. Proof for Codex:
/// rust/testkit/codex-e2e-diff.mjs and codex-refresh-diff.mjs. Proof for Claude (ADR-057):
/// rust/testkit/claude-e2e-diff.mjs (23 identical, 4 accepted with a reason, cch verified) and
/// the `claude_quota_live_refresh` test. An API-key Claude connection is NOT admitted: that
/// path has no comparison yet.
const LOGIN_PROVIDERS: [(&str, &[&str]); 2] = [
    ("claude", &["oauth", "access_token"]),
    ("codex", &["oauth", "access_token"]),
];

/// A refresh token is single use: two processes that hold the same one end the login. Standalone
/// alone does not prove that no Node server uses a copy of this database, so the user says it.
pub(crate) fn owns_logins(standalone: bool, switch: Option<&str>) -> bool {
    standalone && switch == Some("1")
}

/// The refusal of a provider Rust can serve but that has no account.
pub(crate) const NO_CONNECTIONS: &str = "no active connections";

pub(crate) fn eligible(input: &GateInput<'_>) -> Result<(), String> {
    if !input.enabled {
        return Err("NR_RUST_CHAT off".into());
    }
    let registry_provider = REGISTRY_PROVIDERS.contains(&input.provider);
    if !valid_endpoint(input.url, input.body) {
        return Err("unsupported chat endpoint or format".into());
    }
    if let Some(reason) = saver_disabled(input.settings) {
        return Err(reason.into());
    }
    if provider_setting_truthy(input.settings, "providerThinking", input.provider) {
        return Err("providerThinking enabled".into());
    }
    let login = LOGIN_PROVIDERS
        .iter()
        .find(|(provider, _)| *provider == input.provider);
    if login.is_some() && !input.logins {
        return Err("account logins need standalone mode and NR_RUST_LOGINS=1".into());
    }
    if login.is_none() && !registry_provider && !input.provider.starts_with("openai-compatible-") {
        return Err("provider is not openai-compatible".into());
    }
    if input.model.contains('(') {
        return Err("model has thinking suffix".into());
    }
    if input.connections.is_empty() {
        return Err(NO_CONNECTIONS.into());
    }
    let auth_types = login.map_or(&["apikey"][..], |(_, kinds)| kinds);
    if input
        .connections
        .iter()
        .any(|connection| !valid_connection(connection, auth_types))
    {
        return Err("connection is not Rust-compatible".into());
    }
    if input.env_proxy {
        return Err("environment proxy enabled".into());
    }
    // In front of Node, only Node follows the proxy of the settings page.
    if crate::outbound::is_wanted(input.settings) && !crate::outbound::is_applied() {
        return Err("outbound proxy enabled".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> (Value, Value, Vec<Value>) {
        (
            json!({"model":"model", "messages":[{"role":"user", "content":"hi"}], "stream":false}),
            json!({}),
            vec![json!({"authType":"apikey", "providerSpecificData":{"apiType":"chat"}})],
        )
    }

    fn connections_with_base_url(base_url: &str) -> Vec<Value> {
        vec![json!({
            "authType": "apikey",
            "providerSpecificData": {"apiType": "chat", "baseUrl": base_url}
        })]
    }

    fn run(
        body: &Value,
        settings: &Value,
        provider: &str,
        model: &str,
        connections: &[Value],
        env_proxy: bool,
    ) -> Result<(), String> {
        eligible(&GateInput {
            enabled: true,
            env_proxy,
            logins: false,
            url: "http://127.0.0.1:20128/v1/chat/completions",
            body,
            settings,
            provider,
            model,
            connections,
        })
    }

    /// The same admission with an explicit request URL (the `/v1/messages` route).
    fn run_at(
        url: &str,
        body: &Value,
        settings: &Value,
        provider: &str,
        model: &str,
        connections: &[Value],
    ) -> Result<(), String> {
        eligible(&GateInput {
            enabled: true,
            env_proxy: false,
            logins: false,
            url,
            body,
            settings,
            provider,
            model,
            connections,
        })
    }

    /// `chatCore.js:79` + `provider.js:35-112` `detectFormatByEndpoint`: `/v1/messages` is the
    /// Claude-format endpoint, so a Claude body there is a valid chat request.
    /// The Rust door may run it as a TRANSLATED stream (`needsTranslation`,
    /// streamingHandler.js:38: `claude` client on an `openai` node). Red-first for F7b(d).
    #[test]
    fn claude_messages_route_is_admitted_on_a_loopback_node() {
        let (_body, settings, _plain) = base();
        let loopback = connections_with_base_url("http://127.0.0.1:20128/v1");
        let claude = json!({
            "model": "model",
            "system": "system",
            "messages": [{"role":"user","content":[{"type":"text","text":"hi"}]}],
            "max_tokens": 10,
            "stream": true
        });
        assert_eq!(
            run_at(
                "http://127.0.0.1:20128/v1/messages",
                &claude,
                &settings,
                "openai-compatible-local",
                "model",
                &loopback,
            ),
            Ok(())
        );
        // An OpenAI body on the Claude endpoint is overridden to `claude` (the endpoint wins).
        let (openai, _s, _p) = base();
        assert_eq!(
            detect_format_by_endpoint(json!("/v1/messages"), openai.clone()),
            Ok(json!("claude"))
        );
        assert_eq!(
            run_at(
                "http://127.0.0.1:20128/v1/messages",
                &claude,
                &settings,
                "openai-compatible-local",
                "model",
                &connections_with_base_url("https://api.example.invalid/v1"),
            ),
            Ok(())
        );
    }

    /// proxyFetch.js:534: a MITM-intercepted host takes Node's DNS-bypass path.
    #[test]
    fn mitm_base_url_returns_reason() {
        let (body, settings, mut connections) = base();
        connections[0]["providerSpecificData"]["baseUrl"] = json!("https://api2.cursor.sh/v1");
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".to_owned())
        );
        connections[0]["providerSpecificData"]["baseUrl"] = json!("https://api.example.test/v1");
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }

    #[test]
    fn base_input_passes() {
        let (body, settings, connections) = base();
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn disabled_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            eligible(&GateInput {
                enabled: false,
                env_proxy: false,
                logins: false,
                url: "http://x/v1/chat/completions",
                body: &body,
                settings: &settings,
                provider: "openai-compatible-local",
                model: "model",
                connections: &connections
            }),
            Err("NR_RUST_CHAT off".into())
        );
    }
    #[test]
    fn stream_absent_passes() {
        let (mut body, settings, connections) = base();
        body.as_object_mut().unwrap().remove("stream");
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn stream_true_passes() {
        let (mut body, settings, _) = base();
        body["stream"] = json!(true);
        let connections = connections_with_base_url("https://api.example.test/v1");
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn stream_null_passes() {
        let (mut body, settings, _) = base();
        body["stream"] = Value::Null;
        let connections = connections_with_base_url("https://api.example.test/v1");
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn stream_true_loopback_base_url_passes() {
        let (mut body, settings, _) = base();
        body["stream"] = json!(true);
        for base_url in [
            "http://127.0.0.1:20128/v1",
            "http://localhost:20128/v1",
            "http://[::1]:20128/v1",
        ] {
            let connections = connections_with_base_url(base_url);
            assert_eq!(
                run(
                    &body,
                    &settings,
                    "openai-compatible-local",
                    "model",
                    &connections,
                    false
                ),
                Ok(()),
                "{base_url}"
            );
        }
    }
    #[test]
    fn stream_absent_loopback_base_url_passes() {
        let (mut body, settings, _) = base();
        body.as_object_mut().unwrap().remove("stream");
        let connections = connections_with_base_url("http://127.0.0.1:20128/v1");
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn stream_true_mixed_hosts_passes() {
        let (mut body, settings, _) = base();
        body["stream"] = json!(true);
        let mut connections = connections_with_base_url("http://127.0.0.1:20128/v1");
        connections.push(json!({
            "authType": "apikey",
            "providerSpecificData": {"apiType": "chat", "baseUrl": "https://api.example.test/v1"}
        }));
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn url_query_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            eligible(&GateInput {
                enabled: true,
                env_proxy: false,
                logins: false,
                url: "http://x/v1/chat/completions?x=1",
                body: &body,
                settings: &settings,
                provider: "openai-compatible-local",
                model: "model",
                connections: &connections
            }),
            Err("unsupported chat endpoint or format".into())
        );
    }
    #[test]
    fn responses_path_passes_and_compact_is_refused() {
        let (body, settings, connections) = base();
        let run = |url: &str| run_at(url, &body, &settings, "openai", "model", &connections);
        assert_eq!(run("http://x/v1/responses"), Ok(()));
        assert_eq!(
            run("http://x/v1/responses/compact"),
            Err("unsupported chat endpoint or format".into())
        );
    }
    /// Non-streaming Claude requests remain outside F7b scope.
    #[test]
    fn claude_shaped_body_is_refused() {
        let (body, settings, connections) = base();
        let claude = json!({
            "model": "model",
            "system": "system",
            "messages": [{"role":"user", "content":[{"type":"text", "text":"hi"}]}],
            "max_tokens": 10,
            "stream": false
        });
        assert_eq!(detect_format(claude.clone()), Ok(json!("claude")));
        assert_eq!(
            run(
                &claude,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("unsupported chat endpoint or format".into())
        );
        assert!(body.get("messages").is_some());
    }

    #[test]
    fn nonstreaming_messages_endpoint_passes() {
        let (_body, settings, _connections) = base();
        let claude = json!({
            "model": "model",
            "system": "system",
            "messages": [{"role":"user", "content":[{"type":"text", "text":"hi"}]}],
            "max_tokens": 10,
            "stream": false
        });
        for (query, base_url) in [
            ("", "http://127.0.0.1:20128/v1"),
            ("?beta=true", "http://127.0.0.1:20128/v1"),
            ("", "https://api.example.invalid/v1"),
        ] {
            assert_eq!(
                run_at(
                    &format!("http://127.0.0.1:20128/v1/messages{query}"),
                    &claude,
                    &settings,
                    "openai-compatible-local",
                    "model",
                    &connections_with_base_url(base_url),
                ),
                Ok(())
            );
        }
    }

    /// settingsRepo.js:52 default: RTK on with a plain body is a no-op, so it passes.
    #[test]
    fn rtk_enabled_without_tool_results_passes() {
        let (body, mut settings, connections) = base();
        settings["rtkEnabled"] = json!(true);
        let provider = "openai-compatible-local";
        assert_eq!(
            run(&body, &settings, provider, "model", &connections, false),
            Ok(())
        );
    }

    #[test]
    fn rtk_enabled_with_tool_results_passes() {
        let (_, mut settings, connections) = base();
        settings["rtkEnabled"] = json!(true);
        let provider = "openai-compatible-local";
        let tool_message = json!({"model": "model", "stream": false, "messages": [
            {"role": "user", "content": "hi"},
            {"role": "tool", "tool_call_id": "c1", "content": "output"},
        ]});
        let tool_block = json!({"model": "model", "stream": false, "messages": [
            {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "c1", "content": "x"}]},
        ]});
        for body in [tool_message, tool_block] {
            assert_eq!(
                run(&body, &settings, provider, "model", &connections, false),
                Ok(()),
                "{body}"
            );
        }
    }
    #[test]
    fn the_token_savers_pass() {
        let (body, mut settings, connections) = base();
        for name in ["headroom", "caveman", "ponytail", "customPrompt", "pxpipe"] {
            settings[format!("{name}Enabled")] = json!(true);
        }
        let provider = "openai-compatible-local";
        assert_eq!(
            run(&body, &settings, provider, "model", &connections, false),
            Ok(())
        );
    }

    #[test]
    fn rea_allow_enabled_returns_reason() {
        let (body, mut settings, connections) = base();
        settings["reaAllowEnabled"] = json!(true);
        let provider = "openai-compatible-local";
        assert_eq!(
            run(&body, &settings, provider, "model", &connections, false),
            Err("reaAllowEnabled enabled".into())
        );
    }

    #[test]
    fn provider_thinking_for_provider_returns_reason() {
        let (body, mut settings, connections) = base();
        settings["providerThinking"] = json!({"openai-compatible-local": true});
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("providerThinking enabled".into())
        );
    }
    #[test]
    fn provider_thinking_for_other_provider_passes() {
        let (body, mut settings, connections) = base();
        settings["providerThinking"] = json!({"other": true});
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn provider_override_passes() {
        let (body, mut settings, connections) = base();
        settings["providerOverrides"] =
            json!({"openai-compatible-local": {"headers": {"X-Test": "value"}}});
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Ok(())
        );
    }
    #[test]
    fn openai_provider_passes() {
        let (body, settings, connections) = base();
        assert_eq!(
            run(&body, &settings, "openai", "model", &connections, false),
            Ok(())
        );
    }
    #[test]
    fn thinking_suffix_model_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "x(high)",
                &connections,
                false
            ),
            Err("model has thinking suffix".into())
        );
    }
    #[test]
    fn zero_connections_returns_reason() {
        let (body, settings, _) = base();
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &[],
                false
            ),
            Err("no active connections".into())
        );
    }
    #[test]
    fn oauth_connection_returns_reason() {
        let (body, settings, _connections) = base();
        let connections = vec![json!({"authType":"oauth"})];
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
    }
    #[test]
    fn connection_proxy_enabled_returns_reason() {
        let (body, settings, _connections) = base();
        let connections = vec![
            json!({"authType":"apikey", "providerSpecificData":{"connectionProxyEnabled":true}}),
        ];
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
    }
    #[test]
    fn vercel_relay_url_returns_reason() {
        let (body, settings, _connections) = base();
        let connections = vec![
            json!({"authType":"apikey", "providerSpecificData":{"vercelRelayUrl":"https://relay"}}),
        ];
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
    }
    /// The name a stored account uses; "__none__" is the choice of no pool.
    #[test]
    fn an_account_of_a_proxy_pool_never_leaves_directly() {
        for (pool, valid) in [("pool", false), ("__none__", true), ("", true)] {
            let account =
                json!({"authType": "oauth", "providerSpecificData": {"proxyPoolId": pool}});
            assert_eq!(valid_connection(&account, &["oauth"]), valid, "{pool}");
        }
    }

    #[test]
    fn connection_proxy_pool_returns_reason() {
        let (body, settings, _connections) = base();
        let connections = vec![
            json!({"authType":"apikey", "providerSpecificData":{"connectionProxyPoolId":"pool"}}),
        ];
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
    }
    #[test]
    fn responses_api_type_returns_reason() {
        let (body, settings, _connections) = base();
        let connections =
            vec![json!({"authType":"apikey", "providerSpecificData":{"apiType":"responses"}})];
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
    }
    #[test]
    fn runtime_transport_returns_reason() {
        let (body, settings, _connections) = base();
        let connections = vec![
            json!({"authType":"apikey", "runtimeTransport":{}, "providerSpecificData":{"apiType":"chat"}}),
        ];
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
    }
    #[test]
    fn glm_and_glm_cn_nonstreaming_apikey_are_admitted() {
        let (body, settings, connections) = base();
        for provider in ["glm", "glm-cn"] {
            assert_eq!(
                run(&body, &settings, provider, "glm-5", &connections, false),
                Ok(())
            );
        }
    }

    #[test]
    fn glm_oauth_proxy_and_thinking_shapes_are_refused() {
        let (body, settings, connections) = base();
        assert_eq!(
            run(
                &body,
                &settings,
                "glm",
                "glm-5",
                &[json!({"authType":"oauth"})],
                false
            ),
            Err("connection is not Rust-compatible".into())
        );
        let proxied = vec![json!({
            "authType":"apikey",
            "providerSpecificData":{"connectionProxyEnabled":true}
        })];
        assert_eq!(
            run(&body, &settings, "glm-cn", "glm-5", &proxied, false),
            Err("connection is not Rust-compatible".into())
        );
        assert_eq!(
            run(&body, &settings, "glm", "glm-5(high)", &connections, false),
            Err("model has thinking suffix".into())
        );
    }

    #[test]
    fn only_listed_providers_are_admitted() {
        let (body, settings, connections) = base();
        for provider in ["gemini", "unknown-provider"] {
            assert_eq!(
                run(&body, &settings, provider, "model", &connections, false),
                Err("provider is not openai-compatible".into())
            );
        }
        // Claude is a login provider since ADR-057: refused without the login ownership, and
        // for that reason, not as an unlisted provider.
        assert_eq!(
            run(&body, &settings, "claude", "model", &connections, false),
            Err("account logins need standalone mode and NR_RUST_LOGINS=1".into())
        );
    }

    #[test]
    fn streaming_glm_passes() {
        let (mut body, settings, _) = base();
        body["stream"] = json!(true);
        for base_url in ["https://api.example.test/v1", "http://127.0.0.1:9/v1"] {
            let connections = connections_with_base_url(base_url);
            assert_eq!(
                run(&body, &settings, "glm", "glm-5", &connections, false),
                Ok(())
            );
        }
    }

    #[test]
    fn env_proxy_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                true
            ),
            Err("environment proxy enabled".into())
        );
    }

    /// ADR-057: a Claude OAuth login is admitted like Codex's, and only as that: an API key
    /// (no comparison yet), a proxied login, or a second process holding the refresh token
    /// are all refused.
    #[test]
    fn claude_oauth_is_admitted_and_nothing_broader() {
        let (body, settings, _) = base();
        let run = |logins: bool, connection: Value| {
            eligible(&GateInput {
                enabled: true,
                env_proxy: false,
                logins,
                url: "http://x/v1/messages",
                body: &body,
                settings: &settings,
                provider: "claude",
                model: "claude-sonnet-4-5",
                connections: &[connection],
            })
        };
        for kind in ["oauth", "access_token"] {
            assert_eq!(run(true, json!({ "authType": kind })), Ok(()));
            assert!(run(false, json!({ "authType": kind })).is_err());
        }
        let refused = Err("connection is not Rust-compatible".to_owned());
        assert_eq!(run(true, json!({ "authType": "apikey" })), refused);
        let proxied = json!({ "authType": "oauth", "providerSpecificData": { "connectionProxyEnabled": true } });
        assert_eq!(run(true, proxied), refused);
        // A thinking suffix on the model stays refused for Claude as for every provider.
        let suffixed = eligible(&GateInput {
            enabled: true,
            env_proxy: false,
            logins: true,
            url: "http://x/v1/messages",
            body: &body,
            settings: &settings,
            provider: "claude",
            model: "claude-sonnet-4-5(high)",
            connections: &[json!({ "authType": "oauth" })],
        });
        assert_eq!(suffixed, Err("model has thinking suffix".into()));
    }

    #[test]
    fn codex_needs_the_only_owner_of_the_login() {
        let (body, settings, _) = base();
        let run = |logins: bool, connection: Value| {
            eligible(&GateInput {
                enabled: true,
                env_proxy: false,
                logins,
                url: "http://x/v1/chat/completions",
                body: &body,
                settings: &settings,
                provider: "codex",
                model: "gpt-6-astra",
                connections: &[connection],
            })
        };
        for kind in ["oauth", "access_token"] {
            assert_eq!(run(true, json!({"authType": kind})), Ok(()));
            assert!(run(false, json!({"authType": kind})).is_err());
        }
        let refused = Err("connection is not Rust-compatible".to_owned());
        assert_eq!(run(true, json!({"authType": "apikey"})), refused);
        let proxied =
            json!({"authType": "oauth", "providerSpecificData": {"connectionProxyEnabled": true}});
        assert_eq!(run(true, proxied), refused);
        assert!(owns_logins(true, Some("1")));
        for (standalone, switch) in [(false, Some("1")), (true, None), (true, Some("0"))] {
            assert!(!owns_logins(standalone, switch));
        }
    }
}
