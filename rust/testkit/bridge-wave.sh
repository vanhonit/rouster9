#!/bin/bash
# Bridge every file of a wave as its own crate (ADR-031), then record each one inside the RAM
# budget (ADR-036), through rust/testkit/heavy.sh. Export RUST_ANYTHING_BINDIR (rust/testkit/
# RA-PATCHED.md) first: the installed rust-anything never finishes a record of a file that imports
# open-sse/translator/index.js (29.4 GB and a frozen machine on 2026-12-12).
# The class of a file (rust/testkit/closure-class.py) decides one thing only:
#   S, L, W  --count 200 generated cases per function plus the captured calls of
#             rust/testkit/inputs/<crate>.jsonl when that file exists
#   S, L     also every call the vitest suite makes (2 workers)
#   W        no test run: the suite reaches a pair translator only through the hub, so it captures
#             nothing there (0 calls in 63 minutes on 2026-12-12)
#   H        open-sse/translator/index.js: not recorded by this script. The lead records it by
#             hand, last and alone; its composition proof is the harness of ADR-037
# Every record loads the original with the testkit's alias loader (`@/` -> src/, extensionless
# relatives, node-machine-id interop): the tool reads `paths` from a tsconfig, the repository has a
# jsconfig. Isolated HOME (ADR-014). Node v24.19.0.
# Usage: bash bridge-wave.sh <list-file>    (each line: <source-file> <crate-name> [<keep-arg>...])
cd /Users/honnguyen/Workspace/9router || exit 1
REPO="$(pwd -P)"
W=/Users/honnguyen/.hermes/cache/scratch/lead2
HEAVY="bash rust/testkit/heavy.sh"
LIST="$1"
OUT="$W/bridge-wave-$(basename "$LIST" .txt).log"
mkdir -p "$W/home-record"
: > "$OUT"
while read -r src name keeps; do
  [ -z "$src" ] && continue
  case "$src" in \#*) continue ;; esac
  class=$(python3 rust/testkit/closure-class.py "$src" 2>&1 | tail -n 1)
  case "$class" in
    H) echo "$name: NOT IN A WAVE ($src is recorded by hand, last and alone; ADR-037)" >> "$OUT"; continue ;;
    S|L|W) ;;
    *) echo "$name: CLASS FAILED ($class)" >> "$OUT"; continue ;;
  esac
  if [ -e "rust/$name" ]; then
    echo "$name: already bridged" >> "$OUT"
  else
    keepargs=()
    # A token of the list line that starts with `--` is a bridge argument (for example `--force`
    # for a unit `analyze` marked blocked, such as every file of open-sse/services); any other is
    # an export kept in JavaScript.
    for k in $keeps; do case "$k" in --*) keepargs+=("$k") ;; *) keepargs+=(--keep "$k") ;; esac; done
    # ADR-036: the bridge itself is light; it runs through heavy.sh for one PATH and one build directory.
    if $HEAVY --ram-gb 6 --minutes 20 --label "bridge $name" rust-anything bridge . "$src" --end-state scaffold --name "$name" "${keepargs[@]}" > "$W/bridge-$name.log" 2>&1; then
      echo "$name: bridged" >> "$OUT"
    else
      echo "$name: BRIDGE FAILED (see $W/bridge-$name.log)" >> "$OUT"
      continue
    fi
  fi
  # The wire fast path of the generated index.cjs cannot carry a Map or a Set answer: every crate
  # gets the fix right after its bridge (see the two scripts).
  bash rust/testkit/revive-wire-markers.sh "$name" > "$W/revive-$name.log" 2>&1
  bash rust/testkit/unique-wire-names.sh "$name" > "$W/unique-$name.log" 2>&1
  if [ "$class" = W ] && [ -f "rust/$name/cases.jsonl" ]; then
    echo "$name: already recorded ($(wc -l < "rust/$name/cases.jsonl" | tr -d ' ') cases), class W" >> "$OUT"
    continue
  fi
  # Every preload the crate's recording needs: the alias loader, plus rust/<crate>/node-args.txt
  # when it exists (the crypto shim for a unit that draws `crypto.randomUUID()`), so a re-record
  # and the gate's held-out check load the original the same way.
  recipe=(--count 200)
  if [ -f "rust/$name/node-args.txt" ]; then
    while read -r arg; do [ -n "$arg" ] && recipe+=("--node-arg=$arg"); done < "rust/$name/node-args.txt"
  else
    recipe+=("--node-arg=--import=$REPO/rust/testkit/alias-loader.mjs")
  fi
  # ADR-034: the environment pin values for a crate whose recording loads the pin preload.
  pinenv=()
  if [ -f "rust/$name/node-args.txt" ] && grep -q 'env-pin-register' "rust/$name/node-args.txt"; then
    while read -r line; do case "$line" in 'export '*) pinenv+=("${line#export }") ;; esac; done < rust/testkit/env-pin.env
  fi
  tests=()
  if [ "$class" != W ]; then
    tests=(--from-tests -- tests/node_modules/.bin/vitest run --config tests/vitest.config.js \
      tests/unit tests/translator --exclude '**/real/**' --exclude '**/embeddings.cloud.test.js' \
      --exclude '**/xai-oauth-service.test.js' --maxWorkers=2)
  fi
  if [ -f "rust/testkit/inputs/$name.jsonl" ]; then recipe+=(--inputs "rust/testkit/inputs/$name.jsonl"); fi
  cap=8; [ "$class" = W ] && cap=6
  $HEAVY --ram-gb "$cap" --minutes 20 --label "record $name" env -u RUN_REAL "${pinenv[@]}" HOME="$W/home-record" \
    DATA_DIR="$W/home-record/.9router" rust-anything record "rust/$name" --pin-clock \
    "${recipe[@]}" "${tests[@]}" > "$W/record-$name.log" 2>&1
  rc=$?
  cases=$(wc -l < "rust/$name/cases.jsonl" 2>&1 | tr -d ' ')
  echo "$name: record exit=$rc cases=$cases class=$class $(grep -o 'CAPPED label=.*' "$W/record-$name.log" | tail -n 1)" >> "$OUT"
done < "$LIST"
echo DONE >> "$OUT"
