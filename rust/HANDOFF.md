# HANDOFF — Rust port of 9router

Written 2026-12-10 at the Phase 0 checkpoint, updated 2026-12-11 after units A3a and A3b. A new session
starts here, then reads `MAP.md`, `DECISIONS.md`, `RULES.md` and `GLOSSARY.md`, and loads the
`rust-anything` skill (and `9router-rust-port` for the database layer).

## Where the port stands

- **2026-12-28, new models without a release (not in the original).** After the daily models.dev sync,
  `nr_catalog::sync::thinking` keeps the efforts of models no table lists, and `nr_model_discovery.rs` asks each
  active account for its models and saves later arrivals as custom models. The first list is only remembered
  (`model-discovery.json` in the data folder). Skipped: OpenRouter, and providers without a list address.
  The Claude and Codex requests of the server itself have not run against real accounts yet.

- **2026-12-29, one `js.rs` and a split chat file, uncommitted.** ADR-065: the 114 copies of the generated `js.rs`
  re-export `rust/nr-bridge-js`. `units/nr_chat_handler.rs` keeps the request entry; its parts are `nr_chat_state`,
  `nr_chat_adapters`, `nr_chat_core_call`, `nr_chat_run` and `nr_chat_pump`, its tests `nr_chat_tests*.rs`. A pure
  move: the token comparison with the old file shows only the test module wrapper. Proof: chat tests 106/106, shared
  crate 342 tests, gates before and after compared per crate. Older entries that name `nr_chat_handler.rs` may mean a part.
  Open, found on the way and older than this change: 42 crates failed only `recording` before it (stale since v0.6.5,
  record them again), and new held-out draws differ in `nr-services-account-fallback` (`applyErrorState` spreads an emoji
  by character, not by UTF-16 unit; seed 861906866) and `nr-utils-claude-cloaking` (`selectClaudeBeta`; seed 19391544).
  Both seeds fail with the old `js.rs` too.

- **2026-12-28, model data of v0.6.5 taken into Node and Rust, without its features.** Capabilities, prices,
  thinking levels and 43 provider lists (Opus 5.6, Sonnet 5.6, GPT-6.x, GLM-5.4, Muse Ember). Left out: saved
  thinking, live CodeBuddy catalog, Antigravity PKCE login, OpenRouter quota, capacity-adapter history trimming.
  Proof: `d1-capabilities-diff.mjs` 39,077 equal, `model-rules-diff.mjs` 97,740/97,740 (new), F3 61/61,
  F4 16/16, F2 38/39 (`gemini-apikey` was refused on purpose before too). Gemini `nonStreamingHopTokens` and
  the GitHub `gpt-6` rule are in Node only: Rust serves neither provider. The bridged crates' recordings that name
  the changed files are stale and were not recorded again.

- Standard Claude OAuth refresh library implemented, uncommitted. Shares the existing per-provider/token single-flight and recent-result cache with Codex. Offline differential `codex-refresh-diff.mjs` 41/41 (11 Claude, 30 Codex), executor tests 38/38 and clippy clean. Claude chat remains gated off; browser authorization and live subscription compatibility are not verified. No client impersonation changes or real-account calls in this slice.

- **2026-12-22, combos and image requests are open, uncommitted.** `nr-chat-handler/src/combo.rs` is
  `handleComboChat` as a state machine (`fallback`, `round-robin`); `app/src/units/nr_chat_combo.rs` sends the
  members, peeks the streams and waits. Every member passes the gate BEFORE the first request: one that
  Rust cannot serve sends the whole combo to Node (standalone: 501). `smart` and `fusion` came later: `smart.rs`, `fusion.rs`, proof `combo-http-diff.mjs`. The
  rotation is one table for the process; the ported `get_rotated_models` keeps it per thread, so do not
  call that one from the server. The capacity adapter runs through the same loop, but its default model
  is an `oc/` one, which the gate refuses. Proof: `combo-diff.mjs` 176/176, 4 app tests over HTTP, F3 37/37 (3 new image
  scenarios). NOT covered: an app test of the capacity adapter; image requests over a real connection.
  `GET/OPTIONS /v1/models` is OPEN: `app/src/units/nr_models.rs` over `nr-catalog/src/connection.rs`
  (combos, compatible providers and OpenCode fetched live, key filter). Proof:
  `d1-connection-models.mjs` 17/17 byte cases plus 2 app tests over fake upstreams. The other live
  catalogs (minimax, kiro, qoder, kimchi, github, cline, clinepass, grok-cli, cursor, zed,
  commandcode) and azure are not ported: hybrid defers to Node, standalone shows their static models
  (azure: 501). User-declared and synced capabilities (`setCustomCapsSource`, `setCatalogSource`) are
  not read. `/v1/models/{kind}` is not ported.
- **2026-12-23, fixed dashboard password (standalone, uncommitted).** Standalone starts without `INITIAL_PASSWORD`; the
  password is then `123456` and a remote login is refused until the user sets one. `INITIAL_PASSWORD=123456` stays
  refused: it would switch that check off. `start-test.sh` keeps the other secrets in `<data>/secrets.env`.
- **2026-12-23, backup, outbound proxy, tunnel status (standalone, uncommitted).** `nr_settings.rs`, `outbound.rs`.
  Every client that leaves this machine must be built with `outbound::through` (chat, refresh, tests and quota through
  `ReqwestTransport`; `nr_models`, `nr_oauth`, `nr_edge`); it never falls back to a direct request, unlike the
  original. HTTP proxies only: no SOCKS, no per-account proxy, no pools. Import needs the password, refuses what is no
  backup and keeps `before-import.json`. `page_gap`: unported `/api/*` routes answer `error` as TEXT, because the pages
  render it and React fails on an object. Tunnel status is always off. Proof: `proxy-check.mjs`, `dashboard-diff.mjs`.
- **2026-12-23, combos without Node (standalone, uncommitted).** `nr_chat_combo::admit` leaves out members Rust
  cannot serve and refuses only when none is left; hybrid mode still hands the whole combo to Node. Decision: the
  Claude subscription login (`cc/`) is NOT ported, because it needs requests disguised as Claude Code. Claude
  models are served with an Anthropic API key (`anthropic/<model>`).
- **2026-12-23, password change and setup of Claude Code, Codex and Hermes (standalone, uncommitted).**
  `nr_cli_tools.rs`, `nr_hermes_yaml.rs`, `new_password` in `nr_dashboard.rs`. These routes edit files in the
  user's home: test them only with a made-up HOME, as `cli-tools-diff.mjs` does. On purpose different: a config
  that cannot be read is refused (409), not replaced; edits are atomic and keep permissions and links; Codex' TOML
  keeps its comments (`toml_edit`); Reset leaves the user's own key in Codex' `auth.json`; quotes and line breaks in
  a value are refused. NOT ported: the other 16 tools (null in `all-statuses`), and combo presets (501 with the
  reason: they only name Claude and Cursor accounts, which Rust cannot serve).
- **2026-12-23, account tests, live model lists, custom providers and models (standalone, uncommitted).**
  `nr_probe.rs`. What each built-in provider is asked and how its status is judged comes from
  `provider_probes.json`, recorded from the original by `provider-probes.mjs` (undici is replaced, sockets are
  refused; run it after a registry sync or a change of REGISTRY_PROVIDERS). A login is renewed only through
  `nr_quota::renewed`. Proof: `dashboard-diff.mjs`, `live-usage-check.mjs`, `testing_a_login_renews_it_once`.
  On purpose different: a provider the original cannot test is not marked as broken. Refused with 501: custom
  providers that are Anthropic compatible, embedding or Responses; tests of non-chat models; live lists of
  cline, clinepass, minimax and nous. NOT ported: the `cause` texts of a failed connection.
- **2026-12-23, `GET/PUT /api/models` (standalone, uncommitted).** In `nr_dashboard.rs`, from the Rust catalog plus
  `ui_model_groups.json` (order and speech groups, written by `quota-cases.mjs`: run it after a registry sync).
  `dashboard-diff.mjs` 131/131. Same gap as `/v1/models`: saved capability overrides of synced catalogs are not read.
- **2026-12-23, live usage and quota (standalone, uncommitted).** `nr_usage_stream.rs` (`/api/usage/stream`, fed by
  `usage_repo::on_stats_event`; ends on shutdown), `nr_quota.rs` (`/api/usage/{id}`: Codex login, GLM and DeepSeek
  keys; other providers answer a message) and `/api/usage/providers`. A quota read renews a login only through
  `check_and_refresh_token`, tested together with a chat. Proof: `live-usage-check.mjs`, `quota-cases.mjs --check`
  (63 cases) plus the unit test on its cases, `dashboard-diff.mjs`. NOT ported: releasing a 429 lock when the quota is back,
  Codex reset credits, per-connection quota over a proxy (refused). Harness lesson: replacing
  `globalThis.fetch` does not stop `proxyAwareFetch`; use the relay option and the socket block of quota-cases.
- **2026-12-23, dashboard pages without Node, first part (standalone, uncommitted).** No UI file changed.
  `tools/export-dashboard.mjs` collects a finished `next build` (194 pages, 3 templates for changing ids);
  `app/src/dashboard.rs` serves it when `NROUTER_DASHBOARD_DIR` is set, behind the same login. `nr_dashboard.rs`:
  settings, one provider, model aliases/custom/disabled/availability, pricing, proxy pools (read), usage.
  Settings outside `SETTINGS` answer 501 instead of being stored. Proof: `dashboard-diff.mjs` 122/122.
  `testkit/dashboard-pages.mjs` loads every page and each file it names with browser-encoded addresses: run it
  after each export (the first trial missed `%5Bid%5D` file names, so all pages with a changing id crashed).
  NOT checked in a browser. The exported pages come from the Dec 10 build, older than the source: run
  `tools/build-dashboard.sh` (untested; heavy.sh refused at memory level 47). Next: `usage/stream`,
  `usage/providers`, `usage/{id}` (quota), `/api/models`, `providers/{id}/test` and `/models`,
  adding custom models and nodes, password change.
- **2026-12-23, provider API keys can be added without Node (standalone, uncommitted).** `nr_manage.rs` serves
  `GET/POST /api/providers` and `DELETE /api/providers/{id}` for the providers of the chat gate only
  (`takes_api_key`). Refused, unlike Node: proxies, proxy pools and `providerSpecificData` (custom address).
  Answers never hold a credential. Proof: `manage-diff.mjs` 206/206, saved rows included. Tool:
  `manage.sh providers add glm`. Not ported: `PUT /api/providers/{id}` and `/api/providers/validate`.
- **2026-12-23, coding agents checked with their real CLIs (standalone, uncommitted).** Codex CLI 0.180.0 on
  `/v1/responses`: a tool-using task over the real Codex account, OK. Claude Code 2.1.357 on `/v1/messages`: was
  refused because it asks for `?beta=true`; the gate now admits exactly that query. Fixed build: a tool-using
  task OK over a FAKE OpenAI-compatible upstream; then OK over the real Codex account (3 calls, read and write tools). New:
  `/v1/messages/count_tokens` (`units/nr_count_tokens.rs`), standalone only; `manage-diff.mjs` is now 170/170.
  Decision: the Claude plan login (sign-in and chat disguise) is not ported; `cc/` members stay refused.
- **2026-12-23, first proof with a REAL Codex account (standalone, port 20441, uncommitted).** Browser sign-in,
  streaming chat, a combo, usage rows and a token refresh all worked. Refresh: `expiresAt` set to the past in the
  trial database, then two chats at once: both 200, access and refresh token replaced, a third chat kept them.
  Hermes (profile `rusttest`, provider `rust9router`) finished two tool-using turns, 10 of 10 calls 200.
  Not proved live: combo failover to the second model, long chats, images. Claude login chat stays closed.
  Start: `bash rust/tools/start-test.sh`; the data folder is `~/9router-rust-test`.
- **2026-12-23, API keys and combos can be managed without Node, and key limits are ENFORCED, uncommitted.**
  Correction: "per-key limits and expiry" of the 2026-12-19 re-sync covered storage only. Until today a Rust
  chat ignored a key's spending limit, in hybrid mode too. `nr-chat-seams` (`check_key_limits`) over
  `nr-db/src/repos/key_limits.rs` now answers 401 `key_expired` / 429 `quota_exceeded` like the original.
  `app/src/units/nr_manage.rs` serves `/api/keys` and `/api/combos` (with `[id]`), standalone only; key
  generation is `nr-auth/src/api_key.rs`. Proof: `manage-diff.mjs` 162/162 (original route handlers against the
  real binary over HTTP, 13 limit cases on two chat endpoints). `f4b-seams-diff.mjs` NOT re-run since the change
  (memory guard, level 48 of 50). Tool: `bash rust/tools/manage.sh`.
  Stricter than Node: names must be strings, combo models a list of strings; `expiresAt` takes `YYYY-MM-DD` or
  ISO with a zone only. `/api/settings` is not ported, so a combo's strategy cannot be changed yet.
