#!/bin/bash
# Run one heavy command of the port inside the RAM budget (ADR-036): Node v24.19.0, the shared
# build directory, 4 rustc jobs, a 3 GB Node heap cap, then rust/testkit/capped.py (RAM and time
# cap). Exit 95 = not started (machine too loaded or disk too full), 97 = RAM cap, 98 = time cap,
# 99 = the sentinel's STOP marker: report the line, never retry with a higher cap.
# Usage: bash rust/testkit/heavy.sh [--ram-gb N] [--minutes N] [--label TEXT] <command> [args...]
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$HOME/.cargo/bin:$PATH
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
# ADR-036: the build of rust-anything with the import-walk fix (rust/testkit/RA-PATCHED.md) is the
# default while rust/target/ra-patched exists; RUST_ANYTHING_BINDIR names another directory. The
# installed binary stays untouched and is used only when that directory is absent.
RUST_ANYTHING_BINDIR="${RUST_ANYTHING_BINDIR:-$REPO/rust/target/ra-patched}"
[ -d "$RUST_ANYTHING_BINDIR" ] && export PATH="$RUST_ANYTHING_BINDIR:$PATH"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/rust/target}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
export NODE_OPTIONS="${NODE_OPTIONS:---max-old-space-size=3072}"
exec python3 "$REPO/rust/testkit/capped.py" --repo "$REPO" "$@"
