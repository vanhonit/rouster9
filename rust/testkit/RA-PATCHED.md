# Local rust-anything patches (ADR-036 and ADR-065)

The port runs a local build of rust-anything 5.2.0 with two patches, in `rust/target/ra-patched/`
(git-ignored; rebuild it with `bash rust/testkit/build-ra-patched.sh`). The installed
`~/.cargo/bin/rust-anything` is not modified. The scripts use the local build when
`RUST_ANYTHING_BINDIR=/Users/honnguyen/Workspace/9router/rust/target/ra-patched` is exported
(`rust/testkit/heavy.sh` puts that directory first on PATH).

## ADR-065 shared `js.rs` patch

`rust/testkit/patches/rust-anything-5.2.0-shared-js.diff` changes only the `refresh` writer in
`src/bridge.rs`: if the existing `src/js.rs` holds `pub use nr_bridge_js::*;`, refresh does not
replace it; otherwise generation is unchanged. The gate does not write `js.rs`. This keeps the
member's `crate::js` re-export stable while the shared implementation lives in `rust/nr-bridge-js`.
A new crate still gets the full text from `bridge`: replace it with the re-export and add the
dependency by hand. `refresh` still drops hand edits of `index.cjs` and `src/lib.rs`.

## Symptom (2026-12-12 and 2026-12-13)

`rust-anything record` on any file that imports `open-sse/translator/index.js` (every
`request/` and `response/` translator, and the hub itself) never finishes: its memory grows
about 18 MB a second inside `recording::fingerprint`. Measured on the hub: 29.4 GB at minute 38
(`sample`), three attempts, no case written; the machine froze on 2026-12-12 beside nine
parallel port agents. Measured with 4 cases on `request/claude-to-openai.js`: 4.02 GB at 241 s,
stopped by the RAM cap. `--module` (a shim without local imports) changes nothing: the walk
starts from the unit's source, not from the module.

## Cause

`gate::with_local_imports` (src/gate.rs) walks the unit's relative imports with a `seen` set of
`PathBuf`s, but `Path::join` keeps the `.` and `..` segments: `dir/../x.js` and `dir/x.js` are
two entries. Two spellings of one file were scanned twice, and an import cycle through `..`
(the hub imports every pair translator, every pair translator imports the hub) adds a segment
on every turn: a replica of the walk counted 107,650 "files" after 35 seconds. The repository has
three such cycles: the translator hub (23 files), `providers/thinkingLevels.js` with
`config/kiroConstants.js`, and `src/lib/db/{driver,migrate,helpers/metaStore}.js`. The hot
frames of the sample are the walk's own: `std::path::compare_components`, `memchr`,
`oxc_parser::parse_program`.

## Fix (`patches/rust-anything-5.2.0-import-walk.diff`)

The `seen` set holds lexically normalized paths (`.` dropped, `name/..` collapsed); the result
keeps the spelling of each file's first discovery, so the fingerprint of a recording taken
before the fix still matches a walk that never met a second spelling of a file.

Measured after the fix, same machine, same crate:

| Command | Before | After |
|---|---|---|
| `record rust/nr-request-claude-to-openai --count 10 --inputs <41 rows>` | 4.02 GB at 241 s, stopped by the cap (4 cases) | 66 cases in 1 s, 0.08 GB |
| `gate rust/nr-concerns-finish-reason` (recorded 2026-12-12 by the installed build) | not comparable | `GATE pass behavior 206/206` in 1 s: the old fingerprint still matches |
| build of the fixed binary (dev profile) | | 46 s, 1.98 GB peak |

Second finding on the way: the original of a pair translator reaches `src/lib/db/paths.js`,
which imports `@/lib/...`; the tool's loader reads `paths` from a tsconfig and this repository
has a jsconfig. The record needs `--node-arg=--import=<repo>/rust/testkit/alias-loader.mjs`
(the testkit's `@/` alias, extensionless relatives, `node-machine-id` interop).
`rust/testkit/bridge-wave.sh` passes it for every crate.

## Limits
- The generated binary wire has no tag for a BigInt: a `Dyn` output holding the `$bigint`
  marker crosses as a marker-shaped object and `index.cjs` escapes it under `$object`
  (`nr-utils-claude-cloaking`, 2026-12-14). The JSON path revives the marker, so the port's
  `xxHash64Wire` in the generated `src/lib.rs` returns a `wire::MISMATCH` error for a `$bigint`
  result and the bridge falls back to JSON. That guard lives in a generated file: re-apply it
  after any `rust-anything refresh`; the durable fix is in the generator (`write_dyn`: a
  `$bigint` output signals the mismatch itself) and belongs in the next patch of this build.

- A dev-profile build: slower at run time than the installed release build; fine for records
  and gates of this size.
- The fix was not made by the tool's author. Report it upstream with the diff and the numbers
  above; until a release carries it, every command of the port that touches a crate recorded
  through the fixed build (record, diff, gate, map, app lift) must run through
  `heavy.sh` with `RUST_ANYTHING_BINDIR` exported, because the installed build hangs on the
  same walk.
