# GLOSSARY.md — domain terms and their names in Rust

Each term of the original, what it means, and the name the Rust port uses, so every unit names the same thing the same way. "To confirm" marks a meaning not yet verified against the code; fix it when its unit is ported.

Source files are under the repository root. Crate names are the planned ones (`nr-<area>`).

| Term | Meaning | Name in Rust |
|---|---|---|
| Provider | A registry entry: id, alias, category, auth type, transport (base URL + format) and model list (`open-sse/providers/registry/<id>.js`) | `nr_providers::Provider` |
| Alias | Short lookup key of a provider in the model list (`alias`, `aliases`) | `nr_providers::Alias` |
| Model list | Alias-to-models matrix (`open-sse/config/providerModels.js`) | `nr_providers::PROVIDER_MODELS` |
| Format | Wire format of a request or response: `openai`, `claude`, `gemini`, `openai-responses`, `kiro`, `cursor`, `commandcode`, `antigravity`, `vertex`, `ollama` (`open-sse/translator/schema/`) | `nr_translator::Format` |
| Source format | The format the client speaks; detected from the request | `Format` (source role) |
| Translator | Converter between two formats, request side and response side (`open-sse/translator/request|response/<from>-to-<to>.js`) | `RequestTranslator`, `ResponseTranslator` |
| OpenAI bridge | Route through OpenAI as the intermediate format when no direct route exists | `via_openai` path in the translator table |
| Direct route | Translator registered on an exact `source:target` pair; skips the bridge | `Direct` entry in the translator table |
| Connection | A stored credential for a provider: row of `providerConnections` (provider, authType, name, email, priority, isActive, `data` JSON) | `nr_db::repos::Connection` |
| providerSpecificData | Connection fields such as `apiKey`, `baseUrl` (`connection.data`) | `ConnectionData` |
| runtimeTransport | Per-connection transport override (custom base URL) | `RuntimeTransport` |
| Executor | The per-provider upstream caller (`open-sse/executors/<name>.js`; `default.js` for OpenAI-compatible upstreams) | `nr_executors::Executor` trait, `DefaultExecutor` |
| Strategy | Selection policy for connections or combo members: `fallback`, sticky round-robin and others (`providerStrategies`, `comboStrategies`, `stickyRoundRobinLimit`) | `Strategy` enum (members to confirm in Wave F) |
| Account fallback | On failure, try the next active connection of the same provider (`open-sse/services/accountFallback.js`) | `nr_gateway::account_fallback` |
| Combo | A named ordered list of models used as one target (`combos` table, `models` JSON) | `nr_db::repos::Combo` |
| Empty failover | A 200 stream that never produced usable content falls through to the next candidate (`open-sse/services/emptyFailover.js`) | `empty_failover` |
| Capacity adapter | Global fallback model pools per input modality: vision, pdf, audioInput, videoInput (`open-sse/services/capacityAdapter.js`) | `CapacityAdapter` |
| Thinking store | Signed Claude thinking blocks kept in memory, keyed by tool_use ids, TTL and size bounded, never persisted (`claudeThinkingStore.js`) | `ThinkingStore` |
| Thought signature store | Same idea for Antigravity/Gemini signatures, bound to model family (`thoughtSignatureStore.js`) | `ThoughtSignatureStore` |
| RTK | Request token killer: compresses `tool_result` content before translation; fail-open (`open-sse/rtk/`) | `nr_rtk` |
| Headroom | External compress proxy the RTK can call (`HEADROOM_URL`) | `nr_rtk::headroom` |
| API key | Gateway key in `apiKeys` (`sk_9router…`, bound to a machine id, optional access list) | `nr_db::repos::ApiKey` |
| Proxy pool | An outbound proxy entry (`proxyPools`: isActive, testStatus, data) | `ProxyPool` |
| Provider node | A row of `providerNodes` (type, name, data). To confirm | `ProviderNode` |
| Usage history / daily | Per-request usage records and daily aggregates (`usageHistory`, `usageDaily`) | `UsageRecord`, `UsageDaily` |
| Request details | Stored request/response details with a header sanitizer (`requestDetails`) | `RequestDetail` |
| Pricing | Cost per model used for usage totals (`pricingRepo`) | `Price` |
| Disabled models | Models the user switched off (`disabledModelsDb.js`) | `DisabledModels` |
| KV | Scope/key/value store (`kv` table) | `nr_db::repos::kv` |
| Settings | Single-row JSON settings document (`settings.data`) | `Settings` |
| Schema version | `SCHEMA_VERSION` in `src/lib/db/schema.js`; a rise triggers a backup before schema changes | `SCHEMA_VERSION` |
| Data dir | `DATA_DIR` or `~/.9router`; holds the database, `jwt-secret`, `machine-id`, `runtime/`, `mitm/` | `nr_core::data_dir()` |
| Machine id | Salted hardware identifier (`MACHINE_ID_SALT`, `open-sse/shared/machineId.js`) | `nr_core::machine_id()` |
| Client IP stamp | `x-9r-real-ip` set from the TCP peer (or a loopback proxy's forwarding header), with `x-9r-peer-token` and `x-9r-via-proxy` (`custom-server.js:52-75`) | `ClientIp` layer in `rust/app` |
| Dashboard guard | Auth check in front of `/dashboard` and API routes (`src/dashboardGuard.js`, `src/proxy.js`) | `nr_auth::dashboard_guard` |
| Token refresh | Proactive and on-401 OAuth refresh (`open-sse/services/tokenRefresh*`, `backgroundTokenRefresh.js`) | `nr_oauth::token_refresh` |
| Quota auto ping | Scheduled quota fetchers for Claude and Codex connections | `quota_auto_ping` |
| Model catalog | Downloaded `model-catalog.json` behind the model pickers (`src/lib/modelCatalog/`) | `ModelCatalog` |
| MITM | Local intercepting proxy for CLI tools: alias rewriting, `/etc/hosts` DNS entries, trust-store install (`src/mitm/`) | `nr_mitm` (feature) |
| Tunnel | Public URL through cloudflared quick tunnel or Tailscale funnel (`src/lib/tunnel/`) | `nr_tunnel` |
| pxpipe | "Token Saver" pipeline loaded as a library from an npm package installed into the data dir | external process (ADR-005) |
| Browser pool | Chromium/Obscura sessions for web-cookie providers (`browserPool.js`) | deferred (ADR-006) |
| Obscura | Lightweight Rust headless browser speaking CDP, used instead of Chromium | deferred (ADR-006) |
| Web login | Captures cookies for web-cookie providers ("Login via Browser") | deferred (ADR-006) |
| TLS client | Client that replays a captured browser handshake through wreq-js (`claudeTlsClient.js`, `grokTlsClient.js`, `opencodeTlsClient.js`) | `Transport` impl behind `tls-impersonate` |
| Cloud sync | Optional sync with a cloud worker (`cloudEnabled`) | client only (worker not in repo) |
| SSO | Dashboard login through OIDC or SAML (`authMode`, `ssoType`) | `nr_auth::oidc`, `nr_auth::saml` (feature) |
