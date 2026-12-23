#!/bin/bash
# Hybrid production release packaging (rust/PRODUCTION.md P3, ADR-054).
#
# EXPLICIT OPT-IN: refuses to run without `--yes` and a fresh absolute `--out` directory.
# It never changes the normal Node CLI/deployment paths (Dockerfile, cli/, npm scripts) and
# never writes inside the repository: every artifact lands under `--out`.
#
# What it builds:
#   1. A fresh Next.js standalone distribution built in an ISOLATED SANITIZED context — a
#      scratch copy of the source (package.json, configs, src/, open-sse/, public/,
#      scripts/, custom-server.js) with NO .env files, NO data directory, NO git, and the
#      build run under `env -i` (a fresh HOME, a minimal PATH, no inherited variables), so
#      no operator credential or local secret can be embedded into the build.
#   2. A Rust release front-door binary (rust/app -> record-launcher) from the CURRENT
#      working tree (existing dirty Rust work included, untouched) via heavy.sh caps.
#   3. dist/: next-standalone/ + bin/record-launcher + launch docs + MANIFEST.json +
#      SHA256SUMS, with Dockerfile-parity runtime deps (open-sse, src/mitm, node-forge,
#      sql.js, node-machine-id, next, undici, playwright-core) repaired into the standalone
#      tree when Next file tracing omitted them.
#
# Gates (all must pass, else nonzero exit and no summary):
#   - packaged standalone version == repository package.json version
#   - required entry files present (custom-server.js, server.js, .next/static, public, ...)
#   - no .env*/pem/private-key files anywhere in the artifact, no data/ or *.sqlite
#   - rust/testkit/scan-secrets.mjs clean over the artifact (it skips node_modules)
#   - with --smoke: production-startup-smoke.mjs and production-lifecycle-smoke.mjs PASS
#     against the packaged artifact through their NROUTER_SMOKE_* overrides (loopback ports
#     >= 20231, generated secrets, fresh disposable sandboxes; never 20127/20128, never the
#     real production instance).
#
# Heavy steps run under rust/testkit/heavy.sh (RAM/time caps). Exit 95/97/98/99 from a heavy
# step means not-started / RAM cap / time cap / sentinel STOP: the script reports the line
# and stops. It never retries with a higher cap.
#
# Usage:
#   bash rust/packaging/build-hybrid-release.sh --yes --out /absolute/fresh/dir [--smoke]
#        [--minutes-next N] [--minutes-rust N]
# Every run needs a FRESH --out (nonexistent or empty): there is no resume; a failed run is
# retried into a new fresh directory only.
set -euo pipefail

REPO="$(cd "$(dirname "$0")/../.." && pwd -P)"
HEAVY="$REPO/rust/testkit/heavy.sh"

OUT="" YES=0 SMOKE=0 MINUTES_NEXT=30 MINUTES_RUST=60

usage() { grep '^#   bash rust/packaging' "$0" | head -4; exit 2; }
while [ $# -gt 0 ]; do
  case "$1" in
    --out) OUT="${2:-}"; shift 2;;
    --yes) YES=1; shift;;
    --smoke) SMOKE=1; shift;;
    --minutes-next) MINUTES_NEXT="${2:-30}"; shift 2;;
    --minutes-rust) MINUTES_RUST="${2:-60}"; shift 2;;
    *) usage;;
  esac
done

say()  { printf '%s\n' "$*"; }
die()  { printf 'ERROR: %s\n' "$*" >&2; exit 1; }

