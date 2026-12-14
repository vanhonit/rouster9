#!/bin/bash
# A3 full gate, from the real tree: build, unit tests, clippy, line-length gate, every scenario.
# Writes one summary line per step to $OUT and the full output of a failing step next to it.
# Usage: bash rust/testkit/a3-full-gate.sh [--no-build]
# Run as bash rust/testkit/heavy.sh --ram-gb 8 --minutes 120 --label a3-full-gate bash rust/testkit/a3-full-gate.sh <out>
# with terminal(background=true, notify=true).
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
SCRATCH="${HERMES_SCRATCH:-/Users/honnguyen/.hermes/cache/scratch}"
export CARGO_TARGET_DIR="${A3_LEAD_TARGET:-$SCRATCH/a3-tgt-lead}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export NR_DB_PROBE="$CARGO_TARGET_DIR/debug/examples/probe"
OUT="${1:-$SCRATCH/a3-full-gate.out}"
cd "$REPO" || exit 2
: > "$OUT"
say() { echo "$*" | tee -a "$OUT"; }

if [ "${2:-}" != "--no-build" ]; then
  if cargo build --quiet --manifest-path rust/nr-db/Cargo.toml --example probe 2> "$SCRATCH/a3-gate-build.err"; then
    say "build: OK"
  else
    say "build: FAIL (see $SCRATCH/a3-gate-build.err)"
    grep -E "^error" -A8 "$SCRATCH/a3-gate-build.err" | grep -E "^error|-->" | head -12 | tee -a "$OUT"
    exit 1
  fi
fi

say "unit tests: $(cargo test --quiet --manifest-path rust/nr-db/Cargo.toml 2>&1 | grep -E '^test result' | awk '{s+=$4; f+=$6} END {print s " passed, " f " failed"}')"

clippy="$(cargo clippy --quiet --manifest-path rust/nr-db/Cargo.toml --all-targets -- -D warnings 2>&1 \
  | grep -E '^(error|warning)' -A5 | grep -E '^(error|warning)|-->' | paste - - | sed -E 's/[[:space:]]+--> /  /')"
if [ -z "$clippy" ]; then say "clippy: OK"; else say "clippy: $(printf '%s\n' "$clippy" | grep -c '^error') findings"; printf '%s\n' "$clippy" | tee -a "$OUT"; fi

long=""
for f in rust/nr-db/src/*.rs rust/nr-db/src/repos/*.rs rust/nr-db/examples/probe.rs; do
  n=$(awk 'length($0) > 130 && $0 !~ /^[[:space:]]*"/' "$f" | wc -l | tr -d ' ')
  [ "$n" != "0" ] && long="$long $f($n)"
done
if [ -z "$long" ]; then say "line length (130): OK"; else say "line length (130):$long" | tee -a "$OUT"; fi

run_scenarios() {
  runtime="$1"
  pass=0
  fail=0
  failed=""
  for s in $(node rust/testkit/a3-diff.mjs --list 2>&1 | awk '/ ops$/{print $1}'); do
    if node rust/testkit/a3-diff.mjs --only "$s" --runtime "$runtime" > "$SCRATCH/a3-$runtime-$s.out" 2>&1; then
      pass=$((pass + 1))
    else
      fail=$((fail + 1))
      failed="$failed $s"
      say "FAIL $runtime $s: $(grep -m1 "^| $s" "$SCRATCH/a3-$runtime-$s.out" | sed 's/<br>/\n    /g' | cut -c1-420 | head -5 | tr '\n' ' ')"
    fi
  done
  say "scenarios ($runtime runtime): $pass passed, $fail failed${failed:+ (failed:$failed)}"
}

run_scenarios probe
run_scenarios production
