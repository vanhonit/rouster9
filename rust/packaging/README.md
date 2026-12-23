# Hybrid release packaging (rust/PRODUCTION.md P3)

`build-hybrid-release.sh` is the EXPLICIT OPT-IN packager for the hybrid release artifact:
one Rust front-door binary (`rust/app` → `record-launcher`, release build) in front of a
freshly built Next.js standalone distribution (`custom-server.js` child). It does not touch
the normal Node deployment paths — `Dockerfile`, `docker-compose.yml`, `cli/`, and the npm
scripts are unchanged and remain the supported ways to run Node-only deployments.

## Usage

```bash
bash rust/packaging/build-hybrid-release.sh \
  --yes --out /absolute/fresh/scratch/dir [--smoke] \
  [--minutes-next 30] [--minutes-rust 60]
```

- `--yes` is mandatory: without it the script exits before doing anything.
- `--out` must be absolute, outside the repository tree, and fresh (nonexistent or empty).
  Everything — build context, build scratch, artifact — lands under it. Nothing is written
  inside the repository except the Rust release build output under `rust/target/` (the
  existing cargo target directory convention, gitignored). There is no resume: a failed run
  is retried into a NEW fresh directory only; the abandoned directory is left untouched.
  The output path is checked canonically before anything is created: a nonexistent path
  inside the repository, a symlink resolving into the repository, or a non-empty target are
  all refused.
- Heavy steps run with the pinned Node 24 runtime, resolved dynamically from
  `$NVM_DIR/versions/node/v24.*` (highest patch wins; override with
  `NROUTER_PACKAGING_NODE_BIN`). The Rust build runs `cargo build --release --locked`.
- `--smoke` additionally runs the existing acceptance smokes against the packaged artifact
  through their supported overrides (`NROUTER_SMOKE_BINARY`,
  `NROUTER_SMOKE_STANDALONE_DIR`):
  - `rust/testkit/production-startup-smoke.mjs` — production startup, health, Node
    fallback routes, shared sqlite, bounded shutdown, no orphans.
  - `rust/testkit/production-lifecycle-smoke.mjs` — the eight P2 lifecycle scenarios
    (occupied port, failed child, crash, forced reap, graceful SIGTERM, double signal,
    descendant reap, racing exits).
  Both smokes use generated random credentials, fresh disposable sandboxes and loopback
  ports ≥ 20231; they never touch ports 20127/20128 and never receive production traffic.

## What the build does (and why it is safe)

1. **Isolated sanitized Next build context.** The script copies only build inputs
   (`package.json`, `package-lock.json`, `next.config.mjs`, `custom-server.js`, jsconfig/
   postcss/eslint configs, `src/`, `open-sse/`, `public/`, `scripts/`) into
   `<out>/work/context`. The context carries **no `.env*` files, no keys, no data
   directory, no git** — checked by a gate before building. `node_modules` is APFS-cloned
   from the repository install (hermetic, no fresh network install; native bindings stay
   platform-local — the cross-platform path is the Dockerfile).
2. **Sanitized build environment.** `npm run build` runs under `env -i` (a fresh scratch
   HOME, a minimal PATH, `NEXT_TELEMETRY_DISABLED=1`), so no operator credential, token or
   local env var can leak into the bundle. The build never reads the repository `.env`
   (there is no such file in the context) and never binds a port.
3. **Rust release binary.** `cargo build --release` for `rust/app` from the CURRENT working
   tree (existing uncommitted Rust work included, untouched), wrapped in
   `rust/testkit/heavy.sh` caps (8 GB RAM, default time caps; exit 95/97/98/99 ⇒ the script
   reports and stops, never retries with a higher cap).
4. **Assembly with Dockerfile-parity repairs.** `dist/next-standalone/` (with postbuild's
   static/public/custom-server.js), `dist/bin/record-launcher`, Dockerfile-parity runtime
   deps repaired in when tracing omits them (`open-sse`, `src/mitm`, `node-forge`,
   `sql.js`, `node-machine-id`, `next`, `undici`, `playwright-core`),
   `dist/launch/README.md` + `environment.example`, `MANIFEST.json`, `SHA256SUMS`.

## Gates (all required, else nonzero exit)

- version match: repository `package.json` == packaged standalone `package.json` ==
  `MANIFEST.json` (the `/api/version` fallback reports the standalone's version).
- required entry set present: `custom-server.js`, `server.js`, `package.json`,
  `.next/static`, `public`, `open-sse`, plus `undici`/`sql.js`/`next`/`node-machine-id`
  node_modules.
- no `.env*`/`*.pem`/`id_rsa*`/`*.sqlite`/data files anywhere in the artifact.
- `rust/testkit/scan-secrets.mjs` clean over the artifact's content files (`node_modules`
  skipped by the scanner). Excluded from the scan, each class triaged as structural during
  the first packaged run: `SHA256SUMS` (the digest list itself), `*.nft.json`/`*.meta`
  (Next file-trace/route-cache manifests), the four `.next/server` build manifests
  (`prerender-manifest.json`, `server-reference-manifest.json`/`.js`, `preview-props.json`:
  per-build module hashes and Next's build-ephemeral preview-mode keys — generated fresh
  in the sanitized context, never operator credentials), and `.next` compiled bundles
  (`server/app`, `server/chunks`, `static`: minified single-line files where the scanner's
  key-like-hex heuristic matches math constants and per-build module IDs; the credential
  control for compiled output is the sanitized build context gate).
- with `--smoke`: both production smokes PASS.

## What this does NOT prove

Packaging alone is not production readiness. The auth/API-key/session/proxy-header/SSRF
audit, shared-DB concurrent writes, migration/rollback on throwaway copies and real-provider
validation are separate P2/P3 items in `rust/PRODUCTION.md`; do not cut over on this
artifact's evidence alone.
