// Contract for src/lib/db/repos/requestDetailsRepo.js: the observability switch and its 5 s config
// cache, the write buffer with its flush timer and batch size, header sanitising, truncation,
// the readers with pagination, and the process exit hooks, with the deterministic timers and
// Math.random of the probe (see 50-runtime.mjs for the runtime rules).
// Read-only for porting agents: when one fails, fix the port, not this file.
const detail = (over = {}) => ({
  provider: "p1",
  model: "m1",
  connectionId: "conn-1",
  status: 200,
  latency: { total: 12 },
  tokens: { prompt_tokens: 3 },
  request: {
    method: "POST",
    headers: { authorization: "Bearer fake", "content-type": "application/json", "X-Api-Key": "fake" },
  },
  response: { ok: true },
  ...over,
});
const save = (over) => ({ call: "saveRequestDetail", args: [detail(over)] });
const first = () => ({ call: "getRequestDetails", args: [{ pageSize: 1, page: 1 }] });

// Twenty saves reach the default batch size (20): the buffer is flushed at once.
const batch = Array.from({ length: 20 }, (_, i) => save({ model: "m2", response: { i } }));

export default () => [
  {
    name: "repo-request-details",
    // `solo` while the port does not exist (otherwise `crud-all` fails on NOT_PORTED): remove it then.
    solo: true,
    ops: [
      { call: "init" },
      // Observability is off by default (settings default): nothing is kept.
      save(),
      { call: "getRequestDetails" },
      { call: "updateSettings", args: [{ enableObservability: true }] },
      save(),
      { call: "getRequestDetails" },
      { call: "advance", args: [100] },
      { call: "getRequestDetails" },
      { call: "advance", args: [4900] },
      { call: "getRequestDetails", as: "d1" },
      { call: "getRequestDetailById", args: ["$d1.details.0.id"] },
      { call: "getRequestDetails", args: [{ pageSize: 1 }] },
      { call: "getRequestDetails", args: [{ page: 2, pageSize: 1 }] },
      { call: "getRequestDetails", args: [{ provider: "p1" }] },
      { call: "getRequestDetails", args: [{ model: "m9" }] },
      { call: "getRequestDetails", args: [{ status: 200 }] },
      { call: "getRequestDetails", args: [{ connectionId: "conn-1" }] },
      { call: "getRequestDetails", args: [{ startDate: "2026-12-10T00:00:00.000Z", endDate: "2026-12-11T00:00:00.000Z" }] },
      { call: "getDistinctProviders" },
      ...batch,
      { call: "getRequestDetails" },
      // A field over 5 KB is stored truncated.
      save({ request: { big: "x".repeat(6000) } }),
      { call: "advance", args: [5000] },
      first(),
      // A given id is kept (the row is updated on a second save); pxpipe is kept; a missing model is "unknown".
      save({ id: "fixed-id", model: "m3", pxpipe: { used: true } }),
      { call: "advance", args: [5000] },
      { call: "getRequestDetailById", args: ["fixed-id"] },
      save({ id: "fixed-id", model: "m3", status: 500 }),
      { call: "advance", args: [5000] },
      { call: "getRequestDetailById", args: ["fixed-id"] },
      save({ model: null }),
      { call: "advance", args: [5000] },
      first(),
      // The exit hooks flush the buffer.
      save({ response: { hook: "exit" } }),
      { call: "processEmit", args: ["exit"] },
      first(),
      save({ response: { hook: "SIGINT" } }),
      { call: "processEmit", args: ["SIGINT"] },
      first(),
      save({ response: { hook: "beforeExit" } }),
      { call: "processEmit", args: ["beforeExit"] },
      first(),
      save({ response: { hook: "SIGTERM" } }),
      { call: "processEmit", args: ["SIGTERM"] },
      first(),
      save({ response: { hook: "none" } }),
      { call: "processEmit", args: ["SIGUSR1"] },
      { call: "getRequestDetails" },
      // A buffered item and its timer are dropped by the hook only when the buffer is not empty.
      { call: "processEmit", args: ["exit"] },
      // Observability off again; the config cache lasts 5 s.
      { call: "updateSettings", args: [{ enableObservability: false }] },
      save({ response: { late: true } }),
      { call: "advance", args: [5000] },
      save({ response: { off: true } }),
      { call: "advance", args: [5000] },
      { call: "getRequestDetails", args: [{ pageSize: 1, page: 22 }] },
      // Edge arguments.
      { call: "getRequestDetailById", args: [null] },
      { call: "getRequestDetailById" },
      { call: "getRequestDetails", args: [null] },
      { call: "getRequestDetails", args: [5] },
      { call: "getDistinctProviders", args: [null] },
      save(null),
      save(5),
      { call: "saveRequestDetail" },
      { call: "advance", args: [5000] },
      { call: "dump" },
    ],
  },
];
