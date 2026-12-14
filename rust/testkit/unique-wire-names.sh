#!/bin/bash
# Give the wire helpers of a bridged crate names no other crate can shadow.
#
# WHY: a bridged crate that depends on another BRIDGED crate (a Cargo path dependency on its
# port module) links that crate's napi registrations too: the built module then exports the
# dependency's functions AND its `rustAnythingWireInit` / `rustAnythingWireFlush`, and the
# dependency's init shadows the crate's own. The crate's wire state is never registered and
# every case fails with `rust-anything: the wire buffers are not registered` (seen on
# nr-concerns-claude-message, which depends on nr-concerns-finish-reason). With a per-crate
# suffix the crate's index.cjs always calls its own helpers. Idempotent. Run it after `bridge`
# and after every `rust-anything refresh` (both regenerate the two files), then build again.
# Usage: bash rust/testkit/unique-wire-names.sh <crate-name-under-rust>...
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO" || exit 2
for crate in "$@"; do
  dir="rust/$crate"
  if [ ! -f "$dir/index.cjs" ] || [ ! -f "$dir/src/lib.rs" ]; then
    echo "$crate: not a bridged crate (no index.cjs or no src/lib.rs)"
    continue
  fi
  snake=$(printf '%s' "$crate" | tr '-' '_')
  sed -i '' -e "s/js_name = \"rustAnythingWireInit\"/js_name = \"rustAnythingWireInit_$snake\"/" \
            -e "s/js_name = \"rustAnythingWireFlush\"/js_name = \"rustAnythingWireFlush_$snake\"/" \
            "$dir/src/lib.rs"
  sed -i '' -e "s/native\\.rustAnythingWireInit(/native.rustAnythingWireInit_$snake(/g" \
            -e "s/native\\.rustAnythingWireFlush()/native.rustAnythingWireFlush_$snake()/g" \
            "$dir/index.cjs"
  lib=$(grep -c "rustAnythingWireInit_$snake\|rustAnythingWireFlush_$snake" "$dir/src/lib.rs")
  js=$(grep -c "rustAnythingWireInit_$snake\|rustAnythingWireFlush_$snake" "$dir/index.cjs")
  if node --check "$dir/index.cjs" && [ "$lib" -ge 2 ] && [ "$js" -ge 2 ]; then
    echo "$crate: wire helpers named rustAnythingWireInit_$snake / rustAnythingWireFlush_$snake (lib.rs $lib, index.cjs $js)"
  else
    echo "$crate: PATCH INCOMPLETE (lib.rs $lib, index.cjs $js): restore with rust-anything refresh"
  fi
done
