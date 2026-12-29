#!/bin/bash
# Build rust-anything 5.2.0 with the import-walk fix (ADR-036) from the copy the cargo registry
# holds, into rust/target/ra-patched/rust-anything (git-ignored). Nothing global is touched: the
# port's scripts use this build only when RUST_ANYTHING_BINDIR names its directory (heavy.sh puts
# it first on PATH). Why the fix exists: rust/testkit/RA-PATCHED.md.
# Usage: bash rust/testkit/build-ra-patched.sh            (about 2 minutes, about 2 GB of RAM)
#        then: export RUST_ANYTHING_BINDIR=/Users/honnguyen/Workspace/9router/rust/target/ra-patched
set -e
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$HOME/.cargo/bin:$PATH
SRC="$(ls -d "$HOME"/.cargo/registry/src/*/rust-anything-5.2.0 2> /dev/null | head -n 1)"
if [ -z "$SRC" ]; then
  echo "no rust-anything-5.2.0 source in the cargo registry (it arrives with: cargo install rust-anything)" >&2
  exit 1
fi
WORK="$HOME/.hermes/cache/scratch/ra-patched-build-$(date +%Y%m%d-%H%M%S)"
OUT="$REPO/rust/target/ra-patched"
export CARGO_TARGET_DIR="$REPO/rust/target/ra-patched-target"
mkdir -p "$WORK" "$OUT"
cp -R "$SRC" "$WORK/src"
chmod -R u+w "$WORK/src"
patch --forward "$WORK/src/src/gate.rs" "$REPO/rust/testkit/patches/rust-anything-5.2.0-import-walk.diff"
patch --forward "$WORK/src/src/bridge.rs" "$REPO/rust/testkit/patches/rust-anything-5.2.0-shared-js.diff"
cargo build --offline --quiet --manifest-path "$WORK/src/Cargo.toml" --bin rust-anything
cp "$CARGO_TARGET_DIR/debug/rust-anything" "$OUT/rust-anything"
echo "built $OUT/rust-anything"
"$OUT/rust-anything" --version