# ---- pinned Node 24 (no hardcoded path; override with NROUTER_PACKAGING_NODE_BIN) ----
pick_node24() {
  local nvm_dir="${NVM_DIR:-$HOME/.nvm}" best="" best_n=0 d n
  if [ -n "${NROUTER_PACKAGING_NODE_BIN:-}" ]; then
    [ -x "$NROUTER_PACKAGING_NODE_BIN/node" ] || die "NROUTER_PACKAGING_NODE_BIN has no node executable: $NROUTER_PACKAGING_NODE_BIN"
    printf '%s' "$NROUTER_PACKAGING_NODE_BIN"; return
  fi
  for d in "$nvm_dir"/versions/node/v24.*; do
    [ -x "$d/bin/node" ] || continue
    n="$(printf '%s' "${d##*/v24.}" | awk -F. '{printf "%d%06d%06d\n", $1+0, $2+0, $3+0}')"
    [ "$n" -gt "$best_n" ] && { best_n="$n"; best="$d"; }
  done
  [ -n "$best" ] || die "no pinned Node v24.x found under $nvm_dir/versions/node (set NROUTER_PACKAGING_NODE_BIN)"
  printf '%s' "$best/bin"
}
NODE_BIN="$(pick_node24)"
NODE_V="$("$NODE_BIN/node" -p 'process.version')" || die "resolved node not runnable: $NODE_BIN"
case "$NODE_V" in v24.*) ;; *) die "pinned node must be v24.x, got $NODE_V ($NODE_BIN)";; esac
[ -x "$NODE_BIN/npm" ] || die "npm missing next to the pinned node: $NODE_BIN"
# The whole packaging run (version reads, manifest, gates, smokes) uses the pinned runtime.
export PATH="$NODE_BIN:/usr/bin:/bin:/usr/sbin:/sbin"

