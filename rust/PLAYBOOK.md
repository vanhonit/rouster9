# PLAYBOOK — port one bridged crate (`rust/nr-*` made by `rust-anything bridge`)

For the implementation agent that receives ONE crate. The lead already ran `bridge` and
`record`: the contract is on disk, your job is `src/port.rs`. The original JavaScript is the
reference: port what it does, bugs included.

Paths: repo `/Users/honnguyen/Workspace/9router`.
Before any command: every `cargo`, `rust-anything`, `vitest` and `node` command runs as
`bash rust/testkit/heavy.sh -- <command>`. It sets Node v24.19.0, the shared build directory
(`rust/target`), `CARGO_BUILD_JOBS=4`, a 3 GB Node heap cap and the RAM and time cap (ADR-036).

## 0. Hard limits (a broken rule voids the work)

- ONE simple command per terminal call. No `a && b`, no `|` after a cargo or node command, no
  `>` redirect, no `node -e`, no `python3 -`: a refused command is never retried another way.
  A probe script is a `.mjs` file you write first, then run with `node <file>`.
- Edit with the patch / write_file tools. Touch ONLY your crate folder (`rust/<crate>/src/**`,
  plus `Cargo.toml` and `tests/` inside it). Everything else is read-only: the JavaScript
  sources, `cases.jsonl`, `recorded-from.json`, `test-inputs.jsonl`, `index.cjs`, `src/lib.rs`,
  `src/js.rs`, `src/wire.rs`, `src/utf16.rs` (generated: `rust-anything refresh rust/<crate>`
  regenerates them after you change a signature in `port.rs`).
  - A private module lives in `src/port/<name>.rs` and is declared `mod <name>;` in `port.rs`,
  never with `#[path = "port/<name>.rs"]`: the shared crate's copy of the module (ADR-032)
  sits beside `src/<module>.rs` and a `#[path]` breaks its build (found in nr-providers-pricing).
  - Module DATA (an exported table of the source: `MODEL_PRICING`, `MODEL_CAPABILITIES`, ...) is
  never hand-copied into Rust: one child's 3175-line copy came back with broken raw strings.
  Dump it from the original module with a short `.mjs` script next to the crate (import the
  source under `--import=<repo>/rust/testkit/alias-loader.mjs`, `JSON.stringify` the exported
  constants, write `src/port/tables.json`, delete the script), then embed that JSON as ONE raw
  string literal (`pub const TABLES: &str = r#"..."#` in `src/port/data.rs`, as
  `nr-providers-pricing` does) parsed once into a `OnceLock<Value>`: the gate's `literals` check
  exempts one long literal that holds several recorded strings as a table, while an
  `include_str!` of a file holding three or more recorded strings fails its `runtime` check
  (that is what held the five catalog crates); key order comes out as the source's.
- Never loosen a verdict: no `--accept-*`, `--ignore-key-order`, `--float-tolerance`,
  `--no-messages`, no edit to a recorded case. A mismatch is fixed in the port.
- Never start a server, never run `rust-anything app record` or `app replay`, never run
  `cargo build` in `rust/app`, never read or write anything under `~/.9router`.
- Exit 95, 97, 98 or 99 from a command run through `heavy.sh` means the budget refused or
  stopped it. Stop and report the `CAPPED` line. Never run the command without `heavy.sh`,
  never raise a cap, never run two heavy commands at once.
- Never `rust-anything record`, on any crate: recording is the lead's.
- A background agent has a small budget: do the smallest complete step first (one function that
  compiles and matches), then the next. Stop at a state that BUILDS.

## 1. What is on disk

