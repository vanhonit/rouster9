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

## ADR-030: The front door runs the database layer on the production runtime while the Node fallback exists
Status: accepted by the architect (2026-12-12), reversible; reported to the user with unit A3c
Context: `rust/nr-db` was proved only through the deterministic probe runtime (fake timers, fake process hooks, a deterministic `Math.random`), and that runtime must not be linked into `rust/app` as it is. The ported routes that come next (the auth routes, `/v1/models`) need a repository call from the front door, and during the port the Node original holds the same SQLite file.
Decision: the front door installs the production runtime once, before its first repository call (`nr_db::runtime::install_production`: a tokio `TimerDriver`, the application's exit function, OS-random `Math.random`), then opens the database (`nr_db::init`) before it starts the Node original, so the schema exists when the fallback boots and the two processes never migrate at the same time. SIGINT and SIGTERM run the database layer's process hooks (a last WAL checkpoint, close, exit code 0) and then the application's exit function, which stops the Node original; a normal shutdown emits `beforeExit` first. The original's 60 s WAL checkpoint interval runs in the front door. Every repository call from the application goes through one shared `Database` handle that drains the queued microtasks after the call. If the database cannot be opened, the front door reports it on stderr and still starts, because no ported route needs a database write yet; that is revisited with the first route that does. While the Node fallback exists, Rust routes read through their own connection and keep no cache of database state; a route whose answer depends on state the original caches in memory stays on the fallback.
Consequences: the A3 contracts have to pass in BOTH runtimes: the probe runtime, unchanged, and the production runtime with an injected deterministic timer driver, random source and exit function (`a3-diff.mjs --runtime production`). Two processes hold one SQLite file in WAL mode during the port; the Rust side opens first. The lift obligations grow by one: `getAppVersion()` reads package.json from the working directory.

## ADR-032: A port reaches another file's port through the shared crate `nr-xlate-shared`, never through a path dependency on a bridged crate
Status: accepted by the architect (2026-12-12), reversible; amends the dependency clause of ADR-031; reported to the user with wave C
Context: `rust-anything gate` refuses, in its `runtime` check, a port whose dependency graph runs code at build time or reads a file from outside a crate: a bridged crate that depends on another bridged crate fails on the dependency's `build.rs`, and a dependency on `nr-catalog` failed while its registry artifact lay under `rust/nr-config/data/`. Linked as a dependency, a bridged crate also registers its own napi exports inside the dependent's module and its `rustAnythingWireInit` shadows the dependent's, so every case failed with `the wire buffers are not registered` (`nr-concerns-claude-message`: 0 of 21).
Decision: `rust/testkit/sync-shared-ports.sh sync <crates>` assembles the plain crate `rust/nr-xlate-shared` from the gated per-file ports: byte-identical copies of each member's `src/port.rs` and `src/port/*.rs` as `src/<crate name without nr-, dashes as underscores>.rs`, plus copies of the generated `js.rs` and `utf16.rs`; `sync-shared-ports.sh check` proves the copies still equal their origins. A dependent crate adds `nr-xlate-shared` and calls for example `nr_xlate_shared::concerns_finish_reason::from_open_ai_finish`. The per-file crate stays the unit of proof (its own recorded cases and gate); the shared crate is built, formatted, clippy-checked and tested as a whole and is re-synced after every member change. The provider registry artifact moved to `rust/nr-catalog/data/` so that crate includes a file of its own. Two fixes are applied to the generated files of every bridged crate after `bridge` and after each `refresh`: `testkit/revive-wire-markers.sh` (the generated binary wire could not carry a `Map` or `Set` answer: 31 false mismatches on `nr-concerns-kiro-conversation`) and `testkit/unique-wire-names.sh`.
Consequences: a function exists twice as source, in its gated crate and in its copy; `sync-shared-ports.sh check` catches drift and every checkpoint runs it. A port of a function that mutates its argument returns a `serde_json::Value` (a Rust `bool` trips a clippy lint in the generated wrapper: `nr-concerns-modality`). The two transport scripts become unnecessary when `rust-anything` fixes its generator: remove them then. The sentence of ADR-031 about a path dependency on another crate's `port` module no longer holds.

## ADR-034: An answer that embeds the process environment is proved by injecting it into both sides (DECIDED: the environment pin)
Status: proposed by the architect (2026-12-12) as option 2; decided by the architect (2026-12-14) on the user's `continue` after the options were listed, under the continuous authorization (ADR-029); reversible (delete the pin preload and the three variables: production never sets them)
Context: `applyEnvFingerprint` (open-sse/utils/opencodeFingerprint.js) builds a prompt from `process.cwd()`, `os.tmpdir()` and `process.platform`, and `buildCommandCodeHeaders` (open-sse/shared/commandCodeHeaders.js) puts `slugify(process.cwd())` into a header. The recorder runs the original in its own temporary directory, so the recorded answers hold that directory's name (`.../rust-anything-app-unit-75481-0`), and a faithful port, which reads its own working directory at call time, answers with the directory of the diff run. In `rust/nr-utils-opencode-fingerprint` that is 165 of 1385 cases; every other case matches (1220). The same functions also draw random UUIDs through `crypto.randomUUID`, which the recorder does not pin (see `crypto-random-register.mjs`). The same random draws make `open-sse/utils/sessionManager.js` unprovable as recorded: five of its six exports answer a `crypto.randomUUID()` value and keep module-level Maps (a session store and a continuation store); of its 4552 recorded cases only the 38 of `toNumericSessionId` and the throwing ones can ever match (`nr-utils-session-manager` is at 55).
Options:
1. A value normalizer on the recording that replaces a recorded absolute path under the system temporary directory by a wildcard, declared and printed on every verdict (a weaker pass, by the tool's own rules).
2. A hand harness for these functions (the pattern of `b1-json-diff.mjs`): the working directory, the temporary directory, the platform and the random draws are inputs given to both sides; the bridged crate then keeps only the functions without an environment read.
3. Leave the two functions in JavaScript and list them as lifted obligations.
Decision: option 2, without a separate hand harness: the environment becomes an input of both sides inside the ordinary `record` / `diff` / `gate` pipeline (so the gate's held-out checks still apply), and option 1 (masking) stays rejected. Mechanism: `rust/testkit/env-pin-register.mjs`, a Node preload that makes the original read `NROUTER_PIN_CWD`, `NROUTER_PIN_TMPDIR` and `NROUTER_PIN_PLATFORM` wherever it calls `process.cwd()`, `os.tmpdir()` or reads `process.platform` (a module-level `const X = process.cwd()` included, a preload runs first; `syncBuiltinESMExports` covers a named `os.tmpdir` import); the port reads the same three variables through `nr_jsw::env` (`cwd()`, `tmpdir()`, `platform()`), and without them reads the real environment exactly as Node does (`os.tmpdir()`: `TMPDIR`, `TMP`, `TEMP`, else `/tmp`; macOS is `darwin`). `rust/testkit/env-pin.env` holds the three values (`/9router-pin/cwd`, `/9router-pin/tmp`, `linux`); a crate opts in by listing the preload in its `node-args.txt`, and `bridge-wave.sh` / `gate-crates.sh` export the values for it. Proof of the mechanism: `nr-request-openai-to-commandcode` recorded twice, once from the repository root and once from `/` with another `TMPDIR`, gives byte-identical `cases.jsonl`; 257 cases that held the recorder's directory now hold `/9router-pin/cwd`, none holds a path of the machine. The random draws are the crypto pin of the same family (`rust/testkit/crypto-global-register.mjs`, `pinned::random()`), which already made `utils/sessionManager.js` exact (4552/4552).
Consequences: `nr-utils-opencode-fingerprint`, `nr-shared-command-code-headers` and `nr-request-openai-to-commandcode` are recorded under the pin and can be ported exactly; their ports carry the environment as an input (`nr_jsw::env`), never as a literal; `python3 rust/testkit/cases-scan.py` no longer counts a pinned uuid or the pin path as machine-dependent. `[[size]]` for `nr-utils-opencode-fingerprint` (4.3x) is a separate decision and still open.

## ADR-033: A shared table proved elsewhere is accepted when it is the gate's only `runtime` finding
Status: accepted by the architect (2026-12-12), reversible; reported to the user with wave C. No longer needed since 2026-12-14: the five crates reach the catalog through `nr_xlate_shared::catalog` (the ADR-032 form, no direct path dependency on nr-catalog) and pass the gate outright; `nr-concerns-thinking-unified` and `nr-shared-cline-envelope` were recorded again with the patched build (their earlier recordings came from the installed tool's inflated walk: 6,556 and 168 "files" against 173 and 166)
Context: `rust-anything gate` refuses, in its `runtime` check, a port whose dependency includes a file holding values that also appear in the port's recorded cases. `nr-concerns-param-support` calls `getCapabilitiesForModel`, ported and proved in `rust/nr-catalog` over 37,345 inputs by `rust/testkit/d1-capabilities-diff.mjs` (unit D1). That crate embeds the provider registry artifact (`include_str!` of `rust/nr-catalog/data/provider_registry.normalized.json`, generated from the original's registry by `rust/tools/generate-provider-registry.mjs`), and 42 of the values in it are model ids and limits that the generated inputs of the dependent crate also contain. The finding reads: `rust/nr-catalog/src/lib.rs:8 includes ../data/provider_registry.normalized.json, which holds 42 recorded values`. The port computes its results itself; the table it reads is the original's own static data, not a recording of the cases.
Decision: a bridged crate counts as done when its behavior is `N/N`, every gate check but `runtime` passes, and the `runtime` finding names only the registry artifact of `nr-catalog` (the detail must be quoted in `MAP.md`). No flag is passed and nothing is written to `known-diffs.jsonl`: the gate stays red on that one check and the reason is recorded next to the result. The acceptance holds only for that finding text: a `runtime` finding of any other kind (a build script in a dependency, a file from outside the crate other than the registry artifact, a started program) is still a failure.
Consequences: such a crate carries a visibly weaker pass; `rust-anything app lift` and the final review see the gate result as failed and the user decides at the checkpoint whether to accept it. If a later `rust-anything` release distinguishes shared static data from a recording, or if the artifact stops being an included file, this decision is retired and those crates are gated again.

## ADR-031: Units of `open-sse/` are bridged one source file per crate, on one shared JS-semantics crate and one constants crate (wave C)
Status: accepted by the architect (2026-12-12), reversible; reported to the user with wave C
Context: `open-sse/` holds about 76,000 lines in files of 5 to 1,000 lines whose exported functions take and return JSON data. One crate per directory (what `analyze` calls a unit) gives one `port.rs` that several agents must edit at once: any agent's compile error stops the others' builds, and every agent's `diff` lists the other functions' unported stubs. The translator files also share data that is not a function (the schema enums, `FORMATS`, config constants) and JS semantics (`undefined`, `ToNumber`, UTF-16 slicing) that each bridged crate would otherwise re-implement.
Decision: each source file with exported functions becomes its own crate made by `rust-anything bridge <repo> <file> --end-state scaffold` (`rust/nr-<area>-<file>`), recorded once with generated cases plus every call the vitest suite makes to its exports (`tests/unit` and `tests/translator`; the real-provider tests, the cloud test and the one test that calls a live token endpoint are excluded; the run has an isolated HOME). One agent works on one crate, so builds and `diff` outputs never mix. A file uses another file's port through the shared crate `nr-xlate-shared` (ADR-032; the gate refuses a Cargo path dependency on another bridged crate). Two plain crates are shared: `rust/nr-jsw` (JS semantics over `serde_json::Value`, extracted from the proved helpers of `nr-db` and `nr-config`) and `rust/nr-xlate-consts` (the schema enums, `FORMATS` and the config constants the translators import, written by a generator from the source so nothing is hand-copied). `rust/PLAYBOOK.md` is the procedure every implementation agent follows.
Consequences: about 70 small crates for the engine, each gated on its own by `rust-anything diff` and `gate`; a cross-file dependency orders the work (a file is ported after the files it imports); a function the network serves (for example `fetchImageAsBase64`) stays in JavaScript until the HTTP transport unit and is listed as kept in the crate's README. At the lift the napi wrappers go (end state `scaffold`) and the port modules can be merged without a behaviour change.

## ADR-035: A passing gate proves what its recording ran; a unit the value recorder cannot reach is proved by a harness
Status: decided by the architect (2026-12-12) under the continuous authorization (ADR-029), reversible
Context: `rust-anything diff` printing `N/N` means the port agreed with the original on the N recorded cases, not that the cases reached the port. The recorder stores what it ran (`recorded-from.json`, `coverage`), and `rust/testkit/coverage-of-ported.py <crate>` reads it for the ported functions. On 2026-12-12 it showed: `nr-translator-deepseek-web-tools` passed 326 of 326 while its port answered the whole DeepSeek parser (about 840 lines) with a call into another crate, because no test of the repository calls the function and the generated cases never contain its markup; `nr-utils-ollama-transform` passed 88 of 88 after running 20 of the 85 lines of its one function; `nr-utils-tag-blocks`, `nr-utils-codebuddy-stream` and `nr-utils-request-logger` were in the same state (22 to 33 percent).
Decision:
1. A bridged crate counts as done when its behavior is `N/N`, its gate passes, AND the recorded cases ran at least 60 percent of the lines of its ported functions. Below that it is THIN: the lead adds inputs that reach the branches (`rust-anything record <crate> --pin-clock --inputs <file>` together with `--from-tests`, the file written by a generator under `rust/testkit/inputs/`), then the port is fixed where the new cases differ. The lead's gate line prints `covered: R of L lines of the ported functions` and flags THIN and SHORT (a port under 0.4 times its source).
2. A unit whose behavior the value recorder cannot reach is not proved by `behavior N/N`, whatever N: a stream adapter (a function that returns a `TransformStream` or an async iterator), an async function that takes a callback (`nextHop`, `signal`, `log`), a factory that returns closures, a function that takes regular expressions, module-level state, an unpinned random draw, the process environment. Each is proved by a hand harness that gives both sides the same bytes, draws, callbacks and state and compares what leaves them (the pattern of ADR-034 option 2, `rust/testkit/b1-json-diff.mjs`), and the harness is listed in `MAP.md` beside the crate.
3. Units in the second class found so far: `utils/ollamaTransform.js` (`transformToOllama`), `utils/codebuddyStream.js` (`normalizeCodeBuddyStream`), `utils/geminiLongDecode.js` (`continueGeminiJson`, `continueGeminiStream`, `withGeminiLongDecode`), `utils/requestLogger.js` (the object `createRequestLogger` returns), `utils/tagBlocks.js` (`findTagBlocks` takes regular expressions), `utils/sessionManager.js`, `shared/commandCodeHeaders.js`, `utils/opencodeFingerprint.js` (its environment read).
Consequences: `HANDOFF.md` states the gated crates with their coverage, not one count. The harnesses are obligations of the final lift: until each exists, the ports of those functions are unproven and are reported so. Adding inputs and writing a harness loosen nothing; the masking option of ADR-034 stays the user's.

## ADR-036: A heavy command runs inside a RAM and time budget, and the port uses a local build of rust-anything with the import-walk fix
Status: decided by the architect (2026-12-13) under the continuous authorization (ADR-029); decisions D1, D2 and D5 of the plan were accepted by the user on 2026-12-13; reversible
Context: on 2026-12-12 `rust-anything record` on `open-sse/translator/index.js` reached a physical footprint of 29.4 GB (`sample`, minute 38 of about 105), beside a vitest run of 10 workers and 9 port children each building in its own `target/` on a full disk: the machine froze at about 14:22 and was restarted at 15:11. The cause was found on 2026-12-13 with a replica of the tool's walk (`rust/testkit/RA-PATCHED.md`): `gate::with_local_imports` keeps the `.` and `..` segments of `Path::join`, so two spellings of one file are two entries and an import cycle through `..` adds a segment on every turn; the repository has three such cycles (the translator hub with its 21 pair translators, `providers/thinkingLevels.js` with `config/kiroConstants.js`, `src/lib/db/driver.js`, `migrate.js` and `helpers/metaStore.js`). The original of a pair translator also reaches `@/` imports, which the tool's loader resolves from a tsconfig `paths`; this repository has a jsconfig.
Decision: every cargo, rust-anything, vitest and replay command runs through `rust/testkit/heavy.sh` (`rust/testkit/capped.py`: at most 8 GB per process tree for a record, a gate or a replay and 6 GB for a build, a time cap, no start under kernel memory level 50 or under 15 GiB of disk; `rust/testkit/sentinel.py` writes a STOP marker under memory level 25, the only memory number either tool acts on); `CARGO_BUILD_JOBS=4`; one record at a time; at most two port children (`delegation.max_concurrent_children: 3`); vitest with `--maxWorkers=2`. The port uses rust-anything 5.2.0 built from the cargo registry's copy with `rust/testkit/patches/rust-anything-5.2.0-import-walk.diff` (`rust/testkit/build-ra-patched.sh`, result in `rust/target/ra-patched/`, selected by `RUST_ANYTHING_BINDIR`), never the installed build, which still never finishes on the same walk. A record loads the original with the testkit's alias loader (`--node-arg=--import=rust/testkit/alias-loader.mjs`), and a file the suite reaches only through the hub gets `--inputs` from the call capture of `rust/testkit/xlate-capture.mjs`.
Consequences: a stopped or refused command (exit 95, 97, 98, 99) is reported and its recipe is lowered, never its cap; the wave is slower (two children) and no step can grow past the budget; `capped.py` signals only the process group it started; the fixed build reproduces the verdicts of 2026-12-12 on the gated crates tried (`nr-concerns-finish-reason` 206/206, `nr-concerns-tool-call` 2747/2747, `nr-translator-web-tools` 804/804) and records a pair translator in 1 s and 0.03 GB (256 cases) where the installed build never finished; the fix is to be reported upstream with its diff; a session that forgets `RUST_ANYTHING_BINDIR` loses time to the RAM cap, not the machine.

## ADR-037: The hub `translator/index.js` is recorded last and alone through the fixed build, and proved as a composition by a harness over the captured calls
Status: decided by the architect (2026-12-13), reversible; reported to the user (decision D4 of the plan was answered for the installed build, which never finished a record of the hub)
Context: the hub's proof is the composition of every translator: `translateRequest`, `translateResponse`, `needsTranslation` and `initState` dispatch through the registry that the 21 pair files fill by their `register(...)` side effect. The recorder holds a value's answer; a stream answer is a unit the value recorder cannot reach (ADR-035). The suite makes 1,839 `translateRequest`, 287 `translateResponse`, 128 `needsTranslation` and 84 `initState` calls; `rust/testkit/xlate-capture.mjs` keeps up to 60 distinct of each with the original's result in `rust/testkit/calls/nr-translator-index.jsonl`.
Decision: the hub is bridged and recorded by the lead, last and alone, through the fixed build and `heavy.sh` (`--count 200`, the alias loader, `--from-tests` with 2 workers: the suite's calls through the hub are the composition cases); its gate is the crate's definition of done as for any crate. On top of it, `rust/testkit/xlate-dispatch-diff.mjs` (to be written) replays the captured corpus and every registered route over canonical bodies through the Rust side (`nr-xlate-shared` plus the hub's port) and compares byte for byte; a stream answer is counted and stays under ADR-035.
Consequences: `rust/nr-translator-index` gets a normal recording once the 21 pair translators are gated and synced into `nr-xlate-shared`; the harness is an obligation of the final lift like the other ADR-035 harnesses; the installed build is never pointed at the hub.

## ADR-038: A unit whose every recorded case matches may carry a documented boundary instead of a green gate
Status: decided by the lead under the user's delegation of 2026-12-14 ("do the best, I want the first version soon"), reversible; the ledger reports it as `boundary`, never as `exact`
Context: the gate's held-out check draws fresh and perturbed inputs on every run and compares the port with the live original. `nr-services-account-fallback` matches all 1228 recorded cases and differs on 2 of about 330 held-out inputs, both `formatRetryAfter` on strings no caller produces (`"a:b:0"`, `"ékey_n me-1"`): V8's legacy date parser accepts them as a local-time date (2001-01-01 00:00 in the machine's zone), a strict parser calls them invalid. The module writes every `rateLimitedUntil` itself, as an ISO string through `toISOString()`; the port parses ISO-8601 exactly. Matching V8's legacy grammar and the machine's zone would be a few hundred lines that serve no production input.
Decision: a crate may carry `rust/<crate>/BOUNDARY.txt` with two lines: the failing check names it accepts (so far `held-out`) and the ADR that explains why. The ledger (`testkit/ledger.py`) classifies such a crate as `boundary` only when every recorded case matches and no other check fails; it is counted apart from `exact`, and the final report lists every boundary with its cause. Lifting a boundary (a V8-compatible parser in `nr-jsw`, a size reduction) turns the crate `exact` with no other change.
Consequences: `nr-services-account-fallback` is the first boundary (held-out, V8 legacy date parsing). A boundary never enters the shared crate as if proven: `gate-crates.sh` syncs passing crates only, so a boundary crate is copied by hand with its `BOUNDARY.txt` when the composition needs it, and the composition harness (ADR-035) proves it on real inputs.

## ADR-039: The size rule of a unit may be exceeded by a recorded decision when the behavior is exact
Status: decided by the lead under the user's delegation of 2026-12-14, reversible; the first `[[size]]` decision of this port
Context: `nr-utils-opencode-fingerprint` matches 1384 of 1384 recorded cases under the environment and crypto pins, clippy and 32 tests pass; its `size` check reads 1345 lines of Rust for 339 of source against the limit of 1067 (3x plus 50). Two reduction passes recovered 10 lines: the bulk is JS-semantics emulation (UTF-16 text, `Object.keys` order, tool-name maps), not duplicated code, and folding it further would hide behavior behind clever helpers.
Decision: the unit is carried at its size as a boundary (`BOUNDARY.txt`: `size`, this ADR). The port stays one file per function group with the source line in every doc comment so a reader can compare against the original.
Consequences: the ledger reports `nr-utils-opencode-fingerprint` as `boundary` (size), never `exact`; a later split of the unit (its 12 exports into two crates) would lift the boundary without touching behavior.

## ADR-040: Version 1 is the routing and translation core; the savers, the stream failover and the DB-backed stores follow under harnesses
Status: decided by the lead under the user's delegation of 2026-12-14 ("do the best, I want the first version soon"), reversible
Context: of `open-sse/`, 94 units are exact or bounded and 12 are ungated. The bridge refuses a file whose exports all return nothing (`rtk/systemInject.js`, `caveman.js`, `ponytail.js`, `applyFilter.js`: "the recording only compares return values, so a port that does nothing would pass"), `headroom.js` awaits a fetch, `emptyFailover.js` walks streams, `thoughtSignatureStore.js` reads the database: each is proved by a harness (ADR-035), not by the value recorder. The first version the user wants soon is the engine that routes and translates exactly: the hub, its concerns and formats, the services that choose a provider and an account, the registry, capabilities and pricing.
Decision: version 1 ships the core: `translator/index.js` and every file it reaches (the remaining ones: `utils/claudeCloaking.js`, `formats/claude.js`, `concerns/systemPrompt.js`, `config/runtimeConfig.js`, `services/model.js`, `services/provider.js`, `services/capacityAdapter.js`, `services/combo.js` with its fail-open wrappers around the stream helpers). The RTK savers (`rtk/index.js`, `autodetect`, `registry`, `customPrompt` and the five bridged crates of wave 3l), `headroom`, `emptyFailover` and `thoughtSignatureStore` are phase 2 of version 1: ported from the source and proved by a harness that drives the original and the port with the same inputs (a mutated body, a stream, a store) and compares the results; until then the engine calls their JavaScript through the Node fallback the front door keeps (ADR-030).
Consequences: `rust/MAP.md` lists the phase; the ledger's `ungated` rows for those units carry `ADR-040` until their harness exists; the engine's request lifecycle keeps the fail-open contract of every saver (an error leaves the body untouched).

## ADR-041: The engine reads the provider registry from a verbatim `PROVIDERS` table in the shared crate; the normalized catalog artifact stays what it is
Status: decided by the lead (2026-12-14), reversible; found while porting `services/provider.js`
Context: `nr-catalog`'s `provider_registry.normalized.json` (generator v4) leaves `baseUrl`, `auth`, `headers`, `urlSuffix`, `quirks` and the transports' details out on purpose (`omissions`): the dashboard never needed the endpoints. The routing engine does: `resolveTransport("minimax-cn", "openai")` answers from `PROVIDERS[id].transports[format]` (`baseUrl`, `auth`). Extending the artifact would change the app-side contract, its hash and the five catalog crates for data the engine can hold verbatim.
Decision: `nr_xlate_shared::providers_registry` carries the ORIGINAL `PROVIDERS` object of `open-sse/providers/index.js` as one raw-string table (`data.rs`, 32 KB, 106 providers, dumped by the lead from the original module) with `providers()` and `provider(id)`; engine ports read endpoints, credentials layout and transports from it and keep `nr_xlate_shared::catalog` for aliases, models and thinking levels. The table is regenerated by the same dump whenever `providers/index.js` changes (the `recording` check of every dependent crate then asks for a re-record, which is the signal).
Consequences: no change to `nr-catalog`; a provider port that needs a field the artifact lacks reads the verbatim entry; the final lift keeps both (the dashboard's catalog and the engine's registry) as the JavaScript app does.