# ---- opt-in gate ----------------------------------------------------------
[ "$YES" -eq 1 ] || die "refusing to run without --yes (explicit opt-in packaging)"
[ -n "$OUT" ] || die "--out is required"
case "$OUT" in
  /*) ;;
  *) die "--out must be an absolute path (fresh scratch output only)";;
esac
[ "$OUT" != "/" ] || die "--out must not be the filesystem root"
case "$OUT" in
  *".."*) die "--out must not contain '..' path components";;
esac
# Canonicalize the DEEPEST EXISTING ancestor BEFORE creating anything, so a
# nonexistent in-repo path or a symlink chain landing inside the repository is
# rejected before a single byte is written.
anc="$OUT"
while [ ! -e "$anc" ]; do anc="$(dirname "$anc")"; done
anc_canon="$(cd "$anc" && pwd -P)" || die "cannot canonicalize the --out parent: $anc"
case "$anc_canon" in
  "$REPO"|"$REPO"/*) die "--out must live outside the repository tree (resolved: $anc_canon)";;
esac
if [ -e "$OUT" ]; then
  [ -d "$OUT" ] || die "--out exists and is not a directory"
  out_canon="$(cd "$OUT" && pwd -P)" || die "cannot canonicalize --out: $OUT"
  case "$out_canon" in
    "$REPO"|"$REPO"/*) die "--out resolves inside the repository tree (symlink?): $out_canon";;
  esac
  if [ -n "$(ls -A "$OUT" 2>/dev/null)" ]; then
    die "--out exists and is not empty (packaging goes to fresh scratch output only)"
  fi
fi
mkdir -p "$OUT"

VERSION="$(node -p "JSON.parse(require('fs').readFileSync('$REPO/package.json','utf8')).version")"
say "== 9Router hybrid release packaging: version $VERSION"
say "== out: $OUT"

WORK="$OUT/work"
CTX="$WORK/context"
DIST="$OUT/dist"

# ---- heavy.sh wrapper: report caps, never retry ---------------------------
run_heavy() { # label minutes workdir command...
  local label="$1" minutes="$2" dir="$3"; shift 3
  local rc=0
  ( cd "$dir" && bash "$HEAVY" --label "$label" --minutes "$minutes" -- "$@" ) || rc=$?
  case "$rc" in
    0) return 0;;
    95) die "heavy step '$label' was NOT STARTED (memory level < 50 or disk < 15 GiB): reporting and stopping, no retry";;
    97) die "heavy step '$label' hit the RAM cap (exit 97): reporting and stopping, no retry with a higher cap";;
    98) die "heavy step '$label' hit the time cap (exit 98): reporting and stopping, no retry with a higher cap";;
    99) die "heavy step '$label' stopped by the sentinel's STOP marker (exit 99): reporting and stopping";;
    *) die "heavy step '$label' failed with exit $rc";;
  esac
}

# ---- step 1: isolated sanitized build context -----------------------------
build_next() {
  say "== [1/4] isolated sanitized Next standalone build"
  mkdir -p "$CTX" "$CTX/.build-home"

  local item
  for item in package.json package-lock.json next.config.mjs custom-server.js \
              jsconfig.json postcss.config.mjs eslint.config.mjs src open-sse public scripts; do
    if [ -d "$REPO/$item" ]; then
      rsync -a "$REPO/$item" "$CTX/"
    elif [ -f "$REPO/$item" ]; then
      cp "$REPO/$item" "$CTX/$item"
    else
      die "expected build input missing: $REPO/$item"
    fi
  done

  # Environment guard: the build context must not carry env files, keys or data.
  local found
  found="$(find "$CTX" \( -name '.env*' -o -name '*.pem' -o -name 'id_rsa*' -o -name '*.sqlite' -o -name '*.sqlite-*' \) -print 2>/dev/null)"
  [ -z "$found" ] || die "build context carries forbidden files:\n$found"
  [ ! -d "$CTX/data" ] || die "build context carries a data directory"

  # Dependencies: clone the repository's installed node_modules (APFS clone when possible)
  # so the build is hermetic without a fresh network install. Native bindings stay local to
  # this platform — the cross-platform distribution path is the Dockerfile, not this script.
  if [ ! -d "$CTX/node_modules" ]; then
    [ -d "$REPO/node_modules" ] || die "$REPO/node_modules missing: run npm install first"
    say "== cloning node_modules into the build context"
    cp -cR "$REPO/node_modules" "$CTX/node_modules" 2>/dev/null || cp -R "$REPO/node_modules" "$CTX/node_modules"
  fi

  say "== next build under a sanitized environment (env -i, fresh HOME, no inherited variables)"
  run_heavy hybrid-next-build "$MINUTES_NEXT" "$CTX" \
    env -i HOME="$CTX/.build-home" PATH="$NODE_BIN:/usr/bin:/bin:/usr/sbin:/sbin" \
       TERM=dumb NEXT_TELEMETRY_DISABLED=1 NODE_ENV=production \
       npm_config_update_notifier=false npm run build

  # postbuild already ran copy-standalone-assets: assert the entry set the production
  # startup requires, and the version the child will report.
  local standalone="$CTX/.next/standalone"
  [ -f "$standalone/custom-server.js" ] || die "standalone misses custom-server.js"
  [ -f "$standalone/server.js" ]        || die "standalone misses server.js"
  [ -f "$standalone/package.json" ]     || die "standalone misses package.json"
  [ -d "$standalone/.next/static" ] && [ -n "$(ls -A "$standalone/.next/static")" ] \
    || die "standalone misses .next/static assets"
  [ -d "$standalone/public" ]           || die "standalone misses public assets"
  local standalone_version
  standalone_version="$(node -p "JSON.parse(require('fs').readFileSync('$standalone/package.json','utf8')).version")"
  [ "$standalone_version" = "$VERSION" ] \
    || die "standalone version $standalone_version != repository version $VERSION (stale input?)"
  say "== standalone built: version $standalone_version, static/public/custom-server.js present"
}

# ---- step 2: Rust release front door --------------------------------------
build_rust() {
  say "== [2/4] Rust release front-door binary (current working tree, dirty work included)"
  run_heavy hybrid-cargo-release "$MINUTES_RUST" "$REPO/rust/app" cargo build --release --locked
  [ -x "$REPO/rust/target/release/record-launcher" ] \
    || die "release binary missing after cargo build --release"
  say "== release binary: rust/target/release/record-launcher"
}

# ---- step 3: assemble dist/ -----------------------------------------------
assemble() {
  say "== [3/4] assembling $DIST"
  mkdir -p "$DIST/bin" "$DIST/launch"

  cp -R "$CTX/.next/standalone" "$DIST/next-standalone"

  # Dockerfile-parity runtime deps: Next file tracing omits sibling files and path-loaded
  # packages; the production startup runs custom-server.js from the standalone root, so the
  # same omissions apply as in the container image. Repair from the repository install.
  local dep
  for dep in next node-forge sql.js node-machine-id undici; do
    [ -d "$DIST/next-standalone/node_modules/$dep" ] || \
      cp -R "$REPO/node_modules/$dep" "$DIST/next-standalone/node_modules/$dep"
  done
  [ -d "$DIST/next-standalone/open-sse" ] || cp -R "$REPO/open-sse" "$DIST/next-standalone/open-sse"
  if [ ! -d "$DIST/next-standalone/src/mitm" ]; then
    mkdir -p "$DIST/next-standalone/src"
    cp -R "$REPO/src/mitm" "$DIST/next-standalone/src/mitm"
  fi
  # Lazy runtime deps (loaded by open-sse/services/lazyRuntime.js on first use; Dockerfile
  # ships them pre-installed). Copy when present; otherwise document the lazy download.
  local lazy_note="shipped"
  if [ ! -d "$DIST/next-standalone/node_modules/playwright-core" ]; then
    if [ -d "$REPO/node_modules/playwright-core" ]; then
      cp -R "$REPO/node_modules/playwright-core" "$DIST/next-standalone/node_modules/playwright-core"
    else
      lazy_note="playwright-core absent from the build install; wreq-js/playwright-core are lazy-downloaded into DATA_DIR/runtime on first use"
    fi
  fi
  [ -d "$DIST/next-standalone/node_modules/wreq-js" ] || { [ -d "$REPO/node_modules/wreq-js" ] && \
      cp -R "$REPO/node_modules/wreq-js" "$DIST/next-standalone/node_modules/wreq-js"; } || true

  cp "$REPO/rust/target/release/record-launcher" "$DIST/bin/record-launcher"
  chmod 0755 "$DIST/bin/record-launcher"
  cp "$REPO/LICENSE" "$DIST/LICENSE" 2>/dev/null || true

  write_launch_docs "$lazy_note"

  local head binary_sha binary_bytes
  head="$(git -C "$REPO" rev-parse HEAD)"
  binary_sha="$(shasum -a 256 "$DIST/bin/record-launcher" | awk '{print $1}')"
  binary_bytes="$(stat -f %z "$DIST/bin/record-launcher" 2>/dev/null || stat -c %s "$DIST/bin/record-launcher")"
  MANIFEST_LAZY_NOTE="$lazy_note" MANIFEST_HEAD="$head" MANIFEST_VERSION="$VERSION" \
  MANIFEST_DIST="$DIST" MANIFEST_BINARY_SHA="$binary_sha" MANIFEST_BINARY_BYTES="$binary_bytes" \
    node <<'NODE'
const fs = require("fs");
const manifest = {
  artifact: "9router-hybrid-release",
  version: process.env.MANIFEST_VERSION,
  gitHead: process.env.MANIFEST_HEAD,
  generatedAt: new Date().toISOString(),
  components: {
    nextStandalone: "next-standalone/ (Next standalone server.js + custom-server.js + .next/static + public)",
    frontDoorBinary: {
      path: "bin/record-launcher",
      sha256: process.env.MANIFEST_BINARY_SHA,
      bytes: Number(process.env.MANIFEST_BINARY_BYTES),
    },
    launch: "launch/ (portable launch configuration and runbook)",
  },
  provenance: {
    repoPath: process.env.MANIFEST_DIST && null,
    note: "Built from the current working tree (uncommitted Rust work included). Next build ran in an isolated sanitized context: no .env files, no data directory, env -i with a fresh HOME.",
    lazyRuntime: process.env.MANIFEST_LAZY_NOTE,
  },
};
delete manifest.provenance.repoPath;
fs.writeFileSync(require("path").join(process.env.MANIFEST_DIST, "MANIFEST.json"), JSON.stringify(manifest, null, 2) + "\n");
NODE

  # Hash everything except this manifest of hashes itself.
  ( cd "$DIST" && find . -type f ! -name SHA256SUMS | LC_ALL=C sort | tr '\n' '\0' \
      | xargs -0 shasum -a 256 > SHA256SUMS )
  say "== SHA256SUMS written ($(wc -l < "$DIST/SHA256SUMS" | tr -d ' ') files)"
}

write_launch_docs() {
  local lazy_note="$1"
  cat > "$DIST/launch/README.md" <<EOF
# 9Router hybrid release $VERSION — portable launch configuration

One Rust front-door binary (\`bin/record-launcher\`) owns the public socket, the database and
the process lifecycle; the Next standalone server (\`next-standalone/custom-server.js\`) runs
as its private loopback child and answers everything the front door has not ported yet.

## Layout
- \`bin/record-launcher\` — front door (release build; carries the DATA_DIR-unset refusal).
- \`next-standalone/\` — the Next standalone distribution (server.js, custom-server.js,
  .next/static, public, node_modules subset, open-sse, src/mitm).
- \`MANIFEST.json\`, \`SHA256SUMS\` — provenance and hashes.

## Required environment (everything else is refused or defaulted)
| Variable | Meaning |
|---|---|
| \`NROUTER_RUN_MODE\` | must be \`production\` |
| \`NODE_ENV\` | must be \`production\` |
| \`DATA_DIR\` | absolute path, persistent database lives at \`DATA_DIR/db/data.sqlite\` |
| \`NROUTER_STANDALONE_DIR\` | absolute path to \`next-standalone/\` (must hold \`custom-server.js\` and \`server.js\`) |
| \`JWT_SECRET\` | >= 32 chars, not a known default |
| \`API_KEY_SECRET\` | >= 32 chars |
| \`MACHINE_ID_SALT\` | >= 32 chars |
| \`INITIAL_PASSWORD\` | >= 12 chars (initial dashboard password) |
| \`HOST\` | loopback during this phase (default \`127.0.0.1\`) |
| \`PORT\` | public port (default 20128) |

Forbidden: \`RUST_ANYTHING_FALLBACK_LOG\`, \`RUST_ANYTHING_FALLBACK_JOURNAL\` (production
refuses to start with them set — they record traffic), \`FRONT_DOOR_SHARED_SANDBOX\` (test
launcher only). Startup is fail-closed: bad config, a busy port, a database failure or a
child that never listens exits nonzero before serving.

## Launch (example, throwaway port — never use the dev port 20127 here)
\`\`\`bash
export NROUTER_RUN_MODE=production NODE_ENV=production
export DATA_DIR="\$PWD/data"                 # absolute path
export NROUTER_STANDALONE_DIR="\$PWD/next-standalone"  # absolute path
export JWT_SECRET="\$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n')"
export API_KEY_SECRET="\$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n')"
export MACHINE_ID_SALT="\$(head -c 32 /dev/urandom | od -An -tx1 | tr -d ' \\n')"
export INITIAL_PASSWORD="\$(head -c 18 /dev/urandom | base64)"
export HOST=127.0.0.1 PORT=20231
./bin/record-launcher
\`\`\`
Generate real secrets with a proper secret manager; the example is illustrative only.
\`launch/environment.example\` lists the variables as documentation — this package ships no
.env file and no credentials.

## Health, shutdown, lifecycle
- Readiness/health: \`GET /api/health\` -> \`{"ok":true}\` (front door answers itself).
- Stop: SIGTERM to the front door. The child group gets SIGTERM with a 5 s grace, then a
  forced group reap if the grace expires; the database is flushed and checkpointed first.
- A child that dies unexpectedly stops the front door nonzero (crash containment, P2).

## Operations
- Backup: stop the process, then copy \`DATA_DIR/db/data.sqlite\` (plus \`-wal\`/\`-shm\` if
  present). Usage logs live under \`~/.9router\` of the runtime user and follow \`HOME\`, not
  \`DATA_DIR\`.
- Upgrade: keep the previous \`dist/\` directory, replace the binary and/or standalone,
  restart. The database migrates on startup; test the new artifact against a COPY of the
  data directory before pointing the real one at it.
- Rollback: stop, restore the previous dist directory, restart.

## Scope caveats (read before trusting)
- This packaging proves distribution mechanics, version match, credential cleanliness and
  isolated smoke acceptance. It does NOT by itself prove production readiness (auth audit,
  shared-DB concurrency, migration/rollback on throwaway copies and provider validation are
  separate P2/P3 gates; see rust/PRODUCTION.md).
- Security note: the Next build embeds its own build-ephemeral preview-mode keys
  (\`previewModeSigningKey\`/\`previewModeEncryptionKey\` in
  \`.next/server/preview-props.json\` and \`prerender-manifest.json\`). They are random per
  build, created inside the sanitized build context, never derived from operator
  credentials, and unused at runtime (Next preview mode is not enabled). Rebuild to rotate
  them. \`.next/server/**/*.nft.json\` file manifests also embed build-machine absolute
  paths (metadata only).
- \`next-standalone/node_modules\` is cloned from the build host's install: the artifact is
  platform-local. Cross-platform distribution goes through the repository Dockerfile.
- ${lazy_note}
EOF
  cat > "$DIST/launch/environment.example" <<'EOF'
# Documentation only — copy nothing from this file. The package ships no .env and no
# credentials; fill every value from your own secret manager before launching.
NROUTER_RUN_MODE=production
NODE_ENV=production
DATA_DIR=/absolute/path/to/persistent/data
NROUTER_STANDALONE_DIR=/absolute/path/to/next-standalone
JWT_SECRET=<32+ random hex characters, unique per deployment>
API_KEY_SECRET=<32+ random hex characters>
MACHINE_ID_SALT=<32+ random hex characters>
INITIAL_PASSWORD=<12+ characters>
HOST=127.0.0.1
PORT=20128
EOF
}

# ---- step 4: gates ---------------------------------------------------------
run_gates() {
  say "== [4/4] artifact gates"
  local standalone="$DIST/next-standalone"

  local f required="custom-server.js server.js package.json .next/static public open-sse node_modules/undici node_modules/sql.js node_modules/next node_modules/node-machine-id"
  for f in $required; do
    [ -e "$standalone/$f" ] || die "gate: packaged standalone misses $f"
  done
  [ -x "$DIST/bin/record-launcher" ] || die "gate: front-door binary missing"
  [ -d "$DIST/launch" ] || die "gate: launch docs missing"

  local standalone_version
  standalone_version="$(node -p "JSON.parse(require('fs').readFileSync('$standalone/package.json','utf8')).version")"
  [ "$standalone_version" = "$VERSION" ] || die "gate: packaged version $standalone_version != $VERSION"
  manifest_version="$(node -p "JSON.parse(require('fs').readFileSync('$DIST/MANIFEST.json','utf8')).version")"
  [ "$manifest_version" = "$VERSION" ] || die "gate: MANIFEST version $manifest_version != $VERSION"
  say "== version gate: repository=$VERSION standalone=$standalone_version manifest=$manifest_version"

  local forbidden
  forbidden="$(find "$DIST" \( -name '.env' -o -name '.env.*' -o -name '*.env' -o -name '*.pem' \
      -o -name 'id_rsa*' -o -name '*.sqlite' -o -name '*.sqlite-*' \) -print 2>/dev/null)"
  [ -z "$forbidden" ] || die "gate: forbidden files inside the artifact:\n$forbidden"
  [ ! -d "$DIST/data" ] || die "gate: a data directory got into the artifact"
  say "== environment gate: no .env/keys/sqlite/data files in the artifact"

  say "== secret scan (rust/testkit/scan-secrets.mjs over the artifact's content files)"
  # scan-secrets.mjs is a line-based pattern scanner. Verified against the first packaged
  # artifact, these generated classes can never scan clean and are excluded from the scan
  # (each hit was individually triaged as structural, not a credential):
  #   - SHA256SUMS: the digest list itself (every line is a 64-hex digest; paths in the
  #     list legitimately contain "task-async"/"key"/"token" substrings).
  #   - *.nft.json, *.meta: Next file-trace/route-cache manifests (build-machine paths and
  #     per-build route hashes).
  #   - .next/server/{prerender-manifest.json,server-reference-manifest.json,
  #     server-reference-manifest.js,preview-props.json}: per-build module hashes and
  #     Next's build-ephemeral preview-mode keys (generated fresh in the sanitized build
  #     context; never operator credentials — noted as a caveat in launch/README.md).
  #   - .next compiled bundles (server/app, server/chunks, static): minified single-line
  #     files where the key-like-hex heuristic matches math constants (e.g. LN10) and
  #     per-build module IDs. The credential control for compiled output is upstream:
  #     the sanitized context (no .env, no data dir, env -i) is a hard gate in this script.
  # Everything else — open-sse, public, launch docs, src/mitm, standalone entry files —
  # must scan CLEAN (node_modules stays skipped by the scanner's own rule).
  local rc_scan=0 scanned
  scanned="$(cd "$DIST" && find . -type f \
      ! -path '*/node_modules/*' \
      ! -name 'SHA256SUMS' \
      ! -name '*.nft.json' \
      ! -name '*.meta' \
      ! -path './next-standalone/.next/server/app/*' \
      ! -path './next-standalone/.next/server/chunks/*' \
      ! -path './next-standalone/.next/static/*' \
      ! -name 'prerender-manifest.json' \
      ! -name 'server-reference-manifest.json' \
      ! -name 'server-reference-manifest.js' \
      ! -name 'preview-props.json' \
      | wc -l | tr -d ' ')"
  say "== scanning $scanned content files (manifest/compiled-bundle classes excluded — see rust/packaging/README.md)"
  ( cd "$DIST" && find . -type f \
      ! -path '*/node_modules/*' \
      ! -name 'SHA256SUMS' \
      ! -name '*.nft.json' \
      ! -name '*.meta' \
      ! -path './next-standalone/.next/server/app/*' \
      ! -path './next-standalone/.next/server/chunks/*' \
      ! -path './next-standalone/.next/static/*' \
      ! -name 'prerender-manifest.json' \
      ! -name 'server-reference-manifest.json' \
      ! -name 'server-reference-manifest.js' \
      ! -name 'preview-props.json' \
      -print0 | LC_ALL=C sort -z | xargs -0 node "$REPO/rust/testkit/scan-secrets.mjs" ) || rc_scan=1
  [ "$rc_scan" -eq 0 ] || die "gate: secret scan reported hits above — triage before shipping"
  say "== secret scan clean over $scanned content files"
}

# ---- optional: isolated smoke acceptance -----------------------------------
run_smokes() {
  say "== [smoke] production-startup-smoke + production-lifecycle-smoke on the packaged artifact"
  local rc=0
  NROUTER_SMOKE_BINARY="$DIST/bin/record-launcher" \
  NROUTER_SMOKE_STANDALONE_DIR="$DIST/next-standalone" \
    node "$REPO/rust/testkit/production-startup-smoke.mjs" || rc=1
  NROUTER_SMOKE_BINARY="$DIST/bin/record-launcher" \
  NROUTER_SMOKE_STANDALONE_DIR="$DIST/next-standalone" \
    node "$REPO/rust/testkit/production-lifecycle-smoke.mjs" || rc=1
  [ "$rc" -eq 0 ] || die "smoke: at least one smoke failed against the packaged artifact"
  say "== smokes PASS"
}

# ---- run -------------------------------------------------------------------
# Fresh-only: both heavy steps always run; there is no resume into a used --out.
build_next
build_rust
assemble
run_gates
if [ "$SMOKE" -eq 1 ]; then run_smokes; fi

say ""
say "PACKAGING OK: version $VERSION"
say "  artifact: $DIST"
say "  next-standalone: $DIST/next-standalone"
say "  front-door binary: $DIST/bin/record-launcher"
say "  manifest/hashes: $DIST/MANIFEST.json, $DIST/SHA256SUMS"
say "  launch docs: $DIST/launch/README.md"
[ "$SMOKE" -eq 1 ] || say "  note: --smoke not given; run the two smokes with NROUTER_SMOKE_BINARY/NROUTER_SMOKE_STANDALONE_DIR before acceptance"
say "  packaging alone does not certify production readiness (see rust/PRODUCTION.md)"
