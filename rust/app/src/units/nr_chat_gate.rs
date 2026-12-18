use std::net::IpAddr;

use nr_jsw::{props::opt, truthy};
use nr_xlate_shared::formats::detect_format_by_endpoint;
use nr_xlate_shared::services_provider::detect_format;
use serde_json::{Value, json};

pub(crate) struct GateInput<'a> {
    pub enabled: bool,
    pub env_proxy: bool,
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

/// Source `open-sse/handlers/chatCore.js:146-148`: absent/null/true stream.
fn non_streaming(body: &Value) -> bool {
    matches!(body.get("stream"), Some(Value::Bool(false)))
}

/// A connection whose `providerSpecificData.baseUrl` host is a loopback literal
/// (127.0.0.0/8, `::1`) or `localhost`: the local test sandbox. Live streaming is not
/// production-ready, so it is admitted only when every connection targets such a host.
fn loopback_base_url(connection: &Value) -> bool {
    opt(connection, "providerSpecificData")
        .get("baseUrl")
        .and_then(Value::as_str)
        .and_then(|raw| reqwest::Url::parse(raw).ok())
        .and_then(|url| url.host_str().map(str::to_owned))
        .is_some_and(|host| {
            let bare = host
                .strip_prefix('[')
                .and_then(|rest| rest.strip_suffix(']'))
                .unwrap_or(&host);
            bare == "localhost" || bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        })
}

/// Source `open-sse/handlers/chatCore.js:79` and `open-sse/services/provider.js:35-112`.
fn valid_endpoint(url: &str, body: &Value) -> bool {
    let Ok(parsed) = reqwest::Url::parse(url) else {
        return false;
    };
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return false;
    }
    let path = parsed.path();
    if path != "/v1/chat/completions" {
        return false;
    }
    let endpoint = detect_format_by_endpoint(json!(path), body.clone());
    let format = match endpoint {
        Ok(Value::Null) => detect_format(body.clone()),
        other => other,
    };
    format == Ok(json!("openai"))
}

/// Source `open-sse/handlers/chatCore.js:134-345`: token savers alter the request. RTK
/// (`rtkEnabled`, on by default in settingsRepo.js:52) runs in the Rust core (ADR-049) and is
/// not a reason to refuse.
fn saver_disabled(settings: &Value) -> Option<&'static str> {
    [
        ("headroomEnabled", "headroomEnabled enabled"),
        ("cavemanEnabled", "cavemanEnabled enabled"),
        ("ponytailEnabled", "ponytailEnabled enabled"),
        ("customPromptEnabled", "customPromptEnabled enabled"),
        ("reaAllowEnabled", "reaAllowEnabled enabled"),
        ("pxpipeEnabled", "pxpipeEnabled enabled"),
    ]
    .into_iter()
    .find_map(|(key, reason)| property_truthy(settings, key).then_some(reason))
}

/// Source `open-sse/handlers/chatCore.js:119`: provider thinking changes the body.
fn provider_setting_truthy(settings: &Value, key: &str, provider: &str) -> bool {
    truthy(&opt(&opt(settings, key), provider))
}

/// Source `open-sse/services/provider.js:28-40`: connection transport settings are unsupported.
fn valid_connection(connection: &Value) -> bool {
    if opt(connection, "authType") != json!("apikey")
        || property_truthy(connection, "runtimeTransport")
    {
        return false;
    }
    let specific = opt(connection, "providerSpecificData");
    let mitm_host = opt(&specific, "baseUrl")
        .as_str()
        .is_some_and(super::nr_chat_live::mitm_bypass);
    !mitm_host
        && !property_truthy(&specific, "connectionProxyEnabled")
        && !property_truthy(&specific, "runtimeTransport")
        && !property_truthy(&specific, "connectionProxyUrl")
        && !property_truthy(&specific, "vercelRelayUrl")
        && !property_truthy(&specific, "connectionProxyPoolId")
        && (opt(&specific, "apiType") == nr_jsw::undefined()
            || opt(&specific, "apiType") == json!("chat"))
}

