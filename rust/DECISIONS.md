# DECISIONS.md — architecture decision records for the Rust port

Source of truth for the port. One section per decision, numbered in order, never renumbered.
A changed decision gets a new ADR that supersedes the old one.

- ADR-001 to ADR-011: the user's answers to the round-1 questions on 2026-12-10 ("yes for all").
- ADR-012 to ADR-020: proposed by the architect; to be confirmed at the Phase 0 checkpoint.

## ADR-001: One Rust binary through the whole-app lift workflow
Status: accepted (2026-12-10)
Context: the user wants the Node.js runtime gone from the deployment, lower memory and CPU, and the existing React dashboard kept.
Decision: port with the rust-anything whole-app workflow. An Axum front door owns the entry point first and hands unported routes to the Node original; units move one at a time; `app lift` removes the fallback at the end. The dashboard stays React, built once at build time and embedded.
Consequences: Node is still required until the lift, and still required at build time afterwards. The original repository stays in place as the reference implementation.

## ADR-002: Reference implementation is frozen at v0.5.131
Status: accepted (2026-12-10)
Context: upstream changes about 136 commits a month (151 `open-sse/` files changed in the last 30 days).
Decision: the reference is tag `v0.5.131`, commit `4dc4d3d2`. Ported behaviour is compared against that commit. At each checkpoint run `rust-anything map` and `app drift`; upstream changes are brought in as a resync, not followed continuously.
Consequences: the Rust app matches v0.5.131, not master, until a resync. Each resync is a planned step with its own replay.

## ADR-003: Equivalence bar
Status: accepted (2026-12-10)
Context: responses carry timestamps, request ids and JSON objects whose key order is not part of any contract.
Decision: client responses match after normalizing ids, timestamps and JSON key order ("equal after normalizing"). The bodies and headers sent to upstream providers must match byte for byte after the same normalization. Noise is normalized in the recorded case, never in the port. Status codes and error shapes are part of the contract.
Consequences: no float tolerance is needed unless a unit turns out to be numeric; that would need the user's number.

## ADR-004: First lift is the core; the rest follows
Status: accepted (2026-12-10)
Context: the full port is about 40–57 engineer-weeks.
Decision: first lift = gateway core (translator, registry, streams, RTK, default executor, chatCore, combos, account fallback), DB, auth and middleware, the embedded dashboard, the management API those need, OAuth for the HTTP-only providers, launcher and tray. Peripheral features stay on the Node fallback until their wave. Features the user defers (ADR-006) must be waived by the user at lift time, each with a reason.
Consequences: a usable pure-Rust binary arrives earlier; MITM, tunnel and the browser providers may still need Node for a while.

## ADR-005: pxpipe stays an optional external process
Status: accepted (2026-12-10)
Context: pxpipe runs `npm install` at runtime by design (`src/lib/pxpipe/install.js`).
Decision: the Rust app keeps pxpipe as an optional external process started the same way. It needs Node on the operator's machine only when the user enables it. It is never embedded.
Consequences: "no Node runtime" holds for the default deployment; enabling pxpipe opts into Node.

## ADR-006: Browser providers are out of the first lift
Status: accepted (2026-12-10)
Context: chatgpt-web, gemini-web, muse-web, deepseek-web, perplexity-web, grok-web, web login and the browser pool drive a real browser through Playwright (`open-sse/services/browserPool.js`, `lazyRuntime.js`).
Decision: leave them out of the first lift and revisit after the core is done, behind an optional `browser` cargo feature. A browser-session trait is the boundary; no browser code runs in the default binary.
Consequences: those providers still need Node until the feature exists. Their routes and obligations are waived at lift time by the user, one by one.

## ADR-007: SSE contract
Status: accepted (2026-12-10)
Context: chunk boundaries depend on the HTTP stack and are not observable as a contract by clients.
Decision: the contract is the event sequence and content. Chunk boundaries are not contractual. Flush per upstream chunk, with no added buffering. Heartbeat/keep-alive behaviour stays as recorded.
Consequences: replay compares normalized SSE events; streaming tests check flush timing, not byte boundaries.