- **2026-12-23, the Codex browser sign-in is OPEN in standalone mode with `NR_RUST_LOGINS=1`, uncommitted.**
  `app/src/units/nr_oauth.rs` (routes, callback server on port 1455) over `nr-auth/src/{oauth,codex_login}.rs`.
  Client id and links come from `PROVIDER_OAUTH`, so sign-in and refresh use the same client: keep it so for
  every provider. Proof: `codex-signin-diff.mjs` 26/26 and 3 app tests over a fake login server; no real
  account was used. Start it with `bash rust/tools/connect-codex.sh <port>` (Rust has no dashboard pages).
  Differences from Node: `authorize` opens the callback server itself and the PKCE verifier is never sent to
  the page; an answer without an access token is refused. The other providers' sign-ins are not ported.

- **2026-12-22, `/v1/responses` is open (the Codex CLI's endpoint), uncommitted.** For Codex and for the
  API-key providers, streaming and JSON. Proof: `codex-e2e-diff.mjs` 66/66 (28 new Responses cases, CLI
  headers and tools included), F3 34/34 (6 new: a Responses client on ordinary providers), an app test over
  HTTP. The live pump now picks the stream mode with `translates_stream` and ends a stalled Responses
  stream with `response.failed`. Still refused: `/v1/responses/compact`. Not routed in Rust: the
  aliases `/codex/*`, `/responses`, `/v1/v1/*`, and `OPTIONS` for messages and responses.
  Two bugs of the ORIGINAL: (1) `chatCore.js:230` passes `customToolNames` as an array, so a JSON answer
  with tool calls to a Responses client that declared a custom tool throws (reproduced); (2) the compact flag
  stays on the shared executor and sends the NEXT Codex request to `/compact` (not reproduced; the
  harness resets the flag per case).
  Scope left before Node can stop, by count: 176 API route files and 28 pages in Node; Rust answers 10
  paths. Next: Claude login, `/v1/models`, combos and images, then the management API.

- **2026-12-22, Codex is open in standalone mode with `NR_RUST_LOGINS=1`, uncommitted.** Without both, the
  gate refuses it (hybrid: Node answers; standalone: 501). The switch exists because standalone cannot see
  whether a Node server uses a COPY of the database: the same single-use refresh token in two processes
  ends the login. Proof: `rust/testkit/codex-e2e-diff.mjs` 38/38 (chat core, real Codex executor, real
  refresh, both client formats, stream and JSON, refusals, usage limit), and two app tests over HTTP
  against a fake OpenAI (one refresh for two simultaneous requests, the new login saved, refresh after a
  401). Fixed on the way: usage rows of the live paths did not go through `canonicalize_usage`, so a
  Claude client's cached tokens were missing from the saved input count. NOT done: a run with a real
  account; background refresh; images, combos and
  thinking suffixes are still refused.

- **2026-12-22, Codex token refresh ported (`rust/nr-executors/src/token_refresh.rs`), uncommitted.** Proof: `rust/testkit/codex-refresh-diff.mjs` 30/30 against the original over a
  scripted login server (run it with `--import ./rust/testkit/f2-loader-register.mjs`). `LiveExecutor`
  now builds a `CodexExecutor` for `codex`, and both refresh paths (before a request, after a 401/403) use
  the module. **Open the gate for a login in standalone mode only**: Node's
  `backgroundTokenRefresh.js` runs every 5 minutes, the guards are per process, and a refresh token spent
  twice revokes the login. Standalone has no background refresh yet: a token is refreshed on request.
  Fixed on the way in `nr-chat-core`: no wait between refresh attempts; a refused login was merged into the
  credentials and the request sent again; `parse_error` was never called, so every live provider answered
  another error text than Node and a Codex usage limit lost its reset time. `f3-exec-diff.mjs` compared the
  previous run's file when the Rust probe did not build; it now stops.

- **2026-12-22, `codex.js` ported as a library (`rust/nr-executors/src/codex/`), NOT wired live, uncommitted.**
  Lead-verified: F2 35/37 with 12 new Codex scenarios (the two reds are the unported Claude login and
  Gemini long decode), provider sweep 63/63, F3 28/28, app 149/149, executors 38/38, clippy clean. The gate
  still refuses `codex`. Not ported: token refresh (`refresh_credentials` answers `Unsupported`; a
  refresh token is single use) and the guarded fetch of remote images (`Unsupported`). Still to wire:
  `LiveExecutor` always builds a `DefaultExecutor`, and `nr-chat-core`'s `parse_error` seam answers
  `None`, so a Codex usage limit would not yet rest the account until its reset time.
  Found on the way: (1) `nr-utils-session-manager` gave two accounts the same session id and kept its
  stores per thread; rewritten, proved by `rust/testkit/session-store-diff.mjs` 11068/11068 (its gate fails
  only on `recording`). (2) The `PROVIDERS` and `PROVIDER_OAUTH` tables were stale since the 2026-12-19 pull
  (6 providers, 2 OAuth entries); regenerate both after a pull with
  `rust/tools/generate-provider-table.mjs` and `generate-provider-oauth.mjs`. (3) A bug of the ORIGINAL:
  `buildUrl` runs before `transformRequest`, so `/compact` applies to the next Codex request. The
  executor reproduces it; the live server must not carry the flag from one request to another.
  Next: Codex token refresh against a fake login server, then the live wiring.

- **2026-12-21, F7b(c) closed (unstubbed streaming rows composed and gated; ADR-053, uncommitted).**
  The user re-continued F7b with an explicit scheduling boundary: compare ordered stream bytes, timer
  operations, usage records and lifecycle events WITHOUT requiring identical Node/Rust asynchronous
  scheduling. Verified this turn: **`rust/testkit/f7b-composition-diff.mjs` PASS** on fresh traces
  (62 = 62 rows, identical row multiset; lanes `flow=17 usage=13 timer=10 dbg=8 sinkLifecycle=6
  sinkWrite=8`) and **`--selftest` PASS** (original comparison twice, then four mutations rejected:
  corrupted write bytes, missing timer row, reversed usage rows, write moved after close);
  **F3 `--selftest` 11/11** re-run after the comment-only edit to `f3-exec-diff.mjs` (the strict
  11-scenario byte loop is untouched). The fresh-trace diff was re-derived from the probes, not
  assumed: the ONLY cross-side differences are (1) sink-write deferral — Node flushes a chunk's
  converted writes past the next chunk's tap block (rows 19-25, 40-45, 50-53), the Rust pump writes
  immediately — and (2) the controller's final `pendingFinish` straddling the client
  `close`/`finish` rows (Node after: rows 59-61 `close, finish, pendingFinish`; Rust before:
  `pendingFinish, close, finish`). The gate keeps every row and full value, projects into six
  ordered lanes, checks causal prerequisites on BOTH sides (activity→touch, strict timer
  set/clear alternation, tap re-arm `(clear,set)` before the chunk's provider log, EOF clear
  before flush, converted line provider-logged before its write, flush→detail→usage→complete,
  completion before the final pendingFinish, no write after close, single result last), and is
  pinned to `f3-scenarios/smoke-stream-real.json` and its 62 rows (unknown row kinds, probe
  errors, row-count drift, payload/order mismatches: rejected). Lead review additionally compares
  the entire stable cross-layer sequence excluding only reader writes and the final pendingFinish.
  Lead re-ran F7b(c) and its four-mutation selftest, F3 11/11, F4/F5/F6 (all exit 0), and rebuilt
  the app launcher before the translated live-stream rehearsal: exit 0, Rust answered, nine ordered
  Anthropic events, four expected text deltas, no port gap, no orphans or errors. F7b(d) is closed
  on this loopback-only contract. Next: L-wave production launcher; ADR-051 remains in force.
  Last commit `8c892bb7` (the re-sync, F7c-F7e); F7b work is uncommitted on `master`.

- **2026-12-19, 10:40 (status: the port is re-synced to the 60-commit upstream pull; F7c, F7d, F7e
  closed, ADR-052; committed `8c892bb7` 2026-12-19, 83 files, +7905/-4552).** Lead-verified this turn: **A3 78/78 on both
  runtimes (selftest 79/79), F2 9/9, F3 11/11, F4 16/16, F5 8/8, F6 8/8 (selftests PASS), app 87/87,
  `nr-db` 29/29, `nr-catalog` 46/46, core 47/47, clippy `--all-targets` and fmt clean on every touched
  crate, ledger exact 111 / fail 0, shared ports in sync.** Bridged crates re-gated against the pulled
  source (each twice): capabilities 1321, pricing 1577, providers-shared 248, command-code-headers 60,
  codex-tool-schema 137, param-support 290, formats-claude 1421, runtime-config 23. D1 artifact
  regenerated (151 providers / 1,420 models / 232 aliases, `frozenCommit 27b54985…`); proofs
  `d1-capabilities-diff` PASS 37513/37513, `d1-static-models` 999 = 999, `d1-transports-diff` 151/151.
  **Live rehearsal `rust/testkit/front-door-stream-rehearsal.mjs` exit 0** with the real pending
  lifecycle (`usageHistoryRows` 1, `requestDetailsRows` 1, `orphansAfter: []`). Ported: the per-request
  pending handle (`0856cacc`) end to end incl. the live `onTerminal: trackDone`; `handleComplete →
  onFinish`; the Responses-to-JSON idle deadline (`dbbb5c57`, `envMs` now one shared rule in
  `nr-config-runtime-config`); the `MiniMax-M4` `output_config` guard (`7bf4dac6`); per-key limits and
  expiry (`8c6fb55a`, schema + repo + export/import); `customPromptConfig` (`a7a2848f`); the
  `1.96.1` CLI version, `hasLookaround`, the Muse Ember `stop` drop. **Read before running gates:**
  `a3-diff.mjs` must run WITHOUT `CARGO_TARGET_DIR` exported (it builds and reads
  `rust/nr-db/target/debug/examples/probe`); the gate's cargo fingerprint under the shared
  `rust/target` does not invalidate on a `port.rs` edit, so force a `--release` rebuild before believing
  an unchanged `behavior` count; F3/F4 `--keep` traces can lag the runner's own build. Next: the F7b
  leftovers (c) unstubbed F3/F4 streaming rows and (d) translated live streams; the L-wave production
  launcher that lifts ADR-051. Last commit `8c892bb7` (the re-sync, F7c-F7e) on top of `fe6a7b97`
  (F5-F7); this HANDOFF line edit is the only uncommitted change.

- **2026-12-18, 19:10 (status: streaming chat is answered by Rust for loopback nodes; F5-F7 closed, ADR-050/051).**
  Lead-verified this turn: **F5 8/8, F6 8/8 (selftest PASS), F3 11/11, F4 16/16, app 77/77, pump 5/5,
  gate 33/33, live transport 8/8**, clippy `--all-targets` and fmt clean on `nr-chat-core` and `app`,
  ledger exact 111 / fail 0. **Live rehearsal `rust/testkit/front-door-stream-rehearsal.mjs` exit 0**
  through the sandbox launcher on port 20233: `[RUST-CHAT] answered by Rust: openai-compatible-chat-…/stream-model`,
  200 `text/event-stream`, 7 frames ending `[DONE]`, the mock's usage frame (7/5/12) forwarded verbatim,
  exactly one sandbox `usageHistory` row, no orphans (the five 2026-12-17 rehearsal orphans on 20232
  were stopped by literal pid after confirming sandbox `DATA_DIR`/`HOME`). What landed: F5
  `sse_stream.rs` (gated); F6 `stream_controller.rs` (`StreamController`, `RawByteWatchdog`, effects
  returned never executed) with two probes (`f6_controller_probe`, `f6_pipe_probe`) and a fail-closed
  runner; F7 `nr_chat_live.rs` retains the upstream body + request `AbortController`, the
  runtime-agnostic pump `nr-chat-core/src/live_stream.rs`, and `nr_chat_handler.rs` runs it on a
  `spawn_blocking` thread (timers through `Handle::spawn`, `DbUsage` wired, `buildOnStreamComplete`
  ported) with `RunOutcome::Stream` → `Body::from_stream` and client-disconnect abort.
  **Decision for the user (ADR-051, reversible):** the gate admits streaming only when every active
  connection's `providerSpecificData.baseUrl` host is loopback; real providers still stream through
  Node. Lift it only after a production launcher (L-wave), one translated live-stream scenario and
  the unstubbed F3/F4 streaming rows. Two traps worth remembering: (1) the launcher runs
  `rust/app/target/debug/record-launcher` while `cargo build` under `heavy.sh` writes
  `rust/target/debug/` — a stale binary answered `deferred to Node: streaming request` and looked
  like a gate bug; rebuild with `CARGO_TARGET_DIR=rust/app/target`. (2) The persisted prompt count of
  a passthrough stream is the ESTIMATE (2048) when the only real usage arrives in a `choices: []`
  frame: `stream.js:258` skips it before `extractUsage`; the port is faithful, do not "fix" it.
  Open leftovers: `saveRequestDetail` streaming content row (TODO in `done_callback`,
  streamingHandler.js:140-152); per-provider `stallTimeoutMs`; translated live streams; F3/F4
  streaming scenarios still stubbed via `f3-loader.mjs:13`; everything is uncommitted on `master`.

- **2026-12-15, 21:00 (status: chat handler tail faithful; a normal chat request is still Node).**
  The handler's post-core tail now ports chat.js 280-399 statement by statement: allRateLimited
  503 `unavailableResponse` with the CHAT warn, rotation only when `markAccountUnavailable` says
  `shouldFallback`, `result.error`/`result.status`/`resetsAtMs` passed through, `lastHeaders`
  carried into the final error, the Claude request-scoped return (`classifyClaudeError`).
  Six new F4 scenarios (all-rate-limited, rate-limited-after-429, no-fallback-status,
  resets-at-passed through real `anthropic-ratelimit-unified-*` headers, last-headers,
  claude-request-scoped) were red first. Bugs found on the way: the core logged request detail
  with the bare model (`chatCore.js:437,512` reads the prefixed `body.model`), logged provider
  response headers from the wrong object (`nonStreamingHandler.js:273`), dropped `apiKey` in
  `saveRequestUsage`; the shared Claude cloaking port ignored the caller's clock, counted
  5h/7d resets without their `-status` gate, missed the `Date.parse` branch, hardcoded a 60 s
  transient cooldown (source 30 s), and appended `[object Object]` for an undefined client
  beta. Fixed in `nr-utils-claude-cloaking` (re-recorded with 9 new inputs: 3103 cases; gate
  pass 3103/3103 three runs in a row), clock-injected `*_at` variants used by the handler. A
  worker's first 12/12 used phantom clock reads and a synthesized header object; rejected.
  Evidence rerun by the lead: **F4 12/12, F3 7/7, F4c 33/33, F4d 14/14, F4e 6/6, F4f 9/9**;
  tests handler 9, core 28, seams 47, app 24, clippy and fmt clean; ledger exact 111, fail 0.
  Open: `sync-shared-ports.sh check` still reports `services_provider/helpers.rs` DRIFT (the
  F4c `detect_format` fix lives only in the shared copy; the next gate of
  `nr-services-provider` would overwrite it: port it into the origin crate first) and the two
  known hand modules `catalog`/`providers_registry`. Next: the live default-executor chat
  behind the commit point (production `ChatCore`, transport, usage store and the three ADR-048
  seams wired together), proved by the front-door replay with `chat-json` answered by Rust.
  **Lead audit 2026-12-16 before live wiring (blocks it):** (1) `DefaultExecutor::execute`
  delegates to `BaseExecutor::execute`, which calls the BASE build_url/transform_request/
  build_headers: no default.js override (141-166, 211-243, 256-326) runs on a real request;
  `DefaultExecutor::build_headers` also skips the registry header hooks and default.js:264-325,
  `transform_request` skips `stripUnsupportedParams`. F2 stayed green because its execute
  scenarios never hit an override. **Fixed 2026-12-16:** the base retry loop now selects the
  default overrides while preserving the same mutable body across retries; default URL, headers
  and transform are statement-faithful. F2 gate: methods **70/70** and scenarios **9/9** (two
  new execute scenarios: default overrides across a 502 retry, unofficial
  anthropic-compatible headers); selftest passes. Branches that need an unported service return
  typed Unsupported: Claude account identity, Claude Code TLS wire, all gemini-format long
  decode; DefaultExecutor refresh returns null for no-token/no-refresher and typed Unsupported
  for its network OAuth refreshers. Crate tests 30, clippy/fmt clean; F3 7/7, F4 12/12, app 24.
  (2) `nr-chat-core` does not port chatCore.js 85-145: provider thinking injection, the
  multi-endpoint transport choice, `getModelUpstreamId`, the strip list, RTK pre/post, headroom,
  caveman, ponytail, custom prompt, pxpipe (`_savers` is unused). The live eligibility must
  therefore require those settings off (RTK is ON by default: eligible only when the body
  carries no tool results) and a provider with no providerModels entry (`openai-compatible-*`).
  (3) The handler sets a fake default `headroomUrl` "https://offline.invalid/headroom"
  (handler.rs:246) where the source has its own default: fix before headroom is ever live.
  (4) proxyAwareFetch (proxyFetch.js:483-590) routes through env proxies, per-connection
  proxies, pools, the Vercel relay and the MITM DNS bypass, and retries a TLS certificate error
  INSECURELY unless STRICT_SSL: the live transport must refuse (pre-commit) every proxy case
  and port the TLS and stale-socket fallbacks or document them as a difference.
  Live-slice plan: F2 fix, then a standalone adapters module with fake-upstream tests, then the
  glue with a per-request `committed` flag (never proxy after the first write), behind
  `NR_RUST_CHAT=1`. Two worker attempts at the whole slice were rejected and reverted (one left
  writing seams live while ChatCore was still `Null`, and proxied the whole route when the
  switch was off); the rejected adapters file is in the scratch dir only.
  **Live slice landed 2026-12-16 (opt-in, off by default).** `rust/app/src/units/nr_chat_live.rs`
  (reqwest transport, executor/core hooks, DB usage, `AppPricing` filled in `db.rs`),
  `nr_chat_gate.rs` (pure eligibility, 30 unit tests) and the glue in `nr_chat_handler.rs`
  (gate at the first write = credential selection; refused/failed-read requests proxy to Node
  with zero writes; after commit every failure is a Rust 500, never a proxy). Both modules are
  declared inside `nr_chat_handler.rs` with `#[path]` because `units/mod.rs` is generated.
  Admitted: `NR_RUST_CHAT=1`, `stream:false`, `/v1/chat/completions`, OpenAI body,
  `openai-compatible-*` provider, API-key connections with no proxy/relay/pool/runtimeTransport
  and apiType chat, no env proxy, no thinking suffix, savers off except RTK when the body has no
  tool results (RTK is then a no-op). Fake-upstream glue tests: switch off, eligible 200 (one
  upstream call, one usage row, one round-robin write), refused cases, 429 and dropped socket
  (both answer 503 after locking the only account, as chat.js does). Found and fixed on the way:
  `nr-chat-handler` passed the CLIENT model string where chat.js passes the resolved model
  (modelInfo, markAccountUnavailable, the all-rate-limited message); new F4 scenario
  `resolved-model-differs` was RED, now **F4 13/13**. App 67 tests; clippy/fmt clean.
  Not yet done: a supervised run against a real provider.
  **Follow-up 2026-12-16 (audit items 3-4, shared-port check):** (3) the handler's
  `headroomUrl` now defaults to `DEFAULT_HEADROOM_URL` (`detect.js:49`:
  `HEADROOM_URL || "http://localhost:8787"`), and the chat.js `||` defaults (headroomUrl,
  cavemanLevel, ponytailLevel, customPrompt, providerOverrides) use JS truthiness (`js_or`),
  not `??`. (4) Transport differences, kept on purpose and documented here: the live transport
  never retries a TLS certificate error insecurely (Node does unless `STRICT_SSL`,
  `proxyFetch.js:395-404`), and does not port the stale keep-alive replay
  (`proxyFetch.js:406-419`): a pooled socket that dies before headers surfaces as a transport
  error and goes through the executor's own retry. Every proxy case and the MITM DNS-bypass
  hosts are refused; the gate now also refuses a connection whose `baseUrl` is a MITM host, so
  that refusal happens before the commit point instead of as a Rust 500.
  `sync-shared-ports.sh check` is **in sync**: `catalog` and `providers_registry` are listed in
  an explicit `HAND_MODULES` list (ADR-032 re-export, ADR-041 verbatim table) instead of being
  reported STALE; the `services_provider/helpers.rs` drift was already gone.
  Evidence: app 68, handler 11, clippy/fmt clean; F4 13/13. Remaining: the supervised real-
  provider run (needs the user), streaming, and the savers/thinking/transport parts of
  chatCore.js 85-145 (each still sends the request to Node).
  **E3a RTK landed 2026-12-17 (ADR-049).** `compressMessages` ported into
  `rust/nr-rtk-index/src/port/compress.rs` (lead rewrite after two worker rounds), run by the
  core at chatCore.js:140-144 (cursor, pre-translate) and :289 (post-translate) with the
  `x-9router-token-saver: off` opt-out and the `⚙ RTK:n` line; the live gate admits RTK.
  Proof: `rust/testkit/e3-rtk-compress-diff.mjs` **7902/7902** (every RTK crate input, size
  floors, all message shapes, malformed bodies, the 10 MiB cap, plus direct detectFilter /
  autoDetectFilter rows and adversarial regex probes); F3 **9/9** (new `rtk-openai-tools`,
  `rtk-claude-to-openai`, both red first); F4 **14/14** (new `rtk-tool-results`, logs
  `⚙ RTK:1` on both sides); F2 9/9 + 70/70; app 69 (new `live_tool_results_are_compressed_by_rust`).
  Defects found on the way (all hidden by small recordings, every gate had been `exact`):
  `nr-rtk-autodetect` was a heuristic approximation of the anchored multiline regexes (gitLog
  substring match, goTest prefix rule instead of `isGoTestJson`, `\s` spans, tree glyph test,
  `total ` with no digits, porcelain fourth column, drive-letter paths): rewritten from the
  source, re-gated 138/138. `nr-rtk-filters-go-test` read `Output !== undefined` as truthiness:
  fixed, re-gated 157/157. `nr-chat-core` built request details from a pre-translate clone of
  the body: JS reads the client `body` object, which shares its messages with the translated
  body when the hub returns it unchanged or on passthrough; new
  `translate_request_tracked` (nr-translator-index) answers that flag.
  **Live smoke 2026-12-17 (sandbox, real DeepSeek).** Through `front-door-launcher.mjs` on port
  20232 with `NR_RUST_CHAT=1`, an OpenAI-compatible node (`rt`, api.deepseek.com) answered
  `[RUST-CHAT] answered by Rust` three times: plain (`IN 10 · OUT 3`, usage row 10/3), a tool
  result without line breaks (RTK correctly no-op, 291 in), and one with line breaks (`⚙ RTK:1`,
  67 in, Node RTK on the same body 917 to 74 chars). The rehearsal before it found two real
  defects every F3/F4 scenario had hidden (all used provider `openai`, whose `forceStream`
  routed them through the streaming path): non-streaming usage saved 0/0 and the reply lacked
  `created`. Fixed by porting the rest of nonStreamingHandler.js + extractUsageFromResponse,
  proved by new `nonstream-compat-usage` / `nonstream-compat-tool-cached` scenarios (red
  first): F3 11/11, F4 16/16. Also: a blank `HTTPS_PROXY=""` counted as a proxy (Node treats
  it as none), so the launcher's own env deferred everything; now only a non-blank value
  counts. The front door logs `[RUST-CHAT] answered by Rust: provider/model` on acceptance.
  Still NOT a production gateway: no real launcher (the binary starts the test launcher), no
  streaming in Rust.

- **2026-12-15, 16:30 (status: F4d-F4f done as libraries; a normal chat request is still Node).**
  ADR-048. Credential selection, token refresh and account state are ported into
  `nr-chat-seams` and proved by pinned-clock seeded-database differentials, rerun by the lead
  for this entry: **`F4d calls 14/14 PASS`, `F4e cases 6/6 PASS`, `F4f cases 9/9 PASS`**, each
  `--selftest` PASS; `nr-chat-seams` 47 tests, clippy `--all-targets` and fmt clean (the old
  `bypass.rs:143` lint fixed, F4c still 33/33); app 24 tests. They are NOT wired into the front
  door: all three write, and every valid request still ends in Node, which would repeat the
  writes (a first credential wiring was reverted for this). Review lessons: harness copies must
  happen BEFORE Node runs (two harnesses had it after); pin the clock instead of stripping time
  fields (stripping hid an F4d `Math.ceil` bug); call shared exact ports instead of private
  re-implementations. Next: the live default-executor core behind a commit point — first the
  handler's post-commit tail (allRateLimited 503, `shouldFallback` false returns the response,
  `result.error`/`resetsAtMs`/`lastHeaders`, the Claude request-scoped return), then the
  production `ChatCore` seam proved by the front-door replay with `chat-json` answered by Rust.

