#!/bin/bash
# Assemble `rust/nr-xlate-shared` from gated per-file ports, or verify it is in sync.
#
# WHY (ADR-032): `rust-anything gate` refuses a bridged crate that depends on another bridged
# crate (its build.rs runs code at build time), so a port cannot call a sibling port through a
# Cargo path dependency. The shared plain crate holds byte-identical copies of the port modules
# of the per-file crates (`src/port.rs` becomes `src/<crate name without nr-, dashes as
# underscores>.rs`, `src/port/*.rs` its submodules), plus copies of the generated `js.rs` and
# `utf16.rs` so `crate::js::...` and `crate::utf16::...` resolve unchanged. A dependent crate
# calls `nr_xlate_shared::concerns_finish_reason::from_open_ai_finish`. Each member keeps its
# own gate as the proof of the logic; this crate is only the way to reach it.
#
# A member file differs from its origin in two path rewrites and nothing else (`member_text`):
# `crate::port::` becomes `crate::<module>::` (the member's own submodules), and
# `nr_xlate_shared::` becomes `crate::` (a member that calls a sibling through the shared crate
# from inside it). Every dependency a member uses beyond the shared crate's own must be listed
# in `rust/nr-xlate-shared/Cargo.toml` (the sync does not read member manifests).
#
#   bash rust/testkit/sync-shared-ports.sh sync <crate-name-under-rust>...   copy the given crates
#   bash rust/testkit/sync-shared-ports.sh check                             every module identical to its origin?
# Nothing is deleted: a module file whose origin is gone is reported as stale.
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
SHARED="$REPO/rust/nr-xlate-shared"
cd "$REPO" || exit 2
mode="${1:-check}"
[ "$mode" = sync ] || [ "$mode" = check ] || { sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 2; }

origin_of() { # module name -> crate name
  printf 'nr-%s' "$(printf '%s' "$1" | tr '_' '-')"
}

# Modules written by hand in the shared crate, with no per-file origin crate. Edit this list by
# hand; `check` names each one and never compares it.
#   catalog             re-export of nr-catalog (ADR-032: bridged crates reach it only here)
#   providers_registry  verbatim PROVIDERS table of open-sse/providers/index.js (ADR-041)
HAND_MODULES="catalog providers_registry"

member_text() { # <file> <module>: the file as the shared crate holds it
  # A member's `pinned.rs` (its recorded clock and random source) becomes a re-export of the
  # crate-wide `rng` module: the original has ONE Math.random stream per process, so composed
  # members must draw from one stream too, or a call through two members (the session manager,
  # then a pair translator) sees a different sequence than JS does (ADR-037, composition).
  if [ "$(basename "$1")" = pinned.rs ]; then
    printf '%s\n' "//! The member's recorded clock and random source: one stream for the whole shared crate." \
      "#![allow(unused_imports)]" "pub use crate::rng::*;"
    return
  fi
  # Two path rewrites, then rustfmt: the rewrite `nr_xlate_shared::` -> `crate::` can move an
  # import to another place in the import order, and the shared crate is kept formatted.
  sed -e "s/crate::port::/crate::$2::/g" -e "s/nr_xlate_shared::/crate::/g" "$1" \
    | rustfmt --edition 2024 --emit stdout 2>/dev/null
}

write_lib() {
  local modules
  modules=$(ls "$SHARED/src" | grep '\.rs$' | grep -v '^lib\.rs$' | sed 's/\.rs$//' | sort)
  {
    echo "//! Shared port modules, assembled by rust/testkit/sync-shared-ports.sh from the gated"
    echo "//! per-file crates (ADR-032). Generated: edit the member crate, never a file here."
    echo '//! `js` and `utf16` are copies of the generated transport helpers, so the members read'
    echo '//! `crate::js::...` exactly as they do in their own crate.'
    echo '#![forbid(unsafe_code)]'
    for m in $modules; do echo "pub mod $m;"; done
  } > "$SHARED/src/lib.rs"
}

if [ "$mode" = sync ]; then
  shift
  mkdir -p "$SHARED/src"
  first=1
  for crate in "$@"; do
    if [ ! -f "rust/$crate/src/port.rs" ]; then
      echo "$crate: no src/port.rs"
      continue
    fi
    module=$(printf '%s' "${crate#nr-}" | tr '-' '_')
    mkdir -p "$SHARED/src/$module"
    member_text "rust/$crate/src/port.rs" "$module" > "$SHARED/src/$module.rs"
    for f in "rust/$crate/src/port/"*.rs; do
      [ -f "$f" ] && member_text "$f" "$module" > "$SHARED/src/$module/$(basename "$f")"
    done
    if [ "$first" = 1 ]; then
      cp "rust/$crate/src/js.rs" "$SHARED/src/js.rs"
      cp "rust/$crate/src/utf16.rs" "$SHARED/src/utf16.rs"
      first=0
    fi
    echo "synced $crate -> nr_xlate_shared::$module"
  done
  if [ ! -f "$SHARED/src/rng.rs" ]; then
    src=$(ls rust/nr-*/src/port/pinned.rs | head -n 1)
    cp "$src" "$SHARED/src/rng.rs"
    echo "rng.rs <- $src"
  fi
  write_lib
  echo "lib.rs lists: $(grep -c '^pub mod ' "$SHARED/src/lib.rs") modules (js and utf16 included)"
  exit 0
fi

# check
status=0
for file in "$SHARED/src/"*.rs; do
  name=$(basename "$file" .rs)
  case "$name" in
    lib) continue ;;
    js|utf16) echo "js.rs / utf16.rs: generated transport helpers (copied from the first synced crate)"; continue ;;
    rng) echo "rng.rs: the one clock and random stream every member's pinned.rs re-exports"; continue ;;
  esac
  case " $HAND_MODULES " in
    *" $name "*) echo "hand  $name: written by hand in the shared crate (HAND_MODULES)"; continue ;;
  esac
  crate=$(origin_of "$name")
  if [ ! -f "rust/$crate/src/port.rs" ]; then
    echo "STALE: $name has no origin crate rust/$crate (move the file away by hand)"
    status=1
    continue
  fi
  if [ "$(member_text "rust/$crate/src/port.rs" "$name")" = "$(cat "$file")" ]; then
    echo "ok    $name == rust/$crate/src/port.rs ($(wc -l < "$file" | tr -d ' ') lines)"
  else
    echo "DRIFT $name differs from rust/$crate/src/port.rs"
    status=1
  fi
  for sub in "$SHARED/src/$name/"*.rs; do
    [ -f "$sub" ] || continue
    base=$(basename "$sub")
    if [ -f "rust/$crate/src/port/$base" ] \
      && [ "$(member_text "rust/$crate/src/port/$base" "$name")" = "$(cat "$sub")" ]; then
      echo "ok      $name/$base"
    else
      echo "DRIFT   $name/$base differs from (or has no) rust/$crate/src/port/$base"
      status=1
    fi
  done
done
echo "shared ports: $([ $status = 0 ] && echo in sync || echo NOT IN SYNC)"
exit $status
