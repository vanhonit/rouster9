#!/bin/bash
# Drop a `mut` the generator puts on an empty `after` map in src/lib.rs.
#
# WHY: for an exported function whose port takes a `stdout: &mut String` (a function of the
# original that prints) and no other mutable argument, `rust-anything` generates
#     let mut after = serde_json::Map::new();
# and never inserts into `after`: the map goes into the case answer as it is. rustc reports
# `unused_mut` on it, and the gate's clippy check (`-D warnings`) fails on a file nobody may
# edit by hand (seen on nr-utils-debug-log and nr-utils-request-logger). This script is the
# repair: it removes the `mut` exactly where nothing mutates the map. It changes no behavior.
# Idempotent. Run it after `bridge` and after every `rust-anything refresh` (both regenerate
# src/lib.rs), then build again.
# Usage: bash rust/testkit/unmut-unused-after.sh <crate-name-under-rust>...
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO" || exit 2
for crate in "$@"; do
  lib="rust/$crate/src/lib.rs"
  if [ ! -f "$lib" ]; then
    echo "$crate: not a bridged crate (no src/lib.rs)"
    continue
  fi
  python3 - "$lib" "$crate" <<'EOF'
import re
import sys

path, crate = sys.argv[1], sys.argv[2]
lines = open(path, encoding="utf-8").read().split("\n")
declaration = re.compile(r"^\s*let mut after = serde_json::Map::new\(\);$")
# What makes a `mut` on the map necessary.
mutation = re.compile(r"after\.(insert|extend|remove|entry|clear|retain|append|shift_remove)\(|&mut after")
repaired = 0
for index, line in enumerate(lines):
    if not declaration.match(line):
        continue
    end = index + 1
    while end < len(lines) and not lines[end].startswith("}"):
        end += 1
    if not any(mutation.search(other) for other in lines[index + 1 : end]):
        lines[index] = line.replace("let mut after", "let after", 1)
        repaired += 1
if repaired:
    open(path, "w", encoding="utf-8").write("\n".join(lines))
print(f"{crate}: {repaired} empty `after` map(s) no longer `mut`")
EOF
done
