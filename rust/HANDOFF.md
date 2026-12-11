# HANDOFF — Rust port of 9router

Written 2026-12-10 at the Phase 0 checkpoint, updated 2026-12-11 after units A3a and A3b. A new session
starts here, then reads `MAP.md`, `DECISIONS.md`, `RULES.md` and `GLOSSARY.md`, and loads the
`rust-anything` skill (and `9router-rust-port` for the database layer).

## Where the port stands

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
  Not wired into `rust/app` yet: that needs the database runtime (see the A3 wiring gap).
- **Design gap, half closed 2026-12-11:** `rust/nr-db` linked only the PROBE runtime
  (`src/runtime.rs`: fake timers, fake process hooks, deterministic `Math.random`). It now has a
  production mode, `nr_db::runtime::install_production(Production { timers, exit })` with an
  injected `TimerDriver` (real timers, OS-random `Math.random`, microtasks drained after every
  `Driver::call`, the exit function of the application); nothing installed keeps the probe
  behaviour byte for byte. Gated after a lead review fix (no foreign code runs while the
  production lock is held): full A3 gate green. Still open, not yet a unit: the wiring into
  `rust/app` (the "A3 wiring" that B3 slice 2 and the auth routes both need): a tokio
  `TimerDriver` for the 60 s pending timeout and the 150 ms stats scheduler, real
  SIGINT/SIGTERM/beforeExit hooks that close the database, `install_production` before the first
  repository call. Do not wire `nr_db::init` into `rust/app` before that unit.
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
    exactly where V8 does and never panic). Not wired into `rust/app` yet.
    Checkpoint accepted by the user 2026-12-11.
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
| `DECISIONS.md` | ADR-001 to ADR-023 (012 to 023 still proposed, not yet confirmed by the user) |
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
  --build rust/app/target/debug/record-launcher   # replay against the front door, about 45 s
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
