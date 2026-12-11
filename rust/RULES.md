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
