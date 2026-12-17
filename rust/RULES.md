# Port rules

Behavior the port must keep exactly, learned from corrections. Every agent prompt rust-anything writes includes these rules. Edit them by hand, or add one with `rust-anything rules --add`.

- Normalize noise (ids, timestamps, JSON key order) in the recorded case, never in the port (ADR-003).
- Client responses must match after normalization, but the request bodies and headers sent to upstream providers must match byte for byte after the same normalization (ADR-003).
- Port a provider only from its executor source, the existing tests or a sanitized capture; when the wire format cannot be derived from them, stop and ask the user for a capture instead of guessing (ADR-016).
- Never put a real credential in a fixture, a recorded case or a report; fixtures use obviously fake tokens and shared reports are redacted (ADR-015).
- RTK compressors are fail-open: on any error they leave the request body untouched and return no error (open-sse/rtk/).
- Forwarding headers (X-Forwarded-For, X-Real-IP) are trusted only when the TCP peer is a loopback address; client-supplied x-9r-real-ip, x-9r-via-proxy and x-9r-peer-token headers are always dropped (custom-server.js:52-75).
- SSE responses flush once per upstream chunk with no added buffering; the event sequence and content are the contract, chunk boundaries are not (ADR-007).
- When the client disconnects, stop the upstream request: drop the upstream stream and cancel the executor task; usage is still accounted for.
- Every run of the original or the port for recording, replay or benchmarks uses a temporary HOME and DATA_DIR, ports 20231 and above (or a free ephemeral port that rust-anything picks itself), and never elevated privileges; ports 20127 and 20128 are never used on the development machine (ADR-014).
- Port bugs as they are; a fix is a separate change after the unit's gate passes and the user agrees (ADR-020).
- The reference implementation is v0.5.131 (commit 4dc4d3d2): port against that commit, not against master (ADR-002).
- Browser providers and the pxpipe internals are not ported in the first lift; pxpipe stays an optional external process (ADR-005, ADR-006).
- API responses carry Next's vary header (rsc, next-router-state-tree, next-router-prefetch, next-router-segment-prefetch, Accept-Encoding) until the reshape pass after the lift (ADR-027).
- Under test, NPM_REGISTRY_URL points the npm lookup of /api/version at the mock upstream on both sides; unset, the port calls registry.npmjs.org (ADR-028).
- Repository calls from the front door go through one shared Database handle: the production runtime is installed before the first call and the queued microtasks are drained after every call; while the Node fallback exists, Rust routes keep no cache of database state (ADR-030).
- During the port the front door opens a database only under an explicit DATA_DIR and never the original's default data directory; every replay launches it through an isolated launcher with a fresh HOME and DATA_DIR, never the bare binary (ADR-014; incident 2026-12-12).
- A unit of open-sse/ is one bridged crate per source file (ADR-031): an agent edits only its own crate, JS value semantics come from the shared crate nr-jsw, never a private re-implementation, and a port reaches another file's port only through the shared crate nr-xlate-shared, never through a Cargo path dependency on another bridged crate (ADR-032)
- A heavy command (cargo, rust-anything, vitest, a replay) runs only through rust/testkit/heavy.sh: four rustc jobs, one record at a time, at most two port children; a cap stop (exit 95, 97, 98, 99) is reported, never retried with a higher cap (ADR-036)
- rust-anything is used as the local build with the import-walk fix (rust/testkit/RA-PATCHED.md; rust/testkit/heavy.sh puts it first on PATH): the installed 5.2.0 never finishes record, diff or gate on a file that reaches an import cycle (29.4 GB and a frozen machine on 2026-12-12) (ADR-036)
- A record loads the original with rust/testkit/alias-loader.mjs and, when an answer holds a random id, with rust/testkit/crypto-global-register.mjs; a file whose imports reach translator/index.js gets --inputs from rust/testkit/xlate-capture.mjs and no --from-tests; such a port draws its ids from pinned::random() the way crypto-random-shim.mjs does and lists OS randomness as an obligation of the lift (ADR-036)
- An executor, a handler or any unit whose behavior is an async loop over the network is a plain crate over injected Hooks and Transport traits, proved by a live trace harness that compares with the original, line by line, every upstream request (url, ordered headers, body text), every timer, dbg and log line and the thrown error's name and message; never a bridged crate, and what version 1 does not serve answers a typed Unsupported that sends the request to Node (ADR-042)
- A front-door route answers in Rust only from production seams: a placeholder seam (fixed settings, a fixed provider, a never-denying check) may stand only behind a point that falls back to Node, never in front of a Rust-emitted response (ADR-046)
- A ported function whose original reads Date.now() takes the clock as an argument and its differential pins Date.now on the Node side to the same value; never read the system clock inside a proved port (ADR-047)
- A mutating JS export the bridge refuses (compressMessages) is ported statement by statement as a pub mod under its file's crate src/port/ and proved by a corpus differential that compares the answer, the body after the call and every console.warn line (ADR-049)