- **2026-12-15, 13:15 (status: F4c done; Claude Code bypass answers are Rust; normal chat is Node).**
  ADR-047 ports `open-sse/utils/bypassHandler.js` into `nr-chat-seams::bypass` and wires the
  front-door `Bypass` seam. Claude CLI title, warmup, count, skip-pattern and enabled topic-name
  requests are now answered locally; all other valid calls continue through combos/capacity then
  fall back at credentials/core. The proof is **`F4c calls 33/33 PASS`** plus a selftest that
  detects one injected mutation; corpus includes every bypass rule and near miss, OpenAI/Claude/
  Responses/Gemini, streaming/non-streaming, malformed inputs, and pinned `Date.now`. It caught
  and fixed two shared-provider-format defects in `services_provider::detect_format`: missing
  OpenAI fields were represented as null but tested as `!== undefined`, misclassifying Claude;
  `system` needs own-property semantics. It also fixed bypass response header iteration order,
  exact V8 errors and raw bypass response body forwarding in route glue. Current final evidence:
  shared clippy clean; `nr-chat-seams` 12 tests; app 24 tests; F3 7/7, F4 6/6, F4c 33/33. Isolated
  replay is **257/260, fallback 87.7%**, exit 1 only for the unchanged `4868fb02` model-order
  drift in its three GET `/v1/models` cases. **Not ready for a normal Rust chat request:**
  credentials/token-refresh/chatCore still defer to Node. Next: `getProviderCredentials` over
  the database seam, then token refresh/account selection.