pub(crate) fn eligible(input: &GateInput<'_>) -> Result<(), String> {
    if !input.enabled {
        return Err("NR_RUST_CHAT off".into());
    }
    // Live streaming is not production-ready: admitted only when every connection's
    // baseUrl host is loopback (`loopback_base_url`). `stream: false` is unaffected.
    if !non_streaming(input.body) && !input.connections.iter().all(loopback_base_url) {
        return Err("streaming request".into());
    }
    if !valid_endpoint(input.url, input.body) {
        return Err("unsupported chat endpoint or format".into());
    }
    if let Some(reason) = saver_disabled(input.settings) {
        return Err(reason.into());
    }
    if provider_setting_truthy(input.settings, "providerThinking", input.provider) {
        return Err("providerThinking enabled".into());
    }
    if provider_setting_truthy(input.settings, "providerOverrides", input.provider) {
        return Err("providerOverrides enabled".into());
    }
    if !input.provider.starts_with("openai-compatible-") {
        return Err("provider is not openai-compatible".into());
    }
    if input.model.contains('(') {
        return Err("model has thinking suffix".into());
    }
    if input.connections.is_empty() {
        return Err("no active connections".into());
    }
    if input
        .connections
        .iter()
        .any(|connection| !valid_connection(connection))
    {
        return Err("connection is not Rust-compatible".into());
    }
    if input.env_proxy {
        return Err("environment proxy enabled".into());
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
            url: "http://127.0.0.1:20128/v1/chat/completions",
            body,
            settings,
            provider,
            model,
            connections,
        })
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
    fn stream_absent_returns_reason() {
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
            Err("streaming request".into())
        );
    }
    #[test]
    fn stream_true_returns_reason() {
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
            Err("streaming request".into())
        );
    }
    #[test]
    fn stream_null_returns_reason() {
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
            Err("streaming request".into())
        );
    }
    /// Live streaming is admitted only against the loopback test sandbox.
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
    /// Every connection must be loopback: one public host refuses the stream.
    #[test]
    fn stream_true_mixed_hosts_returns_reason() {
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
            Err("streaming request".into())
        );
    }
    #[test]
    fn url_query_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            eligible(&GateInput {
                enabled: true,
                env_proxy: false,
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
    fn responses_path_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            eligible(&GateInput {
                enabled: true,
                env_proxy: false,
                url: "http://x/v1/responses",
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

    macro_rules! saver_test {
        ($name:ident, $key:literal, $reason:literal) => {
            #[test]
            fn $name() {
                let (body, mut settings, connections) = base();
                settings[$key] = json!(true);
                assert_eq!(
                    run(
                        &body,
                        &settings,
                        "openai-compatible-local",
                        "model",
                        &connections,
                        false
                    ),
                    Err($reason.into())
                );
            }
        };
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
    saver_test!(
        headroom_enabled_returns_reason,
        "headroomEnabled",
        "headroomEnabled enabled"
    );
    saver_test!(
        caveman_enabled_returns_reason,
        "cavemanEnabled",
        "cavemanEnabled enabled"
    );
    saver_test!(
        ponytail_enabled_returns_reason,
        "ponytailEnabled",
        "ponytailEnabled enabled"
    );
    saver_test!(
        custom_prompt_enabled_returns_reason,
        "customPromptEnabled",
        "customPromptEnabled enabled"
    );
    saver_test!(
        rea_allow_enabled_returns_reason,
        "reaAllowEnabled",
        "reaAllowEnabled enabled"
    );
    saver_test!(
        pxpipe_enabled_returns_reason,
        "pxpipeEnabled",
        "pxpipeEnabled enabled"
    );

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
    fn provider_override_returns_reason() {
        let (body, mut settings, connections) = base();
        settings["providerOverrides"] = json!({"openai-compatible-local": true});
        assert_eq!(
            run(
                &body,
                &settings,
                "openai-compatible-local",
                "model",
                &connections,
                false
            ),
            Err("providerOverrides enabled".into())
        );
    }
    #[test]
    fn openai_provider_returns_reason() {
        let (body, settings, connections) = base();
        assert_eq!(
            run(&body, &settings, "openai", "model", &connections, false),
            Err("provider is not openai-compatible".into())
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
}
