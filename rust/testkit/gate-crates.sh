#!/bin/bash
# The lead's check of bridged crates: one line per crate, from the tool, never from a report.
# Usage: bash rust/testkit/gate-crates.sh <crate-name-under-rust>...
# A line reads: <crate>: GATE pass|FAIL behavior <matched>/<total> [failed: <checks>] [| loosening]
# then: tests (the generated bindings carry 3 of their own), the 130-column gate, the stubs left
# in the port, and fmt.
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$HOME/.cargo/bin:$PATH
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
W="${HERMES_SCRATCH:-/Users/honnguyen/.hermes/cache/scratch}/gate-crates"
mkdir -p "$W"
cd "$REPO" || exit 2
# One build directory for every crate: the tool and cargo both honour the variable (a build
# directory per crate had grown to 23 GB and filled the disk). Absolute: the script changes dir.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/rust/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"   # ADR-036: four rustc at a time
passed=()   # only a crate whose gate PASSED is copied into the shared crate
for crate in "$@"; do
  dir="rust/$crate"
  if [ ! -f "$dir/rust-anything.json" ]; then
    echo "$crate: no such crate"
    continue
  fi
  # ADR-036: the record loaded the original with Node preloads (the `@/` alias loader, for four
  # crates also the crypto shim); the gate's held-out check runs the original again and needs the
  # same ones. One argument per line in rust/<crate>/node-args.txt.
  nodeargs=()
  if [ -f "$dir/node-args.txt" ]; then
    while read -r arg; do [ -n "$arg" ] && nodeargs+=(--node-arg="$arg"); done < "$dir/node-args.txt"
  fi
  # ADR-034: a crate recorded under the environment pin exports the pin values for the gate too
  # (its held-out check runs the original again).
  if [ -f "$dir/node-args.txt" ] && grep -q 'env-pin-register' "$dir/node-args.txt"; then
    # shellcheck disable=SC1091
    . rust/testkit/env-pin.env
  fi
  # Extra arguments the gate itself needs, one per line in rust/<crate>/gate-flags.txt: so far only
  # `--accept-smaller-recording`, for a recording the lead made from drafted inputs and the
  # recorder's generated cases without `--from-tests` (fewer cases than the vitest capture it
  # replaced, by decision: see PLAYBOOK, "A recording without the test capture").
  gateflags=()
  if [ -f "$dir/gate-flags.txt" ]; then
    while read -r arg; do [ -n "$arg" ] && gateflags+=("$arg"); done < "$dir/gate-flags.txt"
  fi
  bash rust/testkit/heavy.sh --ram-gb 8 --minutes 25 --label "gate $crate" rust-anything gate "$dir" --json "${nodeargs[@]}" "${gateflags[@]}" > "$W/$crate.gate.json" 2> "$W/$crate.gate.err"
  verdict=$(python3 rust/testkit/gate-line.py "$W/$crate.gate.json")
  echo "$verdict" | sed "s|^.* GATE |$crate: GATE |"
  case "$verdict" in *"GATE pass"*) passed+=("$crate") ;; esac
  tests=$(bash rust/testkit/heavy.sh --ram-gb 6 --minutes 15 --label "test $crate" cargo test --quiet --manifest-path "$dir/Cargo.toml" 2>&1 | grep -E '^test result' \
    | awk '{s+=$4; f+=$6} END {print s+0 " passed, " f+0 " failed"}')
  long=$(for f in "$dir"/src/port.rs "$dir"/src/port/*.rs; do
    [ -f "$f" ] && awk 'length($0) > 130 && $0 !~ /^[[:space:]]*"/' "$f" | wc -l | tr -d ' '
  done | awk '{s+=$1} END {print s+0}')
  stubs=$(cat "$dir/src/port.rs" "$dir"/src/port/*.rs 2>&1 | grep -c '^[[:space:]]*\(unimplemented\|todo\)!')
  fmt=$(cargo fmt --check --manifest-path "$dir/Cargo.toml" >/dev/null 2>&1 && echo ok || echo FAIL)
  # `remove` on a serde_json map moves the LAST key into the freed place: `delete obj.key` in
  # the source keeps the order of the other keys, so a port needs `shift_remove` (found in four
  # gated crates on 2026-12-12; none of their recorded cases had noticed).
  mapremove=$(cat "$dir/src/port.rs" "$dir"/src/port/*.rs 2>&1 | grep -v 'pinned' \
    | grep -c '\.remove(' )
  echo "    tests: $tests; lines over 130: $long; stubs: $stubs; fmt: $fmt; map-remove: $mapremove"
  # The port's size against its source: a port far SHORTER than a file with logic passed its
  # cases without porting them (nr-translator-deepseek-web-tools answered the whole DeepSeek
  # parser with a call into another crate), so the ratio is read on every line.
  python3 - "$W/$crate.gate.json" "$dir" <<'EOF'
import json, os, re, sys
text = open(sys.argv[1], encoding="utf-8").read()
try:
    report = json.loads(text[text.find("{"):])
    detail = next(c.get("detail", "") for c in report["checks"] if c.get("name") == "size")
except Exception:
    sys.exit(0)
match = re.search(r"(\d+) lines of Rust", str(detail))
if not match:
    sys.exit(0)
rust = int(match.group(1))
# The gate counts port.rs; the private modules under src/port/ (not the generated pinned.rs,
# not a data module) are the port too.
portdir = os.path.join(sys.argv[2], "src", "port")
for name in (os.listdir(portdir) if os.path.isdir(portdir) else []):
    if name.endswith(".rs") and name not in ("pinned.rs", "data.rs"):
        rust += sum(1 for _ in open(os.path.join(portdir, name), errors="replace"))
# The gate counts the unit WITH the files it imports; the lead's rule reads the port against its
# OWN file (a translator's import closure is 27,000 lines, its file 300).
source = 0
try:
    manifest = json.load(open(os.path.join(sys.argv[2], "rust-anything.json")))
    unit = os.path.normpath(os.path.join(sys.argv[2], manifest.get("root", "."), manifest["unit"]))
    if os.path.isfile(unit):
        source = sum(1 for _ in open(unit, errors="replace"))
    else:
        for folder, _, names in os.walk(unit):
            source += sum(sum(1 for _ in open(os.path.join(folder, n), errors="replace"))
                          for n in names if n.endswith((".js", ".ts", ".mjs")))
except Exception:
    source = 0
ratio = rust / source if source else 0.0
# A table-heavy source (an exported data table the port carries as a data module) makes the
# ratio small without any shortcut: say so instead of flagging SHORT.
data = 0
portdir = os.path.join(sys.argv[2], "src", "port")
for name in (os.listdir(portdir) if os.path.isdir(portdir) else []):
    if name == "data.rs" or name.endswith(".json"):
        data = max(data, os.path.getsize(os.path.join(portdir, name)))
note = f"  (data module {data // 1024} KB: table-heavy source)" if data >= 10240 else ""
short = "" if data >= 10240 else ("  <- SHORT: read the port for a shortcut" if source >= 100 and ratio < 0.4 else "")
print(f"    size: {rust} lines of Rust for {source} of its own file ({ratio:.1f}x){note}{short}")
EOF
  # How much of the PORTED functions the recorded cases ran (rust/testkit/coverage-of-ported.py
  # reads what the recorder stored). A high `behavior N/N` on a thin recording proves little:
  # the generated cases of nr-utils-ollama-transform never entered the function's body.
  python3 rust/testkit/coverage-of-ported.py "$crate"
done
# ADR-032: a gated crate is copied into the shared crate (byte-identical, imports rewritten) and
# the shared crate's fmt, tests and clippy are run once at the end, so a dependent never builds on
# a half-synced shared crate and the lead never forgets the sync.
if [ "${#passed[@]}" -gt 0 ]; then
  # `sync <crates>`: the gated crates become modules of the shared crate (ADR-032); an external
  # crate a member uses must already be in rust/nr-xlate-shared/Cargo.toml (the lines below fail
  # loudly when it is not). A crate that FAILED its gate is never synced: a failing member broke
  # the shared crate's clippy once (2026-12-13).
  bash rust/testkit/sync-shared-ports.sh sync "${passed[@]}" > /dev/null
  bash rust/testkit/heavy.sh --ram-gb 6 --minutes 15 --label "shared fmt" cargo fmt --check --manifest-path rust/nr-xlate-shared/Cargo.toml > /dev/null 2>&1 && echo "shared: fmt ok" || echo "shared: fmt FAIL"
  shared_tests=$(bash rust/testkit/heavy.sh --ram-gb 6 --minutes 15 --label "shared test" cargo test --quiet --manifest-path rust/nr-xlate-shared/Cargo.toml 2>&1 | grep -E '^test result' | awk '{s+=$4; f+=$6} END {print s+0 " passed, " f+0 " failed"}')
  echo "shared: tests $shared_tests"
  bash rust/testkit/heavy.sh --ram-gb 6 --minutes 15 --label "shared clippy" cargo clippy --quiet --manifest-path rust/nr-xlate-shared/Cargo.toml --all-targets -- -D warnings > /dev/null 2>&1 && echo "shared: clippy ok" || echo "shared: clippy FAIL"
fi