## ADR-008: Optional heavy parts sit behind cargo features
Status: accepted (2026-12-10)
Context: SAML, AWS profile/SSO login, MITM and browser TLS impersonation pull native libraries or large SDKs.
Decision: `saml`, `aws-sso`, `mitm` are cargo features, off by default. `tray` and `tunnel` are on by default.
Consequences: the default binary is smaller and builds without a C toolchain beyond SQLite's; enabling a feature is an explicit operator choice.

## ADR-009: Browser TLS impersonation through `wreq`, feature-gated
Status: accepted (2026-12-10)
Context: the Claude, Grok and OpenCode clients impersonate a browser TLS fingerprint through `wreq-js`, which wraps the Rust `wreq` engine (BoringSSL).
Decision: add `wreq` behind the `tls-impersonate` feature. `reqwest` stays the default transport. Providers talk to an internal transport trait and never see `reqwest` or `wreq` types. Without the feature those clients behave as the original does when wreq-js is not loaded.
Consequences: two TLS stacks only when the feature is on; a native build toolchain is required for that feature; more build targets to verify.

## ADR-010: The Rust binary replaces the npm launcher at cutover
Status: accepted (2026-12-10)
Context: `cli/` is a separate npm package (`9router`) that installs and starts the server and manages the tray.
Decision: at cutover the Rust binary owns the launcher subcommands and the tray. The npm package stays only as a thin installer that downloads the binary.
Consequences: `cli/` is ported as launcher logic inside `rust/app`; its menus and prompts are part of the recorded CLI cases.

## ADR-011: Checkpoints
Status: accepted (2026-12-10)
Context: the user wants to approve progress in step.
Decision: stop for the user's go-ahead after each unit until the first wave (Wave A) is done; after that, stop after every wave.
Consequences: each stop reports units done, gate results, replay results, fallback rate, what is left and the blocker count from `obligations --check`.

## ADR-029: Continuous implementation authorization
Status: accepted by the user (2026-12-11)
Context: the user directed the port to continue until every feature is covered. The checkpoint pauses of ADR-011 would otherwise block work after B3 slice 1.
Decision: continue through every mapped unit without asking for a checkpoint approval. Still stop immediately for a requirement that cannot be derived from source, tests or sanitized captures (ADR-016), an irreversible security decision, a missing credential, an external capability wall, or a user decision that changes public behavior.
Consequences: each completed unit still records its evidence in `MAP.md` and `HANDOFF.md`; no unit is claimed complete without its final gate and app replay. The final lift and production cutover remain user decisions.

## ADR-012: Stack and crate versions
Status: accepted (2026-12-10)
Context: the stack is fixed by the user: Axum, Tokio, Reqwest, Serde, SQLx with SQLite, Tower, Tracing, Rust Embed.
Decision: axum 0.8, tokio 1, reqwest 0.13, serde/serde_json, sqlx 0.9 (sqlite), tower, tower-http 0.7, tracing + tracing-subscriber, rust-embed 8. Supporting crates, each checked on crates.io on 2026-12-10: jsonwebtoken 12, bcrypt 0.19, indexmap 2, fancy-regex 0.21, machine-uid 0.6, uuid, jsonschema 0.65. Exact pins live in `Cargo.lock`; the installed toolchain is rustc 1.100.1.
Consequences: reqwest 0.13's default TLS feature set must be confirmed at scaffold; yaml and date-handling crates are chosen when the unit that needs them is ported (see research).

## ADR-013: SQLx with runtime queries and the original's schema sync
Status: accepted (2026-12-10)
Context: `src/lib/db/schema.js` declares the schema in code; at boot the original creates missing tables, adds missing columns with `ALTER TABLE ADD COLUMN`, takes a backup when `SCHEMA_VERSION` rises, and imports legacy JSON once behind a marker file. Three drivers (bun:sqlite, better-sqlite3, node:sqlite, sql.js) write the same files.
Decision: use SQLx with runtime queries (`sqlx::query` plus runtime row mapping), not compile-time `query!` macros. The DDL is generated from the ported `TABLES` definition so both implementations produce identical schemas. The WAL pragmas, the backup step and the legacy import keep their behaviour. Round-trip tests open real Node-written database files in Rust and Rust-written files in Node.
Consequences: no compile-time SQL checking for this layer; correctness rests on the round-trip and replay tests.

