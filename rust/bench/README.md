# Baseline of the original (Node.js) — v0.5.131, commit 4dc4d3d2

Measured 2026-12-10 on the development machine, AC power, with the gateway talking to the
local mock upstream (`../testkit/mock-upstream.mjs`), so every number is gateway overhead,
not provider latency. The final Rust build is compared against this file.

Environment: macOS 26.6.2, arm64, 10 cores, 64 GB, Node v24.19.0 (`.nvmrc` pins 22.23.4,
which is not installed), SQLite driver `node:sqlite` (`src/lib/db/driver.js:23-27` skips
better-sqlite3 on Node 24), production entry `.next/standalone/custom-server.js`.

Reproduce:

```sh
export PATH=/Users/honnguyen/.nvm/versions/node/v24.19.0/bin:$PATH
rust/bench/bench.sh            # about 6 minutes; writes baseline-node.json and raw/
node rust/testkit/scan-secrets.mjs rust/testkit rust/bench
```

Every load figure is valid only when all its responses passed validation (HTTP 200, the
expected content, the exact chunk count, `data: [DONE]`). Raw outputs: `raw/`.

## Results

| Metric | Value | Validation |
|---|---|---|
| Startup to `GET /api/health` (5 runs) | median 218 ms, max 477 ms (first, cold run) | 5/5 |
| Idle memory, 120 s after startup | RSS median 184 MB, peak 231 MB; physical footprint 122–182 MB | 1 Hz sampling |
| Idle CPU | median 0 %, one peak of 77 % | 1 Hz sampling |
| Child processes at idle | none | `pgrep -P` |
| Outbound connections at startup | none (3 `lsof` audits) | t = 10, 15, 20 s |
| Non-streaming, concurrency 1 | p50 7.3 ms, p95 9.3 ms, p99 13.4 ms, 131 req/s | 500/500 |
| Non-streaming, concurrency 16 | p50 37.5 ms, p99 59.1 ms, 412 req/s | 2000/2000 |
| Non-streaming, concurrency 64 | p50 136.8 ms, p99 239.8 ms, 446 req/s | 2000/2000 |
| Stream, 500 chunks × 2 ms, concurrency 1 | first chunk 19 ms, gap 2.9 ms, total 1467 ms | 1/1, 500 chunks |
| Stream, concurrency 100 | first chunk 246 ms, gap 7.5 ms, total 3968 ms | 100/100 |
| Stream, concurrency 500 | first chunk 1679 ms, gap 28.4 ms, total 15.8 s | 500/500 |
| Anthropic-format client → OpenAI-compatible upstream, concurrency 1 / 50 | first chunk 26 / 147 ms, total 1397 / 1418 ms | 1/1, 50/50 |
| Responses-format client → OpenAI-compatible upstream, concurrency 1 / 50 | first chunk 20 / 121 ms, total 1459 / 1381 ms | 1/1, 50/50 |
| Memory 60 s after the load | RSS 988 MB, physical footprint 672 MB, CPU 0 % | 5 samples |
| Dashboard `/dashboard` unauthenticated | 307, 14 ms | no redirect followed |
| Dashboard `/dashboard` authenticated, cold / warm | 17.2 ms / 5.2 ms, 27 KB | 200 |
| One `/_next/static` JS asset, cold / warm | 11.7 ms / 11.6 ms | 200 |
| Backpressure: client pauses 5 s mid-stream (62.5 MB) | gateway took 2.5 MB of 62.5 MB during the pause, RSS flat (914.9 → 915.0 MB), drained the rest in 553 ms after resume | mock counters |
| Client disconnects mid-stream | upstream connection closed 3 ms later | mock close event |
| Upstream 429 / 500 / 401 | 503 after 20 ms / 20 ms / 3091 ms | observed |
| Disk | standalone 84.7 MB (its `node_modules` 52.3 MB) + Node binary 121.3 MB | `du` |

## What the numbers say

- Throughput of non-streaming requests saturates near 410–450 req/s on this machine
  (concurrency 16 and 64 give the same rate; latency just queues).
- With 500 concurrent streams the gateway is about 15 times slower than the mock's nominal
  pacing: one Node event loop serves every stream.
- Backpressure reaches the upstream: when the client stops reading, the gateway stops reading
  after about 2.5 MB. The Rust port must keep that (bounded channel, rule in `../RULES.md`).
- A client disconnect closes the upstream request within a few milliseconds.
- After heavy load the process keeps about 670 MB of memory; it does not return to the idle
  120–180 MB.

## Caveats

- RSS on macOS moves with memory compression (132–231 MB while nothing happens); the
  physical footprint is the steadier idle figure.
- The mock paces chunks with a 2 ms timer, which fires at about 2.9 ms on this machine, so
  500 chunks take about 1.45 s, not 1.0 s.
- The load generator is a separate single-threaded Node process. At 500 concurrent streams
  it shares the CPU with the gateway, so the gateway's own capacity there is a lower bound.
  The Rust build is measured with the same generator, so the comparison stays fair.
- The 401 scenario takes 3 s because the gateway waits before answering 503; that is the
  original's behaviour and is part of what the port must reproduce.