| File | What it holds |
|---|---|
| `rust/<crate>/src/port.rs` | One stub per exported function: `unimplemented!("port ...")` |
| `rust/<crate>/README.md` | Every function with its source line; exports kept in JS |
| `rust/<crate>/cases.jsonl` | The contract: `{"fn", "args", "ok" or "err", ...}` per call |
| `rust/<crate>/src/js.rs` | `undefined()`, `is_undefined`, `number`, `number_to_string`, `as_number`, `sort`, `math_round` |
| `rust/<crate>/src/utf16.rs` | JS string indexing (UTF-16 code units) |
| `rust/nr-config/src/port/jsv.rs` | `js_trim`, `js_to_string`, `js_number`, `js_parse_int` (copy what you need into your `port/` module) |
| `rust/nr-db/src/js.rs` | proved JS semantics over `serde_json::Value` (`truthy`, `to_number`, `to_string`, `stringify`, `for_of`, `destructure`, `delete_strict`, ...): copy what you need, with the comment that says where it came from |

Read the stubs' doc comments, then the source file ONCE, top to bottom. Do not read other
units: a function you need from another crate is listed in your brief.

## 2. The loop

```sh
cargo build --manifest-path rust/<crate>/Cargo.toml        # must compile before anything else
rust-anything build rust/<crate>                            # the napi module the harness loads
rust-anything diff rust/<crate>                             # recorded cases against Rust: must end N/N
cargo fmt --manifest-path rust/<crate>/Cargo.toml
cargo clippy --manifest-path rust/<crate>/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path rust/<crate>/Cargo.toml
rust-anything gate rust/<crate>                             # the definition of done; read every check
```

`diff` names the largest mismatch groups first: fix that group, rebuild, rerun. Its `at:` says
where the first difference is (the argument, a JSON path, a character).

## 3. Rules of the port

- THE UNDEFINED MARKER: an argument or property that was `undefined` arrives as the object
  `{"$undefined": true}`. `nr_jsw::is_undefined(v)` recognises it and `nr_jsw::truthy` is false
  for it, but `v.is_object()`, `v.as_object()` and a `Value::Object` arm are TRUE for it: test
  `is_undefined` first, everywhere. The generated cases hold such arguments (grep `undefined` in
  `cases.jsonl`).
- Statement by statement, in the source's order. Keep the source's early returns, its
  coercions, its property order (object keys in creation order: `serde_json::Map` with the
  `preserve_order` feature, never `HashMap`), and its bugs.
- `// file.js:<lines>` comment above each ported function.
- Deleting a key is `shift_remove`, never `remove`: with `preserve_order`, serde_json's `remove`
  moves the LAST key into the freed place, where `delete obj.key` in the source keeps the order
  of the other keys (four gated crates had this bug; no recorded case had noticed).
- Port every function of your crate from its own source. A function answered with a call into
  another crate's port of a different function, a simplified algorithm, or a branch left out
  because the recorded cases do not reach it, is not a port: the lead reads the lines the
  recording never ran (`python3 rust/testkit/coverage-of-ported.py <crate> --list`) and adds
  inputs until they run.
- Return `Err("TypeError: message")` exactly where the source throws (`ReferenceError`,
  `SyntaxError`, `RangeError`, a custom class name); return `Ok` where it proceeds leniently.
  when it proceeds leniently. V8 messages: `Cannot read properties of null (reading 'k')`,
  `Cannot destructure property 'k' of 'c' as it is null.`, `x is not iterable`,
  `Cannot create property 'k' on number '5'`. `value["k"]` on a primitive panics in serde_json
  where V8 returns `undefined` (null/undefined) or throws (strict-mode store): use
  `nr_jsw::props` (see the end of section 6). `arr[i]` on a serde_json array PANICS when `i` is
  out of range (`cannot access index 0 of JSON array of length 0`; the bindings report it as
  `Rust panic: ...` and the case is lost): use `.get(i)`; a state Map that arrives as
  `{"$map":[]}` has no entry, and an ARRAY state is an object (reads give undefined, writes
  succeed, no throw). Never return an empty `Err("")`: a lost message hides the cause.
- `undefined` is not `null`: `crate::js::undefined()` is the marker the bindings transport.
  A missing property reads as undefined; `JSON.stringify` drops undefined properties.