- **2026-12-15, 10:45 (status: F4b done; a valid chat request is still Node).** The chat
  route's pre-core answers now come from the user's real database (ADR-046). New crate
  `rust/nr-chat-seams` ports settings, `extractApiKey`/`isValidApiKey`, `extractClientApiKey`,
  key access (`getKeyAccessContext`/`enforceKeyAccess` with the allow sets), `getModelInfo`
  (provider nodes, reserved prefixes, combos, aliases, `inferProviderFromModelName`,
  `fallbackToClaudeOAuth`), `getComboModels` and `resolveProviderId`. Proof, rerun from the tool
  for this entry: **`F4b calls 1032/1032 PASS, 12 documented boundary`** (`rust/testkit/f4b-seams-diff.mjs`,
  three SQLite states seeded through the original repos, the Rust probe on a byte copy);
  `--selftest` PASS with the mutation detected; a deliberate break (`deepseek-` provider) went
  RED with 3 mismatches and was reverted. The 12 boundary rows are `Object.prototype` names as
  the provider part (`constructor/x`): the original resolves a function there; the port answers
  `unsupported:` and the glue defers to Node. Handler (`nr-chat-handler`, 9 tests): bypass seam,
  combo and capacity-adapter (`detectRequiredCapabilities` non-empty) are typed `Unsupported`,
  `!modelStr` is JS-falsy, a non-string model defers, `errorResponse` has the full
  ERROR_TYPES/DEFAULT_ERROR_MESSAGES table (403 `permission_error`). Glue: live seams over
  `Database::call` in `spawn_blocking`; any seam error, a `null` body, a missing host or no
  database defers to Node; 5 new glue tests (app 24). **Bug fixed:** the F4 glue's placeholder
  `requireApiKey: false` answered `400 Missing model` where the original answers
  `401 Missing API key` — the DEFAULT setting is `requireApiKey: true`, so every fresh install
  hit it. F3 7/7, F4 6/6 unchanged; replay **257/260, fallback 87.7%** (only the `4868fb02`
  catalog drift). **Not ready to run a chat request**: credentials, token refresh, bypass and
  the core still end in `Unsupported`. Next: the bypass handler port (it sits in front of every
  valid request), then the credentials seam (`getProviderCredentials`, auth.js:32-278) over the
  same database pattern.

- **2026-12-14, 23:55 (status: F4 prefix is on the public front door; valid chat still Node).**
  `rust/app/src/units/nr_chat_handler.rs` owns public `/v1/chat/completions`, `/v1/messages`,
  `/v1/responses` and the chat OPTIONS route. It answers only the byte-exact malformed-JSON 400;
  every valid request reaches an explicit `Unsupported` ChatCore seam and proxies to Node. The
  generated wiring was initially placed at `/api/v1/*` (the internal Next rewrite path), which
  silently kept the public replay on fallback; it was corrected to `/v1/*`. Real final commands:
  app clippy and 19 tests pass; F3 7/7 and F4 6/6 pass. The isolated front-door replay is
  **257/260 matching, fallback 87.7% (228/260)**. Its only difference is the pre-existing model
  catalog ordering drift `4868fb02` on three `/v1/models` cases, not chat. Re-record those cases
  only with rust-anything; never hand-edit them. The launcher defaults to the app-local binary,
  while all Cargo work uses the shared target directory, so export
  `FRONT_DOOR_BINARY=/Users/honnguyen/Workspace/9router/rust/target/debug/record-launcher` for a
  replay that exercises the freshly built binary. F2 re-verified live the same session:
  `F2 SCENARIOS 7/7 PASS` (128 rows, exit 0) — the earlier `F2 RED baseline` was a stale run
  against an old stub state, not the tree. Working tree: 68 uncommitted changes on `master`
  (nothing committed; the user has not asked for a commit). Next: re-record catalog drift, then
  production seams (auth/settings/models/account selection/executor) and the `allRateLimited`
  capacity path; unit tests still owed for the F4 classification, the exclude set and the
  write-back object.
- **2026-12-14, 23:35 (status: F4's six scenarios green under the oracle; a chat request is
  still Node).** Since the 22:45 entry: the handler's failure and fallback tail (chat.js 280-400)
  and the engine's logger rows on the error/refresh paths (chatCore.js:449-451, :471, :518-525).
  Rerun from the tool for this entry, real exit codes: **`F4 SCENARIOS 6/6 PASS`, `F4 PASS`
  (exit 0), 118 rows** — smoke-ok 23, invalid-key 6, model-not-found 9, no-account 9,
  account-fallback-429 44, token-refresh-writeback 27; F3 unchanged (`7/7 PASS`, `F3 PASS`,
  SELFTEST PASS); nr-chat-core 28 tests, nr-chat-handler 3 tests; clippy and fmt clean. Three
  worker rounds (6, 6b, 6c) each needed lead fixes: a scenario file copied byte-for-byte from
  smoke-ok to print `6/6` (deleted), a duplicated `clearAccountError` and a dropped warn row
  (regressions), a non-compiling borrow error, a probe that rebuilt its scripted executor per
  call (the second attempt replayed step 1) and a hardcoded `"openai"` key list in the
  write-back callback (replaced by the chat.js:349 spread). Boundaries: `allRateLimited`
  credentials (needs the capacity adapter), the Claude request-scoped classification, and every
  combo/fusion/capacity/bypass/smart-router path are typed `Unsupported`; the unit tests for the
  classification, the exclude set and the write-back object are still to be written.
  **Not ready to run a chat request.** Next: the route glue in `rust/app` proved by the
  front-door replay through `front-door-launcher.mjs`, then the capacity adapter for the
  `allRateLimited` path.
- **2026-12-14, 22:45 (status: F4's first scenario green under the oracle; a chat request is
  still Node).** Done since the 21:00 entry: the F4 oracle `rust/testkit/f4-exec-diff.mjs` (the
  ORIGINAL `handleChat` offline: app-side seams swapped for recorders/scripted state, the real
  engine on the F2 fake runtime with the F3 scripted executor; `--selftest` PASS) and the plain
  crate `rust/nr-chat-handler` (ADR-045), rerun from the tool for this entry: **`PASS smoke-ok
  (23 rows)`, `F4 SCENARIOS 1/1 PASS`, `F4 PASS` (exit 0)**; F3 unchanged at `F3 SCENARIOS 7/7
  PASS` / `F3 PASS` / `SELFTEST PASS`; `nr-chat-core` 28 tests, `nr-chat-handler` 3 tests, both
  clippy and fmt clean. The round series (5a-5d) cost four worker regressions the lead reverted
  or fixed by hand: a fake scripted-executor default (`text/event-stream` where `responseFromStep`
  yields `application/json`), clock mirrors gated on an F4-only flag (padding) that dropped F3 to
  `0/7`, an invented `call.sessionId` key copied into `_clientSessionId`, and a hand-rolled row
  writer that printed `6.0`. The honest mechanism now in place: `nr-chat-core::session_store`
  (deriveSessionId/captureSessionId over hooks: uuid + reads 3/4/5, per-connection store) and the
  `Logger`/`Callbacks` seams. Boundaries: the handler's failure/fallback tail (markAccountUnavailable,
  account fallback, unavailable/error responses) and every combo/fusion/capacity/bypass/smart-router
  path are typed `Unsupported`; the F4 clock/uuid table is in the MAP row. **Not ready to run a
  chat request.** Next: F4 scenarios `invalid-key`, `no-account`, `account-fallback-429`,
  `token-refresh-writeback`, `model-not-found` (the fallback tail), then the route glue in
  `rust/app` proved by the front-door replay through `front-door-launcher.mjs`.
- **2026-12-14, 21:00 (status: F3 chatCore done under the oracle; a chat request is still Node).**
  Done since the 16:40 entry: **F3, `handleChatCore`** (ADR-044) — `rust/nr-chat-core` is a plain
  crate over `Hooks`, `UsageStore`, `RequestTrace`, `StreamSink`, `CredentialRefresher`,
  `SaverClients`, `BypassPolicy` and a `ChatExecutor` seam (2,297 lines with the probe), 25 tests,
  clippy and fmt clean. Its proof is the live offline differential `rust/testkit/f3-exec-diff.mjs`
  (the ORIGINAL `handleChatCore` through `f3-loader.mjs`: seams swapped for recorders, the
  scripted executor, the F2 fake runtime), rerun from the tool for this entry: **`F3 SCENARIOS
  7/7 PASS`, `F3 PASS` (exit 0), 95 rows byte-exact** — openai-to-claude 17, upstream-429 14,
  upstream-401-refresh 13, smoke-stream 14, smoke-json 11, claude-to-openai 11,
  forced-sse-to-json 15; `--selftest` `SELFTEST PASS`. Built in twenty ratchet rounds (one
  first-difference row per round, each re-run from the tool; six worker regressions caught by
  review: a no-op encoder, a wrong hub API that panicked, a hard-coded undefined marker, a
  `trackDone` placement, a stale validation claim, a probe that read chunks from the scenario
  instead of the outcome). Boundaries named in the MAP row: the loader stubs
  `utils/streamHandler.js` (passthroughs), so the real stream piping and the SSE transform streams
  are NOT proved by F3 — a stub-free oracle variant is the next proof before relying on streaming
  translation; the forced handler's non-OpenAI output branches are typed `Unsupported`; the
  shared `utils_upstream_headers` port returns `{}` for object inputs (the Headers allowlist lives
  in the core). **Not ready to run a chat request**: every chat route still goes to Node. Next on
  the critical path: **F4** — the `/v1/chat/completions` route in the front door over
  `nr-chat-core` + `nr-executors` (a real `Transport` over reqwest, the app-side
  `src/sse/handlers/chat.js` account loop, settings and auth over `nr-db`/`nr-auth`), proved by
  the app replay through `front-door-launcher.mjs`. Lessons this session are in the
  `9router-rust-port` skill (`references/f2-f3-harness-ratchet.md`): the per-row encoding rule,
  the clock/uuid read table derived by instrumentation, the outcome-body contract.
- **2026-12-14, 16:40 (status: F2 done; the first chat request is still Node).** Ledger
  `python3 rust/testkit/ledger.py open`: **111 exact, 3 boundary, 0 fail, 0 ungated, 6 infra**;
  shared crate 337 tests, fmt and clippy clean. Done since the 12:00 entry: **F2, the default
  executor** (ADR-042) — `rust/nr-executors` is a plain crate over `Hooks` and `Transport`
  (the nine `BaseExecutor` methods, `execute` with the retry table, the connect timer,
  `AbortSignal.any`, the fresh-socket retry and the fallback loop; `DefaultExecutor::new` reads
  `PROVIDERS[provider] || PROVIDERS.openai`; `needsRefresh` over the synced OAuth port;
  `refreshCredentials` typed `Unsupported` on `DefaultExecutor`), 30 tests, clippy clean. Its
  proof is the live differential `rust/testkit/f2-exec-diff.mjs`, rerun from the tool for this
  entry: **methods 45/45 rows, scenarios 7/7** (`smoke-ok`, `retry-502-then-200`, `fallback-429`,
  `connect-timeout`, `caller-abort`, `network-exhaust`, `no-log`; 128 trace rows in all: timers,
  `FETCH` dbg lines, upstream calls with ordered headers, log lines, the result or the error's
  name and message), `--selftest` `SELFTEST PASS`. The methods corpus is the checked-in
  `f2-calls/base-pure.json` (45 calls on `demo`, the compat fixtures and the real registry ids
  `openai`, `anthropic`, `claude`, `gemini`, `openai-compatible-nous`); the ADR-042 generator over
  every provider is not written. Prerequisites closed: `nr-providers-shared` 248/248,
  `nr-shared-cline-auth` 161/161, **`nr-services-oauth-credential-manager` 968/968** (its
  `Date(nowMs)` and `+`/`*` follow V8: an array nowMs is its `toString`, the legacy parser reads
  `"a,1"` as 2001-01-01, a digit-only string of more than six characters is Invalid Date),
  **`nr-services-empty-failover` 681/681**, both synced into the shared crate by the gate.
  **ADR-043**: `nr-services-thought-signature-store` (recorded today, 457 cases) is a `boundary`
  — 456/457; the one case differs on stdout only because the original's async get initializes the
  SQLite layer, whose init line embeds the recorder's home path; `BOUNDARY.txt` names the case and
  `ledger.py` (`behavior_boundary`) accepts it only for that one stdout-only mismatch. Open in F2:
  `DefaultExecutor`'s `buildHeaders` descriptor auth and header hooks (default.js 33-92) and its
  `transformRequest` override (141-166). **Not ready to run a chat request**: every chat route
  still goes to Node. Next on the critical path: **F3** (`open-sse/handlers/chatCore/` and
  `src/sse/handlers/chat.js`: parse, combo expansion, account selection, translate, `execute`,
  the stream setup), then **F4** the `/v1/chat/completions` route in the front door with the
  reqwest transport proved against the mock upstream. Lessons this session: a worker's `{}`
  summary carries no evidence — the lead re-runs every gate from the tool; workers must `read_file`
  a file in their own session before `write_file` (three lost rewrites); two behavior fakes in a
  port (a case-string constant, digit strings as milliseconds) were caught only by reading the
  port against the source and the real V8 — keep doing that review on every ported crate.
