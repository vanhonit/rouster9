#!/bin/bash
# Make the binary wire of a bridged crate carry JS Map and Set values like its JSON path does.
#
# WHY: `rust-anything bridge` generates two ways into the port. The JSON path revives the marker
# objects the recordings use (`{"$map": [[k, v]]}` becomes a Map, `{"$set": [...]}` a Set). The
# binary wire is tried first and writes such an answer as a plain object with the key `$map`, so
# a port that returns a Map marker reaches the caller as a marker-shaped plain object and the
# recording escapes it under `$object` (seen on nr-concerns-kiro-conversation: 31 mismatches of
# `$.nameMap.$map`). This applies the same `revive` to every wire decoder of the crate's
# index.cjs. Idempotent. Run it after `bridge` and after every `rust-anything refresh` (both
# regenerate index.cjs). Usage: bash rust/testkit/revive-wire-markers.sh <crate-name-under-rust>...
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$REPO" || exit 2
for crate in "$@"; do
  file="rust/$crate/index.cjs"
  if [ ! -f "$file" ]; then
    echo "$crate: no index.cjs"
    continue
  fi
  before=$(grep -c '^return revive(t)$' "$file")
  # A decoder of a plain dynamic value ends with `t = rDyn()` then `return t`; a decoder of a
  # typed shape (an object with known keys, `t = o0`) ends with a bare `return t`: both need it.
  sed -i '' -e '/^t = rDyn()$/{n;s/^return t$/return revive(t)/;}' -e 's/^return t$/return revive(t)/' "$file"
  after=$(grep -c '^return revive(t)$' "$file")
  if node --check "$file"; then
    echo "$crate: wire decoders revived: $after (new: $((after - before)))"
  else
    echo "$crate: PATCH BROKE index.cjs (node --check failed): restore it with rust-anything refresh"
  fi
done
