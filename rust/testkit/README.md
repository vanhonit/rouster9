# Original Node testkit

All commands use fake credentials, temporary `HOME` and `DATA_DIR`, and ports 20231/20240.
Never use the real `~/.9router`.

```sh
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
node rust/testkit/mock-upstream.mjs
rust/testkit/run-original.sh start
node rust/testkit/seed.mjs
rust/bench/bench.sh
rust/testkit/run-original.sh stop
node rust/testkit/scan-secrets.mjs rust/testkit rust/bench
```

`mock-upstream.mjs` serves OpenAI and Anthropic JSON/SSE fixtures, request capture, and disconnect events.
Set scenarios with `POST /__config` JSON `{delayMs,chunks,chunkDelayMs,status}`.
Model suffixes override config: `-slow`, `-err429`, `-err401`, `-err500`, and `-500` (500 chunks).
`run-original.sh` starts `.next/standalone/custom-server.js`.
This wrapper loads `.next/standalone/server.js` and stamps the trusted client-IP header.
`seed.mjs` uses `/api/auth/login`, `/api/settings`, `/api/provider-nodes`, `/api/providers`, and
`/api/keys`; compatible IDs are generated as `openai-compatible-<id>` and `anthropic-compatible-<id>`.

Verified facts: readiness is `GET /api/health`. Dashboard login accepts the password and returns a
session cookie (`src/app/api/auth/login/route.js:21-93`). The `/v1` middleware extracts
`Authorization: Bearer <key>` or `x-api-key` (`src/dashboardGuard.js:145-158`), and the key is
validated by `validateApiKey` (`src/dashboardGuard.js:156-158`). `POST /api/keys` returns the new
key in its JSON body (`src/app/api/keys/route.js:18-37`); `GET /api/keys` only lists keys
(`src/app/api/keys/route.js:7-15`). `parseModel` maps `provider/model` to provider plus model
(`open-sse/services/model.js:32-55`); the seeded prefix is `mock`, so the working client name is
`mock/mock-model`. Node 24 skips better-sqlite3 (`src/lib/db/driver.js:20-27`) and the app log
confirms `node:sqlite`. The stream fixtures cite the OpenAI and Anthropic references in
`mock-upstream.mjs`.

Raw outputs are written to `rust/bench/raw/`; the scanner supports `--selftest` and scans both artifact trees.

## xlate-dispatch-diff.mjs

Replay the captured translator pair calls through the hub and compare the original JavaScript hub with itself or with the Rust hub:

```sh
node --import ./rust/testkit/alias-loader.mjs --import ./rust/testkit/crypto-global-register.mjs rust/testkit/xlate-dispatch-diff.mjs
node --import ./rust/testkit/alias-loader.mjs --import ./rust/testkit/crypto-global-register.mjs rust/testkit/xlate-dispatch-diff.mjs --rust rust/nr-translator-index/index.cjs
```

The first command is the JavaScript self-check; the second is the JS-versus-Rust proof. The harness reports each explicit registered route, the first five differences per route and their JSON paths. It skips function, stream and error-marker arguments as required by ADR-035.