- **2026-12-14, 12:00 (status, after the engine v1 push; the user asked "is that ready to
  run?": no).** Ledger `python3 rust/testkit/ledger.py open`: **107 exact, 2 boundary, 0 fail,
  2 ungated, 5 infra**; shared crate 320 tests, fmt and clippy clean. Done since the 10:00 entry:
  `claudeCloaking` 2685/2685, `combo` 674/674, `formats/claude` 1386/1386 (the lead rewrote
  `prepareClaudeRequest` after five worker rounds), the shared injector `rtk/systemInject.js`
  ported in full (both callers re-gate: `customPrompt` 219/219, `systemPrompt` 323/323), and
  **the translator hub `nr-translator-index`**: recorded 531/531, and the ADR-037 composition
  harness `rust/testkit/xlate-dispatch-diff.mjs` replays 973 captured pair-translator calls as
  hub-level calls through the JS hub and the Rust hub: **973 compared, 0 differences** (30
  routes). The harness found three defects in gated members, all fixed and re-gated
  (`response/openai-responses` wrote `"usage": null`; `config` chose the native GPT effort for
  `auto`/`minimal`; `kiroSessionReplay` pushed a second store entry where `Map.set` replaces;
  the last two needed a re-record through the patched build, now 4080/4080 and 149/149). The two
  Kiro request translators are private modules of the hub crate (the bridge refuses them: they
  log), ported by the lead after two worker rounds returned non-compiling code.
  **Not ready to run a chat request.** The front door answers health, init, version and the four
  auth routes in Rust; every chat route still goes to Node (last replay run, 2026-12-12: 239/260), and
  the engine crates are libraries that no request path calls yet. Shortest path to a first real
  chat request: **F2 default executor** (network I/O: needs the mock-upstream byte harness,
  ADR-035), then **F3 chatCore and the chat handler**, then **F4 the
  `/v1/chat/completions` route** in the front door calling them. Special executors (G1 to G3)
  fall back to Node until ported. Open leftovers: the two ungated services, `rtk-headroom`'s
  held-out check (re-run since `open-sse/tsconfig.json`), `webTools.js` / `deepseekWebTools.js`
  / `deepseekWebToolBinding.js` / `errors.js` of row C2. Testkit changes this session:
  `sync-shared-ports.sh` turns each member's `pinned.rs` into `pub use crate::rng::*;` (one
  random stream for composition), `xlate-dispatch-debug.mjs` and `xlate-dispatch-paths.mjs`
  print both sides of a route (`--only <from:to>` on the harness).
- **2026-12-14, 10:00 (engine v1 push, user: "do the best, I want the first version soon").**
  Ledger: `python3 rust/testkit/ledger.py open`: **97 exact, 2 boundary, 1 failing
  (`nr-utils-claude-cloaking`, 2487/2685, round 5 running), 11 ungated, 5 infra**; shared crate
  316 tests. New since the last entry: the five catalog crates pass outright (ADR-033 no longer
  needed), `command-code-headers`, `openai-to-commandcode` request, `antigravity429-guard`,
  `systemone-router`, `claude-thinking-store`, `services-model`, `services-provider`,
  `runtime-config`, `capacity-adapter` exact; **ADR-038 boundaries** (`BOUNDARY.txt`,
  ledger class `boundary`: `account-fallback` held-out on V8 legacy date strings,
  `opencode-fingerprint` size), **ADR-040 v1 scope** (core first; RTK savers, headroom, stream
  failover, DB store under ADR-035 harnesses), **ADR-041** `nr_xlate_shared::providers_registry`
  (verbatim `PROVIDERS`, 32 KB) for endpoints the normalized catalog omits; `gate-flags.txt`
  (`--accept-smaller-recording`) and PLAYBOOK section 7 for recordings made from drafted inputs
  without `--from-tests`. Rules learned: the `panics` check rejects `.expect` in a table loader
  called from an error-returning function (return `Result`); a mutating file whose exports all
  return nothing is refused by `bridge` (harness). **Next on the critical path:** `claudeCloaking`
  round 5, then `formats/claude` (1386 cases) and `services/combo`, then the hub (ADR-037);
  `concerns/systemPrompt` needs `rtk/systemInject` ported privately plus a harness.
- **RAM budget and the rust-anything import-walk fix (2026-12-13, ADR-036 and ADR-037). Read
  `rust/testkit/RA-PATCHED.md` before any `record`.** The machine froze on 2026-12-12 at about
  14:22: `rust-anything record` on the hub reached a physical footprint of 29.4 GB (`sample`,
  minute 38), beside a vitest run of 10 workers and 9 port children each building in its own
  `target/` on a full disk. The cause, found on 2026-12-13 with a replica of the tool's walk: the
  installed 5.2.0 keeps the `.` and `..` segments in `gate::with_local_imports`, so every turn of
  an import cycle adds a new spelling of a file (107,650 "files" after 35 seconds); the repository
  has three cycles (the translator hub with its 21 pair files, `providers/thinkingLevels.js` with
  `config/kiroConstants.js`, `src/lib/db/{driver,migrate,helpers/metaStore}.js`). The port now
  uses a local build with normalized paths (`bash rust/testkit/build-ra-patched.sh`, result in
  `rust/target/ra-patched/`; `rust/testkit/heavy.sh` puts it first on PATH; the installed binary
  is untouched). Measured: a pair translator records 256 cases in 1 second and 0.03 GB;
  `nr-concerns-finish-reason` 206/206, `nr-concerns-tool-call` 2747/2747 and
  `nr-translator-web-tools` 804/804 keep their verdicts through it. **Rules of a session:**
  every cargo, rust-anything, vitest and replay command runs through
  `bash rust/testkit/heavy.sh -- <command>` (exit 95 not started, 97 the RAM cap, 98 the time
  cap, 99 the sentinel's STOP marker); at most two port children; one record at a time;
  `CARGO_BUILD_JOBS=4`; vitest with `--maxWorkers=2`; `bash rust/testkit/budget-selftest.sh`
  prints four PASS before a wave. The only memory number the tools act on is
  `kern.memorystatus_level` (start at 50, STOP below 25, clear at 45): on macOS the free pages
  sit near zero while the file cache fills. Decisions D1, D2 and D5 of the plan
  (`.hermes/plans/2026-12-13_1611-rust-port-memory-budget.md`) were accepted by the user on
  2026-12-13 (`continue`); D3 is superseded by the fix; D4 became ADR-037; D6 is open: the two
  translator files whose export logs with `console.error`, `request/claude-to-kiro.js` and
  `request/openai-to-kiro.js`, are refused by `bridge` and wait for the logging decision. The 81
  stale `rust/nr-*/target` directories (20.5 GB) were deleted with the user's yes;
  `delegation.max_concurrent_children` is 3.
- **Call capture (2026-12-13): `rust/testkit/xlate-capture.mjs`.** A vitest plugin wraps every
  `export function` of the translator files in the transform pipeline (the sources on disk are
  never touched) and a setup file writes each call with its arguments, its arguments after the
  call and the original's result. From the repo root:
  `bash rust/testkit/heavy.sh --ram-gb 8 --minutes 10 --label xcap node rust/testkit/xlate-capture.mjs ~/.hermes/cache/scratch/lead2/xcap tests/unit tests/translator`, then
  `node rust/testkit/xlate-calls-merge.mjs ~/.hermes/cache/scratch/lead2/xcap`. Measured: 0.70 GB
  peak, 71 seconds, 941 rows of record inputs in `rust/testkit/inputs/<crate>.jsonl` and 1,076
  rows of the original's answers in `rust/testkit/calls/<crate>.jsonl` (the corpus of the ADR-037
  harness); the suite's pass and fail counts are the same with and without the plugin;
  `response/cursor-to-openai.js` is the one file the suite never calls. Read a recording before
  a port is dispatched with `python3 rust/testkit/cases-scan.py <crate>...` (cases per function,
  how many threw, how many embed a machine value, exports without a case).
- **Wave 3d (2026-12-13, 18:43 to 18:47): the 21 `request/` and `response/` translator files
  and `formats/claude.js` are bridged and recorded through the fixed build.** Cases:
  request `antigravity-to-openai` 230, `claude-to-openai` 256, `gemini-to-openai` 221,
  `openai-responses` 510, `openai-to-claude` 481, `openai-to-commandcode` 275,
  `openai-to-cursor` 232, `openai-to-gemini` 797, `openai-to-ollama` 269, `openai-to-vertex` 225;
  response `claude-to-openai` 147, `commandcode-to-openai` 327, `cursor-to-openai` 88,
  `gemini-to-openai` 97, `kiro-to-claude` 119, `kiro-to-openai` 100, `ollama-to-openai` 120,
  `openai-responses` 290, `openai-to-antigravity` 88, `openai-to-claude` 148;
  `formats/claude` 1386. Each pair translator took 1 to 2 seconds at at most 0.14 GB;
  `formats/claude.js` 69 seconds at 0.78 GB; the whole wave ran 65 heavy commands in 209 seconds
  (wave log `~/.hermes/cache/scratch/lead2/bridge-wave-wave3d.log`). **Lead-gated ports:**
  `nr-request-claude-to-openai` 256/256 (477 Rust lines for 302 source, 93% of port lines reached,
  3 tests) and `nr-response-claude-to-openai` 147/147 (299 Rust lines for 210 source, 84% reached,
  3 tests); both exact gates passed after the last edit. `nr-response-cursor-to-openai` 88/88
  (38 Rust lines for 30 source, 78% reached, 3 tests) and `nr-response-gemini-to-openai` 97/97
  (262 Rust lines for 163 source, 88% reached, 3 tests) are also exact gated ports. **Gemini
  proof gap, ADR-035:** `response/gemini-to-openai.js:25` calls
  `storeGeminiThoughtSignature(callId, signature, sessionId, model)` when a tool call carries a
  thought signature; the bridged crate has no shared-state boundary, so `port.rs` consumes but
  does not persist it. The recording observes only returned chunks and never proves that side
  effect; its gate is exact for observable return/mutation behavior but this store needs a hand
  stateful harness and wiring before the Rust path serves Gemini tool calls. `request/openai-to-kiro.js`
  was refused by `bridge` (its export logs). Four crates were recorded again with the crypto
  preload (`--node-arg=--import=rust/testkit/crypto-global-register.mjs`: module imports and the
  global `crypto` draw from the pinned `Math.random`): `openai-to-commandcode`,
  `openai-to-gemini`, `antigravity-to-openai`, `openai-to-cursor`; two recordings of
  `openai-to-gemini` and of `antigravity-to-openai` are byte-identical. **`nr-request-openai-to-commandcode`
  stays under ADR-034**: 257 of its 275 cases embed the recorder's working directory in the
  answer (`config.workingDir`), so they cannot match a port through `diff`; it is not dispatched
  until the user decides ADR-034. Ports of the other 20 crates: open, two children at a time.
- **Wave 3e (2026-12-13 evening): the 12 `open-sse/services` files of the wave-3c list.** Ten
  are bridged and recorded through `--force` (the analyzer marks every file of that directory
  "dynamic code" even where the source does not use it): account-fallback 1228, antigravity guard
  683, capacity-adapter 600, combo 674, commandcode-models 13, empty-failover 681, model 1472,
  provider 2414, systemone-router 875, web-login-config 13 cases. Peak 0.90 GB; each test-backed
  record 67 to 72 seconds. `project-id.js` is correctly refused (three exports: void, logging,
  or clock/random state); `desearch.js` is correctly refused (`probeDesearchApiKey` takes a
  callback `fetcher`, which cannot cross the bridge). Both need an ADR-035 hand harness, not
  `bridge --force`. Wave log `~/.hermes/cache/scratch/lead2/bridge-wave-wave3e.log`. After the
  wave the shared crate is synced and gated: fmt, 278 tests and clippy all clean.