- ARGUMENT TYPES: every parameter of a `pub fn` in `port.rs` is a plain `Value`, never
  `Option<Value>`. For an `Option` the generated transport gives `None` for an omitted argument
  AND for a `null` one, and the source tells them apart (a default parameter applies to
  undefined only; `x ?? y`; `x == null`). A plain `Value` receives the marker for undefined
  and `Null` for null.
- EXPORTS OF `port.rs`: thin `pub fn` wrappers (one line each), never `pub use`:
  `rust-anything refresh` binds only the `pub fn` items of `port.rs` and drops every other
  export from the generated files.
- RETURN AND MUTATION TYPES: an exported `pub fn` returns `Result<Value, String>` (never `bool`,
  a number or `String`: the generated wrapper serializes with `serde_json::to_value(&out)` and a
  `bool` return trips clippy's `needless_borrows_for_generic_args`). A parameter the source
  mutates is `&mut Value` (the wrapper then records the argument after the call); every other
  parameter is a plain `Value`. Decide it from the recording BEFORE the first build: a case whose
  `args_after` differs from its `args` names the mutated parameter, also when the source mutates
  it only through an object it passes along by reference (a native tool pushed as-is into the
  result and later given `cache_control`: found in nr-request-openai-to-claude at 502/505).
- ASSIGNING `undefined` KEEPS THE KEY: after `obj.k = undefined` (or `obj.k ||= undefined`) the
  recorder prints `"k": {"$undefined": true}` in the answer, so insert the marker. Only a JSON
  round trip (`clone(value)` in a source) drops a key whose value is undefined.
- JSON TEXT: when the source calls `JSON.parse` on text a caller supplies, use
  `nr_auth::v8_json::parse(&s)` (the parser the B1 unit proved against the node on PATH), not
  `nr_jsw::parse`.
- Numbers: JS has doubles. `20` prints `20`, `20.0` in Rust prints `20.0`: build numbers with
  `crate::js::number(x)`, print with `number_to_string`. `Math.min(...xs)` applies `ToNumber`
  first. `-0` prints `0`.
- Strings are UTF-16: `slice`, `substring`, `indexOf`, `.length` count code units
  (`crate::utf16`). Never slice a `&str` at a byte offset computed from another string's length.
- Regex: JS without the `u` flag folds case ASCII-only (`/i`: a non-ASCII character never equals
  an ASCII letter); `.` matches none of LF, CR, U+2028, U+2029; without `m`, `$` is the end of
  the input only. Lookaround and backreferences need `fancy-regex`, not `regex`.
- A plain-object table lookup `TABLE[key]` also finds `Object.prototype` members
  (`constructor`, `toString`, `__proto__`, ...): truthy, so the lookup chain stops there.
- `x || fallback`: build the fallback only when `x` is falsy (a closure), never eagerly.
- No `unwrap`, `expect`, `panic!` or `unimplemented!` left in a function whose original can
  fail; no `unsafe`; silence a lint with `#[expect(lint, reason = "...")]`, never `#[allow]`.
  A helper that loads an embedded table and is called from such a function fails the `panics`
  check even with an `// INFALLIBLE:` comment (`nr-services-model`, 2026-12-14): make the helper
  return `Result` (a `OnceLock<Result<..>>` keeps it loaded once) and propagate with `?`.
- Lines at most 130 characters (a long string literal is fine), one statement per line.

## 4. Finish line and report

Done means: `rust-anything diff rust/<crate>` prints `N/N` (N = lines in `cases.jsonl`), and
`rust-anything gate rust/<crate>` passes with no loosening flag printed on its first line. The
lead's own one-line check, the last command you run: `bash rust/testkit/gate-crates.sh <crate>`
(`<crate>` without `rust/`): it must print `GATE pass behavior N/N`.

Report in under 15 lines: the crate; functions ported (names) and functions still stubs (names);
the LAST `diff` line and the LAST `gate` verdict line as printed (quote them, never from memory);
the test count (`cargo test` line; the generated bindings carry 3 tests of their own); helpers
you added privately because `nr-jsw` lacks them (`helpers_added`); what you could not finish and
the first differing line you were looking at. Never write "PASS" for a command you did not run
after your last edit.

## 5. Tool-output masking (reads as corruption, is not)

The tool channel replaces text that looks like a credential with `***` (for example
`apiKey: ***` in a source listing, `auth_token=***` in a header). The file on disk is intact.
Never transcribe a masked line: print it again with the name broken up
(`sed 's/apiKey/API_KEY/' <file>`) and copy the real expression. In your own writes avoid
`name=value` literals that look like credentials: build the string at runtime.

## 6. Dependencies your crate may use

Add them to `Cargo.toml` under `[dependencies]` (one line each; `rust-anything refresh` keeps
them), then `cargo build` once so `Cargo.lock` is written:

```toml
nr-jsw = { path = "../nr-jsw" }
nr-xlate-consts = { path = "../nr-xlate-consts" }
```

- `nr_xlate_consts`: the original's constants under their JS names in SCREAMING_SNAKE_CASE:
  `nr_xlate_consts::ROLE::USER`, `OPENAI_BLOCK::TEXT`, `CLAUDE_BLOCK::TOOL_USE`,
  `RESPONSES_ITEM::MESSAGE`, `VALID_OPENAI_CONTENT_TYPES`, `OPENAI_FINISH::STOP`,
  `CLAUDE_STOP::END_TURN`, `GEMINI_FINISH::STOP`, `CLAUDE_EVENT::MESSAGE_DELTA`,
  `CLAUDE_DELTA::TEXT`, `RESPONSES_EVENT::COMPLETED`, `RESPONSES_EVENT_PREFIX`, `MODEL_FALLBACK`,
  `DEFAULT_IMAGE_MIME`, `nr_xlate_consts::formats::OPENAI` (that is `FORMATS`),
  `nr_xlate_consts::config::DEFAULT_MAX_TOKENS`, `config::DEFAULT_MIN_TOKENS`,
  `config::DEFAULT_THINKING_CLAUDE_SIGNATURE`, `config::CLAUDE_SYSTEM_PROMPT`,
  `config::KIRO_AGENTIC_SYSTEM_PROMPT`, `config::KIRO_TOOL_NAME_MAX_LENGTH` (every member is
  listed in `rust/nr-xlate-consts/src/generated.rs`). Never copy a constant that lives there.
- `nr_jsw` (JS semantics over `serde_json::Value`): `truthy`, `is_undefined`, `get` (a missing
  property reads as undefined), `get_undefined`, `has_own`, `is_object`, `is_array`, `set`,
  `delete`, `delete_strict`, `spread`, `keys`, `entries`, `to_number`, `to_string`,
  `js_to_string`, `js_number`, `js_trim`, `trim`, `to_lower`, `number`, `number_to_string`,
  `to_int32`, `parse_int`, `js_parse_int`, `stringify` (JS `JSON.stringify`), `parse`
  (JS `JSON.parse`), `for_of`, `for_of_value`, `destructure`. Errors are `nr_jsw::JSError`
  (`nr_jsw::type_error(message)`); it converts into the `String` error your stub returns.
- The `undefined` marker inside a value your function RETURNS is your own crate's
  `crate::js::undefined()` (the binding transport of your crate recognises it).
- A JS `Map` or `Set` the source RETURNS (for example a `nameMap`): build the marker the
  recordings use, `serde_json::json!({ "$map": [[key, value], ...] })` or
  `json!({ "$set": [...] })`, at the place the original has the Map. The lead's script
  `rust/testkit/revive-wire-markers.sh` makes the transport revive it; run it once after every
  `rust-anything refresh` (`bash rust/testkit/revive-wire-markers.sh <crate>`). A plain object
  that merely looks like a marker is not something the originals return: never wrap in `$object`.
- Errors are compared by CLASS only in these recordings (a `TypeError` matches any TypeError
  message): still write the V8 message, it is what a later `record --messages` will hold you to.
- A sibling crate's port is reached through the shared crate, never through a path dependency
  on another bridged crate (a crate with an `index.cjs`): the gate refuses it and it breaks the
  wire. Add `nr-xlate-shared = { path = "../nr-xlate-shared" }` and call
  `nr_xlate_shared::<crate name without nr-, dashes as underscores>::<function>`, for example
  `nr_xlate_shared::concerns_finish_reason::from_open_ai_finish`. If the function you need is
  not there yet, say so in your report and leave your function a stub.
- After every `rust-anything refresh`, one call each, then build again:
  `bash rust/testkit/revive-wire-markers.sh <crate>` and `bash rust/testkit/unique-wire-names.sh <crate>`
  (they repair what the regenerated `index.cjs` and `src/lib.rs` lose), and
  `bash rust/testkit/unmut-unused-after.sh <crate>` (it drops a `mut` the generator puts on an
  empty `after` map: rustc's `unused_mut` fails the clippy check; seen on functions that print).
- Clock and random: a crate recorded with the clock pinned has `src/port/pinned.rs` and
  `pinned.json`. Declare `mod pinned;` in `port.rs`, then read the clock with `pinned::now_ms()`
  where the source calls `Date.now()` and draw with `pinned::random()` where it calls
  `Math.random()`. Never call `SystemTime::now()` in a port. A pinned draw happens WHERE the
  source draws it, in evaluation order (an object literal evaluates top to bottom: `requestId`
  before `sessionId`; a helper that draws uses the same generator, so call it at the same point):
  one pre-generated or swapped id shifts every later draw of the case (74 cases in
  nr-request-openai-to-gemini).
- The environment (`process.cwd()`, `os.tmpdir()`, `process.platform`) is read through
  `nr_jsw::env` (`cwd()`, `tmpdir()`, `platform()`), never through `std::env::current_dir()`,
  `std::env::temp_dir()` or `std::env::consts::OS` directly: under the recorder's environment pin
  (ADR-034: `rust/testkit/env-pin-register.mjs` for the original) both sides read the same values.
  Never write a pin value into a port.
- A helper that is missing from `nr-jsw`: write it as a private helper in your crate and list it
  in your report under `helpers_added`.
- Add a dependency only when a function you ported uses it: an unused one is a warning the gate
  refuses (`unused dependency ...` from the manifest lints).
- Strict-mode property rules (a read that throws on null, a set on a primitive, `delete`, an
  optional chain, `for ... of`, a JSON round trip, a key that keeps its position): use
  `nr_jsw::props` (`get`, `set`, `del`, `at`, `opt`, `spread`, `json_clone`, `length`,
  `nullish`, `gt_zero`, `ValueSet`), never a copy of them and never `value["k"]` indexing.

## 7. A recording without the test capture

The recorder's `--from-tests` runs the vitest suite and captures the real calls; `--inputs` replays
the lines of `rust/testkit/inputs/<crate>.jsonl`; `--count N` generates fuzz cases. A record with
`--inputs` and `--count` alone holds fewer cases than the vitest capture it replaces (the lead
did this on 2026-12-14 for `nr-utils-claude-cloaking`, `nr-services-systemone-router` and
`nr-services-claude-thinking-store`: 2685, 859 and 138 cases, with more source lines reached
through the drafted inputs). The gate refuses a shrunken recording on purpose; when the lead
decides the smaller recording is meant, write `--accept-smaller-recording` as the one line of
`rust/<crate>/gate-flags.txt` (the gate runner passes it). Lines that only a void export reaches
(one that returns nothing: the recorder keeps it in the original) cannot be recorded at all:
port them from the source and list them in the report as not gateable.
- `open-sse/tsconfig.json` exists for rust-anything only (2026-12-14): the gate's held-out check
  loads the original through the tool's own resolver, which reads tsconfig `paths` (never a
  jsconfig) from the nearest `tsconfig.json` above a source file; without it every original that
  reaches `src/lib` fails held-out with `Cannot find package '@/lib'` (`nr-rtk-headroom`). The
  file mirrors `jsconfig.json`, is read by nothing else, and goes when the port is done.