## ADR-014: Test and benchmark isolation
Status: accepted (2026-12-10)
Context: the real data dir `~/.9router` holds the user's credentials; port 20128 is taken on this machine by an SSH port forward; `src/app/api/cli-tools/*` writes config files of external CLI tools into the home directory; the server rewrites `/etc/hosts` on exit only when it has the rights to.
Decision: every run of the original or the port for recording, replay or benchmarks uses a temporary `HOME`, a temporary `DATA_DIR`, a throwaway `MACHINE_ID_SALT`, ports 20231 and above, and never elevated privileges. Ports 20127 and 20128 are never used on this machine.
Consequences: nothing in the real `~/.9router`, the real tool configs or `/etc/hosts` can be touched by a test.

## ADR-015: No real credentials in fixtures, cases or reports
Status: accepted (2026-12-10)
Context: recorded cases hold request and response bodies.
Decision: fixtures and seeded connections use obviously fake tokens; a secret-scan check fails the run when a recorded file holds anything that looks like a real key or token (JWT, `sk-`, `ya29.`, `AKIA`, high-entropy strings); shared reports use `--redact`; `*.real.test.js` tests are never recorded.
Consequences: live-provider behaviour is only ported from sanitized captures supplied by the user.

## ADR-016: Provider behaviour is ported from evidence, never guessed
Status: accepted (2026-12-10)
Context: the user's rule: do not implement provider integrations by guessing their behaviour.
Decision: a provider unit is ported only from its executor source, the existing tests and sanitized captures. Where the wire format cannot be derived from those, stop and ask the user for a capture. Each provider unit records in `MAP.md` which evidence it used.
Consequences: some providers may wait on captures; they stay on the Node fallback meanwhile.

## ADR-017: Dashboard as a Next static export embedded in the binary
Status: accepted (2026-12-10)
Context: 146 of 211 dashboard files are client components; a dozen files run on the server (root layout side effects, a server-read machine id, a `redirect()`).
Decision: build the dashboard with `output: "export"` from a separate export config, embed `out/` with rust-embed, and serve it from Axum after the API routes: exact asset, then `path.html`/`index.html`, then the SPA fallback for browser navigation only; never the fallback for `/api`, `/v1` or OAuth paths. The server-side parts move to Rust or to client fetches. `next/font/google` stays (it self-hosts at build time).
Consequences: the dashboard source gets a small refactor in Wave K; behaviour for the user stays the same. See `research/dashboard-embedding.md`.

## ADR-018: One mock upstream for recording and for benchmarks
Status: accepted (2026-12-10)
Context: provider calls need a stable, scriptable upstream that can also capture what the gateway sends.
Decision: `rust/testkit` provides a mock upstream on a fixed port that serves scripted responses (JSON and SSE) and records every request it receives. The seeded test connection points at it. The same mock is the target for the baseline and the final benchmarks.
Consequences: benchmark numbers measure gateway overhead, not provider latency. Real upstream behaviour is only as good as the fixtures (ADR-016).

## ADR-019: Registry and translator lists are generated and explicit
Status: accepted (2026-12-10)
Context: 153 provider registry files and translators that self-register through import side effects; the user prefers explicit, hand-editable lists.
Decision: a generator converts `open-sse/providers/registry/*.js` and `config/providerModels.js` into a checked-in Rust table, regenerated only at a resync (ADR-002). Translators are listed in one explicit table in Rust.
Consequences: adding a provider in Rust means editing the generated table or the generator input; nothing registers implicitly.

## ADR-020: Bugs are ported, then fixed separately
Status: accepted (2026-12-10)
Context: a port that fixes behaviour at the same time cannot be told apart from a regression.
Decision: port each unit with its bugs. A fix comes after the unit's `gate` passes, in its own change, with the user's yes and the affected cases listed in `known-diffs.jsonl`.
Consequences: some known-bad behaviour stays until its own fix is approved.