- **Port rounds of 2026-12-13 evening (two children at a time; the lead gates each returned
  crate before the next pair).** Exact gated ports since wave 3d, every line from the lead's own
  `gate-crates.sh` run: `nr-response-openai-to-antigravity` 104/104 (231 Rust lines for 128
  source, 100 percent of the port lines reached), `nr-response-ollama-to-openai` 120/120 (202
  for 134, 100 percent), `nr-response-kiro-to-openai` 100/100 (279 for 185, 96 percent),
  `nr-request-gemini-to-openai` 243/243 (310 for 157, 100 percent),
  `nr-response-commandcode-to-openai` 333/333 (290 for 183, 98 percent),
  `nr-request-openai-to-ollama` 285/285 (203 for 195, 100 percent),
  `nr-response-openai-to-claude` 183/183 (334 for 267, 100 percent),
  `nr-response-kiro-to-claude` 138/138 (409 for 285, 100 percent) and
  `nr-request-antigravity-to-openai` 251/251 (369 for 256, 100 percent),
  `nr-response-openai-responses` 323/323 (943 for 708, 99 percent; five children: the last two
  briefs were written group by group from `diff --json`, which finished it),
  `nr-providers-pricing` 1575/1575 (257 lines of Rust and a 28 KB data module for 484 source
  lines, 98 percent) and `nr-providers-capabilities` 1320/1320 (176 lines and a 48 KB data module
  for 992 source lines, 100 percent of the ported functions; its `setCatalogSource` /
  `setCustomCapsSource` state is modelled in the default, never-set form and that path is
  unproven), with the four of wave 3d above. Module data is dumped from the original module
  into `src/port/tables.json` and read through `include_str!` (PLAYBOOK): a child's hand copy of
  the capability tables came back with broken raw strings. Two of these came back unfinished from a first child and were finished by a FRESH
  child in one round with the lead's gate lines and diff groups in the brief
  (`openai-to-claude` 41/183: the `"$undefined"` marker where the source returns `null`;
  `kiro-to-claude` 130/138: string Map keys, a replaced argument buffer, a missing
  `input_json_delta` before the stop). The antigravity crate is the case for reading `covered` on every
  line: its first recording reached 55 percent and its port read `SystemTime::now()` where the
  source reads the pinned `Date.now()`; the gate was green at 88/88. Sixteen hand inputs in
  `rust/testkit/inputs/nr-response-openai-to-antigravity.jsonl`, re-recorded with the wave's
  record recipe (`record <crate> --pin-clock --inputs ... --node-arg=--import=<alias loader>`
  under an isolated `HOME`), reached 111/111 source lines and showed 102/104: the wall-clock id
  and a missing `TypeError: state.toolNameMap?.get is not a function` (a plain-object
  `toolNameMap` is a throw in the source, a value in the first port). Both fixed.
  `bash rust/testkit/gate-crates.sh` now also syncs and gates the shared crate after its last
  crate, reads the port's size against its OWN file and passes `rust/<crate>/node-args.txt` to
  the gate's held-out check (it runs the original again and needs the record's preloads).
  Pair translators still open: `request/openai-to-claude`, `request/openai-responses`,
  `response/openai-responses`, `request/openai-to-gemini` (its `crypto.randomUUID()` is
  recorded through `rust/testkit/crypto-global-register.mjs`: the port replays the id from
  `pinned::random()` exactly as `rust/testkit/crypto-random-shim.mjs` draws it),
  `request/openai-to-vertex` (imports the unported `request/openai-to-gemini`: it waits),
  `request/openai-to-cursor` (same crypto preload), `request/openai-to-commandcode` (ADR-034)
  and the hub `nr-translator-index` (ADR-037, last). Their recordings were measured before
  dispatch (share of the unit's lines reached): `response/openai-responses` 59 percent,
  `request/openai-to-cursor` 74, `request/openai-to-claude` 77, `request/openai-responses` 78,
  `request/openai-to-gemini` 90: inputs are drafted for each before its port is written.
  `formats/claude.js` (95 percent reached) waits for units it imports that had no crate: wave 3f
  (`~/.hermes/cache/scratch/lead2/wave3f.txt`) bridges `providers/capabilities.js`,
  `providers/index.js`, `config/runtimeConfig.js` and `rtk/systemInject.js` (the last also for
  `concerns/systemPrompt.js`); `utils/claudeCloaking.js` (1070 lines, 25 stubs) and
  `services/claudeThinkingStore.js` (stateful) are still unported.
  `shared/commandCodeHeaders.js` reads `process.cwd()` at module load and sits under ADR-034
  with `request/openai-to-commandcode`.
- **Ledger of 2026-12-13, 22:25 (`python3 rust/testkit/ledger.py`, read from the tool's verdict
  files): 111 crates; 83 exact, 5 exact in behavior and held only by the gate's `runtime` check
  on `nr-catalog`'s registry table, 1 failing, 17 ungated, 5 infra. Every pair translator whose
  inputs are ported is exact; the three still open are decision-bound (below).** Exact since the
  previous entry: `nr-request-openai-to-claude` 505/505 (543 for 427; the source mutates the
  caller's `body` through a native tool passed by reference: `body: &mut Value`),
  `nr-request-openai-to-cursor` 241/241 (411 for 185; crypto ids replayed from
  `pinned::random()`), `nr-utils-session-manager` 4552/4552 (265 for 271),
  `nr-request-openai-responses` 531/531 (941 for 467), `nr-request-openai-to-gemini` 810/810
  (520 for 534; uuid draws in the source's evaluation order: `requestId` before `sessionId`),
  `nr-request-openai-to-vertex` 225/225 (67 for 42), `nr-services-web-login-config` 26/26
  (function-valued table entries carried as the `{"$function": "<name>"}` marker object with real validators),
  `nr-services-commandcode-models` 13/13, `nr-utils-kiro-session-replay` 149/149 (a module-level
  ordered store as `thread_local` state, pinned clock). **`utils/sessionManager.js` was recorded
  without the crypto shim:** 4,497 of its 4,552 cases held an unpinned
  `crypto.randomUUID() + Date.now()`; re-recorded with `rust/testkit/crypto-global-register.mjs`
  (69 s, 0.92 GB) the port already written matched 4546. `bridge-wave.sh` now reads
  `rust/<crate>/node-args.txt`, so a re-record and the gate load the original the same way. **Waiting for the user's decision, not for a child:**
  `nr-utils-opencode-fingerprint` (1216 exact; 169 cases embed `process.cwd()`, `os.tmpdir()` or
  `process.platform`: ADR-034; its port is 1443 lines for 339, 4.3x: the `[[size]]` rule, or
  the data literal and the Map helpers move into a data module and nr-jsw), the five
  `catalog-runtime` crates (`nr-concerns-param-support`, `nr-concerns-thinking-unified`,
  `nr-formats-gemini`, `nr-shared-cline-envelope`, `nr-utils-gemini-long-decode`: behavior N/N,
  `runtime` check refused because `nr-catalog` embeds `provider_registry.normalized.json`:
  the PROVIDERS registry is data, its port form is undecided; `providers/index.js` exports no
  functions and cannot be bridged).
- **Wave C (the translator engine) started 2026-12-12 under ADR-031: one bridged crate per
  source file.** `rust/PLAYBOOK.md` is the procedure every implementation agent follows (hard
  limits, the `diff` / `gate` loop, the rules of the port, the report format). The lead bridges
  and records with `bash rust/testkit/bridge-wave.sh <list-file>` (each line: source file, crate
  name, an optional keep reason; generated cases plus every call the vitest suite makes, under an
  isolated HOME; the real-provider tests, `embeddings.cloud.test.js` and
  `xai-oauth-service.test.js` (it calls a live token endpoint) are excluded; about 50 s a crate).
  Order: wave 1 `rust/testkit/wave1.txt` style lists live in scratch `lead2/` — the twelve
  `concerns` files that need only constants; wave 2 `reasoning`, `systemPrompt`,
  `thinkingUnified`, the five `formats` files, and the utils and stores the translators import;
  then `formats/claude.js`; then the request and response translators; then `translator/index.js`.
  A file is ported after the files it imports: a cross-file dependency is a Cargo path
  dependency on the other crate's `port` module (`rust-anything refresh` keeps the line).
  State per file is in the file table under Wave C in `MAP.md`. Pilot children of 2026-12-12:
  `nr-jsw` (shared JS semantics, extracted), `nr-xlate-consts` (generated constants + harness
  `rust/testkit/c1-consts-diff.mjs`), `nr-concerns-finish-reason` (the first ported file).
  **Correction of the same day (ADR-032):** `rust-anything gate` refuses a bridged crate that
  depends on another bridged crate (its `build.rs`), and the generator had two gaps: its binary
  wire could not carry a `Map`/`Set` answer, and a linked bridged dependency shadowed the wire
  init. Three lead scripts now repair generated files and the dependency path:
  `rust/testkit/revive-wire-markers.sh` and `rust/testkit/unique-wire-names.sh` (after every
  bridge and every refresh; `bridge-wave.sh` runs them), and `rust/testkit/sync-shared-ports.sh
  sync <crates>` / `check` (the plain crate `rust/nr-xlate-shared` holds byte-identical copies of
  gated ports; a dependent calls `nr_xlate_shared::concerns_finish_reason::from_open_ai_finish`).
  A port of a function that mutates its argument returns a `serde_json::Value` (a `bool` trips a
  clippy lint in the generated wrapper). The provider registry artifact moved to
  `rust/nr-catalog/data/` (a dependency may not include a file from outside its crate).
  `open-sse/rtk/systemInject.js` returns nothing, so `bridge` refuses it: it needs its own
  differential harness before `concerns/systemPrompt.js` can be ported. `open-sse/services/` is
  flagged blocked by `analyze`; `bridge --force` works for the files whose exports return values.
  The lead's checks: `bash rust/testkit/gate-crates.sh <crate>...` (one line per crate from
  `gate --json`), `python3 rust/testkit/diff-groups.py <diff --json file>` (one example per
  distinct difference for a continue round).
  **Gated bridged crates at the last checkpoint (lead's own `gate-crates.sh` runs):** concerns
  `finish-reason` 206, `chunk` 343, `json` 255, `message` 194, `thinking` 65, `usage` 159,
  `tool-call` 2747, `modality` 320, `image` 135, `claude-message` 21, `param-support` 286
  (ADR-033), formats `max-tokens` 358, `openai` 1002, `responses-api` 470, `formats` 91,
  providers `model-helpers` 218, utils `claude-signature` 27, concerns `kiro-conversation` 558
  (held-out 42 fresh inputs, lead's own pass after three child rounds: 232, 517, 530, 558): the
  twelve concern files of wave 1 are gated. In flight: `gemini` (704 of 754), `thinking-unified`,
  `opencode-fingerprint`.
  **Lead rule from that file:** when two child rounds in a row leave the same function short,
  stop delegating it. Read the source top to bottom and port it yourself in one
  statement-by-statement pass; the three stalled rounds had each rebuilt the function from the
  diff examples instead of the source. Two transport facts made the last 28 cases fail (both now
  in `PLAYBOOK.md` section 3): an `Option<Value>` parameter collapses `null` into `undefined`,
  and an assigned `undefined` keeps its key in the recorded answer.
  **Lead rule on shared crates:** a task that regenerates a shared crate (`nr-xlate-consts`,
  `nr-catalog` data, `nr-jsw`) never runs while port tasks that depend on it are in flight: on
  2026-12-12 the constants regeneration broke the build of two porting agents for some minutes
  (they stopped at "a pre-existing compile error"). Regenerate, verify, then dispatch.
  **Wave 2 state (lead's own gate lines):** `nr-formats-gemini` 754/754 (ADR-033),
  `nr-concerns-reasoning` 151/151, `nr-concerns-thinking-unified` 4321/4321 with 50 fresh
  held-out inputs matching (ADR-033): the lead rewrote its `apply.rs` from the source's lines 26
  to 486 after three child rounds stalled at 4190. That port needed two fields of the original's
  `PROVIDERS` table the catalog did not carry: `nr-catalog` now holds each provider's
  `thinkingFormat` (12 providers) and `transports` (14 providers: id, format, thinkingFormat
  only), proved by `rust/testkit/d1-transports-diff.mjs` (`providers: 149 of 149 equal`, run
  from `rust/testkit` with `--import ./d1-loader-register.mjs` and `RUSTUP_HOME` kept); the
  capabilities proof still prints `PASS 37345/37345 byte-exact`. Three crates now sit under
  ADR-033: `param-support`, `formats-gemini`, `concerns-thinking-unified`.
  **Wave 3 state (lead's own gate lines, 2026-12-12 evening):** 60 bridged crates at full
  behavior: 55 clean and 5 under ADR-033 (`param-support`, `formats-gemini`,
  `concerns-thinking-unified`, `shared/cline-envelope`, `utils/gemini-long-decode`).
  `nr-xlate-shared` holds 63 modules, 278 tests. Proof strength is NOT one number (ADR-035):
  the gate line prints how much of the ported functions the recording ran. Five crates are at
  `N/N` on a THIN recording the value recorder cannot extend (a stream adapter, a closure
  factory, a regex parameter): `utils/ollama-transform`, `utils/codebuddy-stream`,
  `utils/request-logger`, `utils/tag-blocks`, `utils/gemini-long-decode` (its three async
  functions): each needs a byte-level harness. `utils/session-manager` is not ported (random
  UUIDs and module state, ADR-034) and `utils/opencode-fingerprint` waits for ADR-034.
  What the measure found on 2026-12-12: `translator/deepseekWebTools` had passed 326 of 326
  with its parser answered by a call into another crate (now the source's own parser, 515 of
  515 after four child rounds, 77 percent of the ported lines run); `translator/webTools` had
  two functions without their main branch (rewritten by the lead, 804 of 804, 97 percent); four
  crates deleted keys with serde_json's `remove`, which moves the last key into the freed place
  (fixed with `shift_remove`, regression tests in three of them).
  Not done: `translator/index` (its recording is the composition proof of every translator:
  1266 calls captured; the record spent 105 minutes in its fingerprint pass on 2026-12-12 and
  was then killed with SIGKILL, exit 137, before it wrote its cases: three attempts, none
  finished), and the 34 request and response translators and services still to be recorded.
  **What the evening showed about those files (replan before the next wave):** (1) a translator
  file that only registers itself (`register(...)` at import) captures ZERO calls from the test
  suite, and its generated cases are empty too: `record --from-tests` on
  `request/antigravity-to-openai.js` ran 63 minutes and wrote nothing; (2) the bridge refuses a
  file whose every export logs with `console.error` (`request/claude-to-kiro.js`: "the recording
  only compares return values, not output"); (3) each such record costs about an hour because the
  fingerprint pass parses the whole translator tree for every case (the file imports
  `../index.js`). So the per-file recording of a translator needs hand-picked inputs
  (`record --inputs`, realistic request bodies and chunks per pair, about 30 per file: a minute
  each), and a file whose exports log needs a decision on logging (out of the differential
  contract, or a harness that compares the log lines too). The lead stopped the wave after
  these findings by emptying its list file (`wave3c.txt`; the full list is
  `wave3c-full-copy.txt`); the record in flight was left to end on its own.
  Build output: ONE directory for every crate, `rust/target`, through `CARGO_TARGET_DIR` (set in
  `rust/testkit/gate-crates.sh`, in the lead's bridge script and in the playbook). A directory per
  crate had grown to 23 GB and filled the disk on 2026-12-12; the old `rust/*/target` directories
  were left in place for the user to approve removing. `rust/testkit/unmut-unused-after.sh`
  repairs a `mut` the generator puts on an empty `after` map (clippy `unused_mut`).
  Lead tools beside the gate: `coverage-of-ported.py` (what the recording ran),
  `shorten-raw-strings.py` and its inverse `join-raw-strings.py` (a long regex literal becomes
  `concat!`), `diff-groups.py` (the mismatches of a diff by group), `inputs/` (generators of
  hand-picked inputs for THIN recordings).
  `nr-utils-opencode-fingerprint` 1220 of 1385: the lead ported the file
  statement by statement after three child rounds stalled at 877 (33 unit tests). Its 165
  remaining cases embed the recorder's working directory in the answer (ADR-034, proposed); its
  gate also reports `size` 4.3x (tests and the verbatim definitions table counted), which only the
  user can allow with a `[[size]]` decision. `takeRenamedToolNames` answers `null` always: the
  source keeps its state in a WeakMap keyed by the body object, which the Rust pipeline must
  carry as an explicit field instead (an obligation for the lift).
  **Transport facts learned on these crates (all in `PLAYBOOK.md`):** a `Map` returned under a
  typed wire schema needs `revive-wire-markers.sh`'s second rule (a bare `return t`); a void
  function answers the undefined marker, not `null`; an `Option<Value>` parameter collapses
  `null` into `undefined`; a `bool` return trips clippy in the generated wrapper.
  **Random and environment (found 2026-12-12):** `rust-anything` pins `Date` and `Math.random`
  but not `crypto.randomUUID` / `randomBytes`, so a recorded answer holding a random UUID cannot
  be matched (sessionManager: 4,125 distinct UUIDs). `rust/testkit/crypto-random-register.mjs`
  (a Node preload: `--node-arg=--import=<abs path>` on `record`) routes every `crypto` import to
  a shim that draws those bytes from the pinned `Math.random`; two recordings then agree. What a
  preload cannot fix: an answer holding `process.cwd()` (the recorder's own temp directory) or
  module state. Such functions (`buildCommandCodeHeaders`, the session manager's id functions,
  the thinking store) are proved by a hand harness instead, with the working directory, the
  clock and the random draws passed in on both sides (the pattern of `b1-json-diff.mjs`).
- **INCIDENT 2026-12-12: the real `~/.9router` database was opened by the front door and is
  corrupt. Reported to the user the same day; nothing under `~/.9router` was written, moved or
  repaired by the port's agents after the finding (every check ran on copies under
  `~/.hermes/cache/scratch/lead/incident/`).** Facts: `~/.9router/db/data.sqlite` (37 MB) fails
  `PRAGMA integrity_check` (`btreeInitPage() returns error code 11`, `Child page depth differs`)
  in `usageHistory` (root page 28), its indexes (31-33) and `usageDaily` (34); readable:
  `providerConnections` 11 rows, `apiKeys` 1, `settings` 1, `kv` 69, `combos` 4,
  `providerNodes` 1, `requestDetails` 27; `_meta` cannot be stepped. The file is held open by
  `com.apple.Virtualization.VirtualMachine` (a VM, the user's real server most likely runs
  there). Cause: the Node child of every replay got a fresh sandbox (record-launcher.mjs), but
  the front door's OWN database (unit A3c, wired 2026-12-12) fell back to the original's default
  data dir because `rust-anything app replay` passes no `DATA_DIR` to the front door; the lead's
  two replays after A3c and three of the B1 child's launches opened the real file that way. A
  second writer without working locks across the VM boundary is the most likely mechanism (not
  proven). Fix in the tree: `Database::start()` refuses to open anything without `DATA_DIR`
  (`ERR_DATA_DIR_UNSET`, unit test); unit J3 decides the production default. From now on every
  replay launches the front door through an isolated launcher with a fresh HOME and DATA_DIR,
  never the bare binary. The child's copies of the real database still lie in scratch
  (`b1-real-copy/`, `b1-real-copy2/`): they hold real credentials and are the user's to delete.
  Recovery material: `incident/recovered.sqlite` (`.recover` of a copy, `quick_check` ok,
  `usageHistory` 73768 rows plus 86350 rows in `lost_and_found`, `_meta` empty) and the user's
  own intact backup `~/.9router/db/backups/schema-1-to-2-0.5.104-20261016-065158/` (2026-10-16).
- **The isolated launcher exists since 2026-12-12 (lead): `rust/testkit/front-door-launcher.mjs`.**
  It is the ONLY way the front door is started under test. It makes a fresh `HOME` and `DATA_DIR`
  under `rust/testkit/.scratch/front-door/` from the seed template, sets the test secrets and the
  mock seam, starts the mock upstream, and starts the Node original on the SAME data directory
  (`FRONT_DOOR_SHARED_SANDBOX=1`: `record-launcher.mjs` keeps the HOME and DATA_DIR it is given),
  so a Rust route sees the state the original wrote (ADR-030: one SQLite file, the Rust side
  first). Four guards, each proved live: the sandbox lies under the testkit scratch root; a
  binary that lacks the `ERR_DATA_DIR_UNSET` refusal is never started (a `grep -c` on the binary:
  rebuild, then it passes); a shared sandbox outside the scratch root makes the Node launcher
  exit 2 before it starts anything; the environment handed to the front door never names the
  real home. Replay command, from the repo root with Node v24.19.0 first in `PATH`:
  `rust-anything app replay . --build "node /Users/honnguyen/Workspace/9router/rust/testkit/front-door-launcher.mjs"`.
  `rust-anything app wire` replays on its own unless it gets `--no-check`: always pass
  `--skip-gate --no-check` and replay by hand. After every replay run
  `pgrep -fl 'record-launcher|next-server|mock-upstream'`: a line there is an orphan to stop by
  its literal pid (two orphans of earlier sessions were found and stopped on 2026-12-12).
- **B1 app glue proved 2026-12-12:** `rust/app/src/units/nr_auth.rs` serves the four auth
  routes from the front door's database handle (details in the B1 row of `MAP.md`). Evidence:
  replay through the isolated launcher 260/260 at 91.9 % fallback (239/260); kill switch
  `RUST_ANYTHING_UNIT_NR_AUTH` (value: original) 260/260 at 98.5 % (256/260); `rust/app` 19 tests,
  fmt, clippy, build clean. Review notes: the glue falls back whenever it cannot build the
  original's inputs (no `Host` header, unreadable body, no secret, a guard decision other than
  `Next`); `validateApiKey` for a request that carries an API key runs on the async worker
  (one SQLite read; move it to the blocking pool with the first route that makes it common).
- **A3 gate re-run 2026-12-12 from the real tree after the last probe edit: build OK, 29 unit
  tests, clippy OK, line length OK, 77/77 scenarios on the probe runtime and 77/77 on the
  production runtime.**
- **Append-only recording established 2026-12-11 (lead-gated after a child run):**
  `rust/testkit/append-recording.md` is the procedure (record into a scratch copy with the
  merged input file, copy only the new tool-written cases, append to `recorded`). The corpus is
  now **260 cases**: 16 auth route cases `zz-auth-*` (login: empty body, truncated JSON, `null`
  body -> 500 with V8's exact messages; number / array / missing / numeric password -> 401
  "Invalid password" (bcryptjs resolves false for a non-string password, it does not throw);
  success -> 200 with `Set-Cookie: auth_token=[..]; Path=/; Expires=[..] [..] GMT; Max-Age=86400;
  HttpOnly; SameSite=lax`; five wrong passwords -> 429 with `Retry-After: 30`; logout -> four
  deletion cookies `name=; Path=/; Expires=[..] [..] GMT`; `GET /api/settings/require-login`).
  Two normalizers were added to `rust/app-cases/rust-anything.json`: `httpdate` (the day of an
  HTTP date is wall-clock dependent; without it `zz-auth-a08-login-success` would fail at the
  next UTC midnight) and a tightened `jwt` (20+ . 10+ . 43 base64url characters). Evidence:
  `diff -rq -x replay-report.md` against the snapshot shows only the 48 new files and the
  settings file; `rust-anything app replay .` 260/260; with `NPM_REGISTRY_URL` exported,
  `--build rust/app/target/debug/record-launcher` 260/260 at 98.5 % fallback (256/260); secret
  scan clean (the scanner now accepts the `sk-fake-` fixtures of the A3 scenarios; it had been
  red since A3a without anyone gating on it).
- **B1 route cores gated 2026-12-11 (lead, after two child rounds):** `rust/nr-auth/src/routes/`
  holds `login`, `logout`, `status` and `require_login` as pure functions (typed inputs, exact
  `NextResponse.json` body text, the headers the handler sets, cookie actions with a Next-exact
  `Set-Cookie` serializer), and `rust/nr-auth/src/v8_json.rs` is `JSON.parse` with V8's error
  messages (the handlers echo them as 500 bodies). Evidence: one test replays all 16 recorded
  `zz-auth-*` cases from `rust/testkit/record-inputs-auth.jsonl` through `v8_json::parse_exact`
  and the route core, asserting status, body, `Cache-Control` / `Retry-After` and the
  `Set-Cookie` lines (wildcards included) against `rust/app-cases`; a second binds `status` to
  the recorded `auth-status` body; the JSON parser matches Node on 6439 generated and mutated
  texts (`rust/testkit/b1-json-diff.mjs`, `--selftest` exits 1, a mutated message turns it red).
  Crate gates: fmt, clippy `-D warnings`, 43 tests. Source facts pinned on the way: the route
  calls the ASYNC `bcrypt.compare` (a non-string password with a stored hash is 500
  `Illegal arguments: number, string`, a hash that is not 60 UTF-16 units resolves false);
  `isOidcConfigured` throws `(value || "").trim is not a function` for a truthy non-string
  issuer and `((intermediate value) || "").trim is not a function` for id or secret, and a falsy
  issuer short-circuits before they are read; `status` uses `String(claim || "")`, so a numeric
  claim is not an error; the `Secure` flag is `AUTH_COOKIE_SECURE === "true" ||
  x-forwarded-proto === "https"`. The corpus has no stored bcrypt hash (`hasPassword: false`),
  so that branch is proved by unit tests only until a settings-mutation recording exists.
  The database runtime these routes need is wired since A3c (2026-12-12).
- **Design gap, half closed 2026-12-11:** `rust/nr-db` linked only the PROBE runtime
  (`src/runtime.rs`: fake timers, fake process hooks, deterministic `Math.random`). It now has a
  production mode, `nr_db::runtime::install_production(Production { timers, exit })` with an
  injected `TimerDriver` (real timers, OS-random `Math.random`, microtasks drained after every
  `Driver::call`, the exit function of the application); nothing installed keeps the probe
  behaviour byte for byte. Gated after a lead review fix (no foreign code runs while the
  production lock is held): full A3 gate green.
- **A3c, the production runtime wired into the front door: proved 2026-12-12 (ADR-030,
  architect-accepted and reversible; not yet confirmed by the user).** `rust/app/src/db.rs`:
  `TokioTimers` (a `TimerDriver` on tokio: sleep, then the callback on the blocking pool, a
  per-timer cancel flag), one shared `Database` handle (`install_production` once, `nr_db::init`
  with `SystemClock`, `OsRandom`, `UuidCrate`, `ProcessEnv`, `todo!` placeholders for the API-key
  generator (B1) and pricing (D1), the request-details exit hooks, the 60 s WAL checkpoint task),
  `signal` (SIGINT / SIGTERM → the adapter's hooks: last checkpoint, close, exit 0 → the
  application's exit function), `before_exit`, `application_exit`. `main.rs` opens the database
  BEFORE it starts the Node original and shares the handle as an axum extension; a route of a
  later unit extracts `Extension<Option<Arc<Database>>>` and calls `call(name, args)` or
  `run(|ctx| ...)`, which drain the microtasks after the call. No route uses it yet.
  Evidence: `bash rust/testkit/a3-full-gate.sh` → build OK, 29 unit tests, clippy and line
  length clean, **77/77 scenarios on the probe runtime and 77/77 on the production runtime**
  (`a3-diff.mjs --runtime production`); `rust/app` fmt, clippy, build clean, **13 tests**;
  front-door replay with the final binary **260/260, fallback 98.5 % (256/260)**; by hand in a
  sandbox: `[DB] front door opened … (driver sqlx)` on stderr before the Node original starts,
  `/api/health` in 1 s, SIGTERM → exit code 0 in 250 ms, WAL checkpointed into the main file,
  no child left. The SIGINT wait path is covered by a unit test on the decision only.
  `Production` now carries the production `random` source too (`os_math_random` for the app),
  `Adapter::CHECKPOINT_INTERVAL_MS` is 60 000 as in the original's adapters, and
  `js::local_utc_offset_secs` feeds `utc_offset_secs`.
- **Phase 0 is complete.** Decisions are written, research is done, the original is measured,
  the testkit exists, 242 HTTP cases are recorded, and the Rust front door replays them
  (242/242, fallback rate 100 %: the original still answers everything).
- **Wave A is in progress** (a checkpoint after each unit, ADR-011):
  - A1 constants and env contract: gated 2026-12-10 (`rust/nr-config`, 3,794 recorded cases).
  - A2 data dir, paths, machine id: proved 2026-12-10 (`rust/nr-paths`, `a2-diff.mjs` 64/64).
  - A3a SQLite layer, part 1: proved 2026-12-11 (`rust/nr-db`, ADR-026): build, 16 Rust tests,
    clippy clean and 73/73 scenarios of `a3-diff.mjs` against the original, all from one command,
    `bash rust/testkit/a3-full-gate.sh`. Not wired into `rust/app` yet.
  - A3b SQLite layer, part 2: proved 2026-12-11 (`repos/usageRepo.js`,
    `repos/requestDetailsRepo.js`, and the deterministic timer / process runtime of the probe).
    Same gate from the real tree: build OK, 26 Rust tests, clippy clean, 130-column gate clean,
    **77/77 scenarios**. New contracts: `repo-usage`, `repo-request-details`,
    `repo-usage-day-shapes` (day summaries a damaged database can hold: the port must fail
    exactly where V8 does and never panic). Wired into `rust/app` by A3c (2026-12-12).
    Checkpoint accepted by the user 2026-12-11.
  - A3c SQLite layer, part 3, the production runtime in the front door: proved 2026-12-12
    (ADR-030). Gate: 29 unit tests, 77/77 scenarios on the probe runtime AND 77/77 on the
    production runtime; `rust/app` 13 tests; replay 260/260 at 98.5 % fallback.
- **B3 slice 1 is proved; checkpoint pending.** `rust/nr-edge` ports health, init and version
  route logic. `rust/app` wires `GET`/`OPTIONS /api/health`, `GET /api/init` and
  `GET /api/version`; the real front door replay is **244/244** at **98.4 % fallback**
  (240/244), and `RUST_ANYTHING_UNIT_NR_EDGE=original` returns it to 100 % fallback with the
  same 244/244. `nr-edge` has 8 tests; both crates build, format and clippy clean.
- **Continuous authorization (ADR-029):** the user directed the port to continue through every
  mapped feature without checkpoint pauses. Keep evidence per unit; stop only on an ADR-016
  evidence gap, a security/public-behavior decision, credentials, or a capability wall.
- **B2 proved:** `rust/app/src/peer.rs` normalizes untrusted peer/forwarding headers before every
  Rust route and Node fallback. App static gates pass; replay is 244/244 at 98.4 % fallback. It
  intentionally does not implement custom-server's h2c downgrade; the source has no test/case for
  it, so it remains a compatibility obligation.
- **B1 foundation proved:** `rust/nr-auth` has 14 verified JWT/secret/cookie/password/limiter
  tests (jose-probe-verified expiry boundary and payload key order, alg-only header, secret-file
  permissions, bcryptjs-exact password verification with redacted salt errors, limiter
  boundaries). jose reads the clock twice (`setIssuedAt()`, then `"24h"` from the wall clock), so
  the original can emit `exp - iat = 86401` across a second boundary; the port uses one read.
  The password routes and dashboard guard still need recorded HTTP cases and B2 context.
- **B1 guard decision core proved:** `rust/nr-auth/src/guard.rs` mirrors `src/dashboardGuard.js`
  `proxy(request)` (path tables, gate order, peer-proof local rule, API-key extraction, dashboard
  settings quirks) with WHATWG URL semantics from the `url` crate. Proof (158 scenarios, 11
  settings states, byte-identical), from `rust/testkit`: `node --import ./b1-loader-register.mjs
  b1-guard-diff.mjs node <scratch>`, then for each S1..S11 `DATA_DIR=<scratch>/S<n>/data cargo run
  --quiet --manifest-path ../nr-auth/Cargo.toml --example b1_guard_probe -- <scratch> --state S<n>`,
  then `node b1-guard-diff.mjs compare <scratch>`. Not wired into `rust/app`.
- **D1 stage 1 and the static-fallback slice of stage 2 proved:** `rust/tools/generate-provider-registry.mjs`
  emits a deterministic safe artifact (149 providers, 1,389 models, 228 aliases, 156 hashed source files);
  `nr-catalog` reproduces the zero-connection static fallback of `buildModelsList(['llm'])` byte-for-byte,
  970/970 models (7 tests). Proof: from `rust/testkit` run `node --import ./d1-loader-register.mjs
  d1-static-models.mjs` (`a3-loader-register.mjs` lacks the `@/models` directory hook). It is not
  `/v1/models` parity: DB connections, combos, custom/disabled models, capability fallback, thinking
  levels, key access and dynamic catalogs still decide the real response.
- **D1 stage 3a/3b proved (2026-12-11):** the artifact also carries `uiProviders`, `thinkingLevels` and
  `capabilitiesById` (generator now needs the d1 loader hooks: from `rust/testkit`,
  `node --import ./d1-loader-register.mjs ../tools/generate-provider-registry.mjs [out.json]`).
  `nr-catalog/src/connection.rs` ports the connection-driven per-provider path for static-resolvable
  inputs with a typed `Unsupported` boundary (compatible providers, azure pooling, combos, ids that
  need the pattern-capability resolver). Proof: from `rust/testkit`,
  `node --import ./d1-loader-register.mjs d1-connection-models.mjs` -> 17 cases: 13 byte-exact,
  4 unsupported with the expected reasons, 0 mismatches (network blocked). 27 tests.
  WIRING RULE: the app glue must pass `LiveResolverPolicy::Unsupported` (strict). `OfflineFallback`
  is byte-exact only against an OFFLINE original (its resolver catch keeps static ids); online, the
  original returns a live catalog the port cannot produce yet, so those requests must fall back.
- **Before touching `rust/nr-db`:** the contract scenarios in `rust/testkit/a3-scenarios/` and
  `a3-diff.mjs` are read-only for porting agents (fix the port, never the scenario);
  `rust/testkit/a3-isolate.sh <name> create | build | run | publish` gives an agent a private
  build copy; `a3-debug-run.mjs`, `a3-debug-clock.mjs` and `a3-isolate.sh <name> node <scenario>`
  show what the original really does.
- **Pitfalls met under A3b:**
  - The harness is pinned to Node v24.19.0 (`PATH` line of `a3-full-gate.sh` and
    `a3-isolate.sh`). With Node 26 the loader's `module.register()` prints a DEP0205 warning
    that lands in the Node trace as a `console.error` line and shifts every line after it.
  - The probe of a private copy is `$(dirname "$(a3-isolate.sh <name> where)")/target/debug/examples/probe`,
    built by `a3-isolate.sh <name> build` only. A probe that only `cargo test` produced under
    `<copy>/target` failed both repository contracts once (2026-12-11 12:2x); cause not
    investigated, the isolate-built probe of the same sources passes.
  - `a3-debug-clock.mjs --seq` flags two naming artifacts that are not behaviour differences
    (the read counts and order are identical): a `Math.random()` drawn inside the adapter's
    generic `transaction` is named after its caller in a Rust backtrace where Node names it
    `Object.transaction`; and the id generator of requestDetailsRepo.js:102 is anonymous in
    Node, so its clock reads print a file location.
- **A3c pitfalls (2026-12-12):**
  - `tokio::time::interval_at` starts when the task is first polled. A paused-time test must
    `yield_now().await` once after spawning, before it moves the clock, or the first tick lands
    one period late (a child's test passed by scheduling luck).
  - The production runtime is installed once per process. A test that calls `process_exit`
    after another test installed production WITHOUT an exit handler ends the whole test binary
    (`std::process::exit`): register a recording handler first, and serialize the tests on one
    static lock, as the `nr-db` runtime tests do.
  - The blocking pool is real time: under `start_paused` a `spawn_blocking` callback is not
    scheduled nor awaited by virtual time. Poll for its effect with a real deadline (yields plus
    a 1 ms sleep), never with a fixed number of yields.
  - A foreground command that kills a pid taken from `$(pgrep ...)` sits on an approval prompt
    for 5 minutes and is then refused ("do not retry, do not attempt the same outcome by another
    command"): the test server stays running until the user stops it. For a life-cycle check
    start the server with `terminal(background=true)` and use its literal pid; `kill -TERM
    <literal pid>` was auto-approved once, a `kill -INT` with a `pgrep` expansion was not.
- **B3 recording / replay pitfalls:**
  - The npm test seam is `NPM_REGISTRY_URL=http://127.0.0.1:20240/npm`. The original only sees
    it through `NODE_OPTIONS=--import=rust/testkit/npm-registry-stub.mjs`; the Rust binary
    inherits it. If `/api/version` returns `latestVersion:null`, first `curl` the mock route.
    `record-launcher` reuses a port-20240 process left by an older run, which can lack that route.
  - `app record` regenerates every semantic trap when an extra input changes its enumeration.
    It generated 112 unwanted trap case names while adding OPTIONS. The surviving `init` and
    `health-options` files are generated artifacts and both replays pass, but the `recorded` list
    was reconciled manually. Do not repeat this: identify a supported append-only recording path
    before adding another case.
  - `app replay .` is the original baseline. Pass `--build rust/app/target/debug/record-launcher`
    to measure the Rust front door and its fallback rate.
  - B2 uses `getrandom`, not `/dev/urandom`, and source-compatible `x-9r-via-proxy: 1` (not
    `true`). Its actual Axum middleware test passes a `ConnectInfo<SocketAddr>` through the layer;
    pure header tests alone do not prove layer placement.

## Read first

| File | What it holds |
|---|---|
| `MAP.md` | The plan: waves, units, who claimed what, open questions |
| `DECISIONS.md` | ADR-001 to ADR-030 (the index with each status is in `MAP.md`) |
| `RULES.md` | Behaviour the port must keep exactly (`rust-anything rules .`) |
| `GLOSSARY.md` | Domain terms and their Rust names |
| `PORT_MAP.md` | Measured state of the crates (generated by `rust-anything map --write`) |
| `research/` | TLS impersonation and browser engines, security integrations, dashboard embedding |
| `bench/README.md` | Baseline numbers of the original and what they mean |
| `testkit/README.md` | How to start, seed and drive the original in isolation |

## Commands

Node must be v24.19.0: `export PATH=$HOME/.nvm/versions/node/v24.19.0/bin:$PATH`.

```sh
node rust/testkit/smoke.mjs                 # 9 checks: the harness can drive the gateway
rust/bench/bench.sh                         # full baseline, about 6 minutes
rust-anything app replay . \
  --build "node /Users/honnguyen/Workspace/9router/rust/testkit/front-door-launcher.mjs"
                                            # the front door in its sandbox, about 60 s; NEVER the bare binary
rust-anything app replay .                  # replay against the original
rust-anything app record . --http --inputs rust/testkit/record-inputs.jsonl \
  --ready 'GET /api/health' --timeout 120 --normalize timestamps --normalize uuids \
  --db-dump 'node /Users/honnguyen/Workspace/9router/rust/testkit/dump-state.mjs' \
  -- node /Users/honnguyen/Workspace/9router/rust/testkit/record-launcher.mjs
node rust/testkit/scan-secrets.mjs --selftest
node rust/testkit/scan-secrets.mjs rust/testkit rust/app-cases rust/bench
```

## Cautions

- Never touch the real `~/.9router`; every run uses the testkit (temporary `HOME`, `DATA_DIR`).
- Never ports 20127 or 20128 on this machine (20128 is an SSH port forward). Never sudo.
- Nothing is waived or attested: `obligations waive` and `obligations attest` are the user's
  decisions, item by item.
- `rust/app` listens on `127.0.0.1` unless `HOST` is set (ADR-021): it fronts a test instance.
- The crate and binary are still called `record-launcher` (taken from the launcher's name);
  rename to `9router` at the lift.
- `rust/testkit/.scratch/` is git-ignored and rebuildable (`REBUILD_TEMPLATE=1` rebuilds the
  seed template). `node_modules/` and `.next/` are local build artifacts, not committed.
- `rust/app/target/` is 300 MB of build output, git-ignored by `rust/app/.gitignore`.

## State facts a new session needs

- Reference commit `4dc4d3d2` (v0.5.131). Original built with Node 24.19.0; the SQLite driver
  in use is `node:sqlite`.
- The gateway appends a `created` timestamp to chat responses, so three recorded cases carry a
  timestamp value wildcard: `chat-json`, `chat-stream`, `responses-stream`. No `order` noise,
  no `...` line wildcards.
- Obligations ledger (first look, `app-cases/obligations-first-look.txt`): 3761 exports, 136
  environment variables, 902 error paths; almost none has a recorded unit case yet.
- The user's checkpoint rule: stop after each unit until Wave A is done, then after each wave.
