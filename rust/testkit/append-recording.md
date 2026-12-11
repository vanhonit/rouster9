# Append-only app recording

Never run `rust-anything app record` against the repository: re-recording regenerates the trap
cases and renumbers unrelated ones. New HTTP cases are recorded into a scratch copy and only
their tool-written files are moved into the committed corpus.

Paths below: `SCRATCH=/Users/honnguyen/.hermes/cache/scratch`, repo `/Users/honnguyen/Workspace/9router`.
Node for every command: `export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$HOME/.cargo/bin:$PATH`.

## Steps

1. Snapshot the corpus: `cp -R rust/app-cases $SCRATCH/app-cases-snapshot-<topic>`.
2. Write the new requests as JSONL lines (`name`, `method`, `path`, `headers`, `body`) into
   `rust/testkit/record-inputs-<topic>.jsonl`. Names pick the execution order (cases run in name
   order against ONE server start and state is kept): a state-changing request must sort after
   everything it depends on. `zz-` prefixes sort last.
3. Build the merged input file: `rust/testkit/record-inputs.jsonl` first, then the new file
   (`cat a b > $SCRATCH/record-inputs-all.jsonl`). The per-case `.effects` file is the whole DB
   dump after the request, so the new cases must be recorded after the same earlier requests the
   committed corpus runs.
4. Shadow copy: `cp -R rust/app-cases $SCRATCH/record-shadow-<n>`, then record there (ONE command):

   ```
   rust-anything app record $SCRATCH/record-shadow-<n> --name record-launcher --http --no-traps \
     --inputs $SCRATCH/record-inputs-all.jsonl \
     --normalize timestamps --normalize uuids \
     --normalize 'httpdate=(?:Mon|Tue|Wed|Thu|Fri|Sat|Sun), \d{2} (?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) \d{4}' \
     --normalize 'jwt=[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{43}' \
     --ready 'GET /api/health' --timeout 120 \
     --db-dump 'node /Users/honnguyen/Workspace/9router/rust/testkit/dump-state.mjs' \
     -- node /Users/honnguyen/Workspace/9router/rust/testkit/record-launcher.mjs
   ```

   The recording deletes from the shadow every case the inputs do not list (the traps); that is
   fine, only the new cases are copied out. Read its summary: the `Noise, Values` line names
   every case that got a `[..]` wildcard.
5. Copy ONLY the new cases' `.toml`, `.body` and `.effects` from
   `$SCRATCH/record-shadow-<n>/rust/app-cases/http/` into `rust/app-cases/http/`, and append their
   names to the `recorded` array of `rust/app-cases/rust-anything.json` (name order, keep every
   existing name). A normalizer the recording used must also be in that file's `normalizers`
   object (copy the object the shadow recording wrote).
6. Read every new `.toml` and `.body` before trusting it. Anything that depends on the wall
   clock must be a `[..]` wildcard: the `timestamps` normalizer leaves the day of an HTTP date
   (`Expires=Sat, 12 Dec 2026 [..] GMT`), which is why `httpdate` exists. No JWT-shaped or
   key-shaped literal may remain (`jwt` above matches only real HS256 shapes: 20+ . 10+ . 43
   base64url characters).

## Gates (repo root, each its own command)

- `diff -rq -x replay-report.md $SCRATCH/app-cases-snapshot-<topic> rust/app-cases` lists only
  `Only in rust/app-cases/http: <new>.toml|body|effects` lines and the `rust-anything.json`
  difference. Anything else: copy the snapshot back and stop.
- `export NPM_REGISTRY_URL=http://127.0.0.1:20240/npm` (the Rust front door reads it directly;
  without it the `version` case fails on `hasUpdate`), then `rust-anything app replay .` and
  `rust-anything app replay . --build rust/app/target/debug/record-launcher`: both `N/N cases
  passed`. `replay-report.md` is rewritten by every replay and is not part of the diff.
- `node rust/testkit/scan-secrets.mjs --selftest` and
  `node rust/testkit/scan-secrets.mjs rust/testkit rust/app-cases rust/bench`: `secret scan clean`.
- `lsof -nP -iTCP:20240 -sTCP:LISTEN` prints nothing afterwards.