## ADR-021: The front door listens on loopback during the port
Status: accepted (2026-12-10)
Context: the generated front door (`rust/app`) bound `0.0.0.0`, which would expose a test instance (test data, test password, no API key required) to the local network during every replay.
Decision: `rust/app` binds `127.0.0.1` unless `HOST` gives another address. The production bind address (the original's `HOSTNAME` semantics) is decided with the entry-point unit (Wave B2), not by the test harness.
Consequences: replay and shadow runs stay on this machine only.

## ADR-022: JSON key order is compared exactly
Status: accepted (2026-12-10), narrows ADR-003
Context: rust-anything's `key-order` normalizer cannot compare a JSON body that also contains a timestamp wildcard (case `chat-json`: the gateway appends `created`), so with that normalizer the original failed its own replay. Without it the original passes 242/242.
Decision: record and replay without the `key-order` normalizer: response JSON must have the same key order as the original. Ids and timestamps stay normalized (ADR-003).
Consequences: a stricter bar than ADR-003 promised. The port keeps insertion order with `IndexMap`/ordered structs where the original's key order reaches the output.

## ADR-023: What an app-level case records
Status: accepted (2026-12-10)
Context: replay must prove translation and usage accounting, not only the client's response.
Decision: each HTTP case records (1) the client request, (2) status, headers and body, (3) the requests the gateway sent to the mock upstream since the previous request, with `Authorization` already `REDACTED` (`rust/testkit/dump-state.mjs`), and (4) the usage rows the request wrote (`usageHistory`, `usageDaily`, `requestDetails`, timestamp columns removed, secret-like keys redacted). The original is started through `rust/testkit/record-launcher.mjs`: fresh `HOME` and `DATA_DIR` per start, seeded from a template built by `build-seed-template.mjs`, port from `PORT`.
Consequences: a ported unit must reproduce the upstream request byte for byte (after normalization) and the usage rows, or replay fails. `requestDetails` grows with later cases; the hook's redaction is the guard against leaking keys into `rust/app-cases/`.

## ADR-024: Phase 0 accepted; Wave A starts with unit A1
Status: accepted (2026-12-10)
Context: Phase 0 checkpoint: ADR-012 to ADR-023, the three recorded cases with a timestamp value wildcard, and the first unit needed the user's decision.
Decision: ADR-012 to ADR-023 are accepted as written. The timestamp value wildcards in `chat-json`, `chat-stream` and `responses-stream` are accepted noise (ADR-003). Wave A starts with unit A1, the constants and the environment contract (`open-sse/config/`), end state `scaffold`. After each unit of Wave A the work stops for the user's go-ahead (ADR-011).
Consequences: a mismatch against one of those three cases is a bug in the port unless it is the wildcarded timestamp itself.

## ADR-025: Data dir and machine id are ported as a plain Rust crate with a live differential harness
Status: accepted by the architect (2026-12-10), reversible; reported to the user with unit A2
Context: `rust-anything bridge` refuses `src/lib/dataDir.js` (reads `process.env`) and `src/lib/db/paths.js` (`ensureDirs` returns nothing). The machine-id modules could be bridged, but recording them would write this machine's id-derived values (the input of the CLI auth token, `9r-cli-auth`) into `cases.jsonl`, against ADR-015. The raw id must stay byte-identical: `src/shared/utils/machineId.js` persists it in `DATA_DIR/machine-id`, `open-sse/shared/machineId.js` (grok-cli) hashes it without the file, and `src/mitm/manager.js:154-162` derives the key of stored encrypted passwords from `machineIdSync()`.
Decision: unit A2 is a library crate `rust/nr-paths` (no napi bindings, no recording). It is proved by `rust/testkit/a2-diff.mjs`, which runs the original modules and the Rust probe side by side in a temporary HOME and DATA_DIR per scenario and compares the results in memory; it prints and stores only pass/fail and shapes, never an id, a hash of an id or a secret. Windows-only branches are unit-tested with expected values computed by Node's `path.win32`. The raw machine id ports `node-machine-id` 1.1.12 statement by statement, running the same platform command it runs (`ioreg`, `REG.exe`, the `sh` pipeline with its `hostname` fallback, `kenv`/`sysctl`), instead of the `machine-uid` crate named in ADR-012: equal ids on every platform matter more than avoiding one subprocess per process start.
Consequences: A2 has no `gate` verdict from rust-anything; its evidence is the harness report plus `cargo test`/clippy. The obligations these modules carry are closed later by app-level replay and the lift.

## ADR-026: The SQLite layer is ported as one crate and proved against the original by a live differential harness
Status: accepted by the user (2026-12-11) at the A3a checkpoint; first accepted by the architect as reversible. A3b (`usageRepo`, `requestDetailsRepo`) is proved on the same evidence 2026-12-11 (77/77 scenarios, 26 tests); its checkpoint is accepted by the user (2026-12-11)
Context: `rust-anything bridge` and `record` cannot hold unit A3 (`src/lib/db/`, 3,451 lines): the repositories take no reproducible inputs (they read `getAdapter()`, `process.env`, `uuid`, `Date`), the state that matters is the SQLite file, and recording would write rows derived from real ids (ADR-015). SQLx (ADR-012, ADR-013) also differs from the original's `node:sqlite` in ways the repository code can observe.
Decision: unit A3 is the library crate `rust/nr-db`, proved by `rust/testkit/a3-diff.mjs`: it runs the ORIGINAL DB layer under Node 24 with its driver instrumented (every `run` / `get` / `all` / `exec` with its SQL text, parameters and result or error, plus every console line) and the Rust probe (`rust/nr-db/examples/probe.rs`) over the same op list, each in its own sandbox (temporary HOME and DATA_DIR, fake data, a clock that advances 1 ms per read, the same fake pricing / API-key / uuid services on both sides), and compares results, that trace, the logical dump of the database and the backup folders. The adapter reproduces `node:sqlite` exactly where the original's code can see the difference: a NULL value reads as null whatever the column's declared type (sqlx reports the declared type), every number binds as REAL (JS has only doubles; a number in a TEXT column is stored as the text "5.0"), `undefined` is refused with `ERR_INVALID_ARG_TYPE`, errors carry `code` / `errcode` / `errstr` / `message` in Node's key order, and JS property order (array-index keys ascending first) is reproduced in `js.rs`. The repositories are ported statement by statement, bugs included (ADR-020), each with a read-only contract scenario generated from the acceptance op list.
Consequences: A3 has no rust-anything `gate` verdict; its evidence is the harness report plus `cargo test` and clippy. Not reproduced, knowingly: a JSON integer beyond 2^53 keeps its precision in the port where JS rounds it, and a string's indexed properties count characters, not UTF-16 code units (equal outside the astral planes). The comparison covers console output in full (a non-string console argument is compared in the canonical encoding), so a diagnostic the original prints — the rows a legacy import dropped — is part of the proof. Input the original never wrote is behaviour too: a legacy `db.json` or an imported backup with a `null` row, a string where a list is expected or a row without `id` must fail with the original's error (`TypeError: rows is not iterable`, `Cannot read properties of null (reading 'id')`, the adapter's `ERR_INVALID_ARG_TYPE`), never be skipped or repaired; `rust/nr-db/src/js.rs` carries the JS semantics that needs (`destructure`, `for_of`, `delete_strict`, `to_number`, property order). Still open under A3: the wiring into `rust/app` (unit B3 holds its first callers).

## ADR-027: Next's framework `vary` header is reproduced until the reshape pass after the lift
Status: accepted by the user (2026-12-11) at the start of unit B3
Context: every API response of the original carries `vary: rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding` (Next.js routing internals), and the recorded HTTP cases compare every response header they list.
Decision: the Rust routes send the same header value (one constant in `rust/app`), so replay stays exact and no recorded case changes. It is removed in the reshape pass after the lift (step 7 of the whole-app flow), with the user's go-ahead and re-recorded cases.
Consequences: no normalizer for framework headers; a case recorded later keeps the header until then; clients see the same `vary` as today.

## ADR-028: The npm version lookup is stubbed in the harness; production calls npm
Status: accepted by the user (2026-12-11) at the start of unit B3
Context: `GET /api/version` asks `https://registry.npmjs.org/9router/latest` live. The recorded case holds `latestVersion` 0.5.131; on 2026-12-11 npm's latest is 0.6.1, so the original no longer matches its own case, and every later release would break it again.
Decision: one test-only setting, the env var `NPM_REGISTRY_URL` (a base URL), points the lookup at the mock upstream. The testkit launcher preloads a stub that reroutes Node's `https.get` for registry.npmjs.org, and the Rust route builds its URL from the same base. Unset (production), both call the real registry. The `version` case is re-recorded against the stub; the mock answers 0.5.131.
Consequences: the env var exists in the Rust binary only (the original gets the seam through the preload, never in its code); it is listed in the env contract at the lift. The real HTTPS path (TLS, the 4 s timeout) is covered by unit tests and a manual check, not by replay. Node trusts its bundled root store; the port uses reqwest's default TLS roots, checked at scaffold.

