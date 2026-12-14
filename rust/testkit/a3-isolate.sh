#!/bin/bash
# A private build copy of the crate for one porting agent.
#
# Several agents editing rust/nr-db at the same time block each other: any compile error in
# the shared tree stops every build. `a3-isolate.sh` gives one agent a snapshot of the crate
# that only its own edits change. The differential harness still runs the ORIGINAL from this
# repository and takes the Rust probe from the private build.
#
#   a3-isolate.sh <name> create            a new snapshot of rust/nr-db (create it from a tree
#                                          that builds)
#   a3-isolate.sh <name> where             the directory of the private crate
#   a3-isolate.sh <name> build             cargo build --example probe, private target directory
#   a3-isolate.sh <name> run <scenario>    a3-diff.mjs --only <scenario>, with the private probe
#   a3-isolate.sh <name> node <scenario>   a3-debug-run.mjs <scenario> node (the original)
#   a3-isolate.sh <name> rust <scenario>   a3-debug-run.mjs <scenario> rust (the private probe)
#   a3-isolate.sh <name> fmt <file...>     rustfmt on files of the private crate
#   a3-isolate.sh <name> test              cargo test and clippy of the private copy
#   a3-isolate.sh <name> publish <file...> copy the given crate files back into rust/nr-db
#
# <file> is relative to rust/nr-db, e.g. src/repos/pricing_repo.rs. Edit only the private copy
# (`where` prints it), run `build` after every edit and before every `run`; publish only the
# files of the task, after every scenario passed in the private copy. Nothing here deletes
# anything: a second `create` makes a new snapshot and forgets the old one.
set -u

export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"

REPO="$(cd "$(dirname "$0")/../.." && pwd)"
SCRATCH="${HERMES_SCRATCH:-/Users/honnguyen/.hermes/cache/scratch}"

usage() {
  sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'
  exit 2
}

[ $# -ge 2 ] || usage
NAME="$1"
COMMAND="$2"
shift 2

case "$NAME" in
  *[!a-z0-9-]*|"") echo "name: lower-case letters, digits and dashes" >&2; exit 2 ;;
esac

WORK_FILE="$SCRATCH/a3-work-$NAME.path"
PROBE_NAME="target/debug/examples/probe"

create() {
  WORK="$SCRATCH/a3-work-$NAME-$(date +%Y%m%d-%H%M%S)-$$"
  CRATE="$WORK/nr-db"
  mkdir -p "$CRATE"
  # The crate's entries (never a target directory: the private one is cloned below).
  local entry dir
  for entry in Cargo.toml Cargo.lock src examples tests build.rs rustfmt.toml .cargo; do
    if [ -e "$REPO/rust/nr-db/$entry" ]; then
      cp -R "$REPO/rust/nr-db/$entry" "$CRATE/$entry"
    fi
  done
  # The sibling crates nr-db depends on by path (nr-paths): read-only for the agent.
  for manifest in "$REPO"/rust/*/Cargo.toml; do
    dir="$(dirname "$manifest")"
    [ "$dir" = "$REPO/rust/nr-db" ] && continue
    mkdir -p "$WORK/$(basename "$dir")"
    for entry in Cargo.toml Cargo.lock src tests build.rs; do
      if [ -e "$dir/$entry" ]; then
        cp -R "$dir/$entry" "$WORK/$(basename "$dir")/$entry"
      fi
    done
  done
  # Start from a target directory that already holds the compiled dependencies (an APFS
  # clone: no extra space, no second compile of sqlx). A3_SEED_TARGET names another one.
  local seed="${A3_SEED_TARGET:-$SCRATCH/a3-tgt-lead}"
  if [ -d "$seed" ]; then
    cp -cR "$seed" "$WORK/target"
  fi
  echo "$WORK" > "$WORK_FILE"
  echo "$CRATE"
}

resolve() {
  if [ ! -f "$WORK_FILE" ]; then
    echo "no private copy for '$NAME': run `a3-isolate.sh $NAME create` first" >&2
    exit 1
  fi
  WORK="$(cat "$WORK_FILE")"
  CRATE="$WORK/nr-db"
}

build() {
  CARGO_TARGET_DIR="$WORK/target" cargo build --manifest-path "$CRATE/Cargo.toml" --example probe 2>&1
  return $?
}

# The private probe must exist and be newer than every source of the private crate: a `run`
# with a probe that predates the last edit compares the wrong code.
fresh() {
  local probe="$WORK/$PROBE_NAME"
  if [ ! -x "$probe" ]; then
    echo "no private probe: run `a3-isolate.sh $NAME build` first" >&2
    exit 1
  fi
  local stale
  stale="$(find "$CRATE/src" "$CRATE/examples" -type f -newer "$probe" 2>/dev/null | head -1)"
  if [ -n "$stale" ]; then
    echo "the private probe is older than $stale: run \`a3-isolate.sh $NAME build\` first" >&2
    exit 1
  fi
}

run() {
  [ $# -ge 1 ] || usage
  fresh
  NR_DB_PROBE="$WORK/$PROBE_NAME" node "$REPO/rust/testkit/a3-diff.mjs" --only "$@"
}

debug() {
  local side="$1"
  shift
  [ $# -ge 1 ] || usage
  [ "$side" = rust ] && fresh
  NR_DB_PROBE="$WORK/$PROBE_NAME" node "$REPO/rust/testkit/a3-debug-run.mjs" "$@" "$side"
}

publish() {
  [ $# -ge 1 ] || usage
  local f
  for f in "$@"; do
    if [ ! -f "$CRATE/$f" ]; then
      echo "not in the private copy: $f" >&2
      exit 1
    fi
    cp "$CRATE/$f" "$REPO/rust/nr-db/$f" || exit 1
    cmp -s "$CRATE/$f" "$REPO/rust/nr-db/$f" && echo "published rust/nr-db/$f" || {
      echo "publish failed: rust/nr-db/$f" >&2
      exit 1
    }
  done
}

case "$COMMAND" in
  create) create ;;
  where) resolve; echo "$CRATE" ;;
  build) resolve; build ;;
  run) resolve; run "$@" ;;
  node) resolve; debug node "$@" ;;
  rust) resolve; debug rust "$@" ;;
  fmt)
    resolve
    (cd "$CRATE" && rustfmt --edition 2024 "$@")
    ;;
  test)
    resolve
    CARGO_TARGET_DIR="$WORK/target" cargo test --manifest-path "$CRATE/Cargo.toml" 2>&1 | grep -E "^test result|FAILED|panicked|^error"
    CARGO_TARGET_DIR="$WORK/target" cargo clippy --manifest-path "$CRATE/Cargo.toml" --all-targets -- -D warnings 2>&1 \
      | grep -E "^(error|warning)" -A5 | grep -E "^(error|warning)|-->" | paste - - | sed -E 's/[[:space:]]+--> /  /'
    ;;
  publish) resolve; publish "$@" ;;
  *) usage ;;
esac
