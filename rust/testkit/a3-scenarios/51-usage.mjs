// Contract for src/lib/db/repos/usageRepo.js: pending requests, the stats emitter, saving a request
// (history, daily summary, lifetime counter), the stats / chart / log readers, with the fake clock
// and the deterministic timers of the probe (see 50-runtime.mjs for the runtime rules).
// Read-only for porting agents: when one fails, fix the port, not this file.
const pending = (model, provider, connectionId, started, error) => ({
  call: "trackPendingRequest",
  args: error === undefined ? [model, provider, connectionId, started] : [model, provider, connectionId, started, error],
});
const usage = (over = {}) => ({
  provider: "fakeprov",
  model: "fake-model",
  tokens: { prompt_tokens: 10, completion_tokens: 5 },
  connectionId: "conn-abcdefgh-1",
  apiKey: "sk-fake-key-00000000-abcd",
  status: "ok",
  ...over,
});

export default () => [
  {
    name: "repo-usage",
    // `solo` while the port does not exist (otherwise `crud-all` fails on NOT_PORTED): remove it then.
    solo: true,
    ops: [
      { call: "init" },
      { call: "getActiveRequests" },
      pending("m1", "p1", "conn-abcdefgh-1", true),
      { call: "getActiveRequests" },
      pending("m1", "p1", "conn-abcdefgh-1", true),
      pending("m2", null, null, true),
      { call: "getActiveRequests" },
      // The "pending" event is scheduled 150 ms ahead: one tick per clock read, so 100 ms is not enough.
      { call: "advance", args: [100] },
      { call: "getActiveRequests" },
      { call: "advance", args: [50] },
      { call: "getActiveRequests" },
      { call: "createProviderConnection", args: [{ provider: "p1", authType: "apikey", name: "K1", apiKey: "sk-1" }] },
      { call: "getActiveRequests" },
      // The connection map is cached for 30 s.
      { call: "advance", args: [30000] },
      { call: "getActiveRequests" },
      pending("m1", "p1", "conn-abcdefgh-1", false),
      pending("m1", "p1", "conn-abcdefgh-1", false, true),
      { call: "getActiveRequests" },
      // The last error provider is reported for 10 s.
      { call: "advance", args: [9999] },
      { call: "getActiveRequests" },
      { call: "advance", args: [2] },
      { call: "getActiveRequests" },
      // A pending request times out after 60 s.
      pending("m1", "p1", "conn-abcdefgh-1", true),
      { call: "advance", args: [59999] },
      { call: "getActiveRequests" },
      { call: "advance", args: [1] },
      { call: "getActiveRequests" },
      { call: "saveRequestUsage", args: [usage()] },
      { call: "getActiveRequests" },
      // The "update" event is scheduled 250 ms ahead.
      { call: "advance", args: [249] },
      { call: "advance", args: [1] },
      // The same request again: not inserted twice; the missing endpoint is added.
      { call: "saveRequestUsage", args: [usage({ endpoint: "/v1/chat/completions" })] },
      { call: "saveRequestUsage", args: [usage({ provider: "p9", model: "m9", tokens: { input_tokens: 3, output_tokens: 4, cache_read_input_tokens: 2 }, connectionId: null, apiKey: null })] },
      { call: "saveRequestUsage", args: [usage({ provider: "p9", model: "m10", tokens: "bad", connectionId: null, apiKey: 7 })] },
      { call: "saveRequestUsage", args: [null] },
      { call: "saveRequestUsage" },
      { call: "getUsageHistory" },
      { call: "getUsageHistory", args: [{ provider: "fakeprov" }] },
      { call: "getUsageHistory", args: [{ model: "m9" }] },
      { call: "getUsageHistory", args: [{ startDate: "2026-12-10T15:03:00.000Z", endDate: "2026-12-10T15:10:00.000Z" }] },
      { call: "getUsageHistory", args: [null] },
      { call: "getUsageStats" },
      { call: "getUsageStats", args: ["24h"] },
      { call: "getUsageStats", args: ["today"] },
      { call: "getUsageStats", args: ["7d"] },
      { call: "getUsageStats", args: ["30d"] },
      { call: "getUsageStats", args: ["60d"] },
      { call: "getUsageStats", args: ["bogus"] },
      { call: "getUsageStats", args: [null] },
      { call: "getChartData", args: ["today"] },
      { call: "getChartData", args: ["24h"] },
      { call: "getChartData", args: ["7d"] },
      { call: "getChartData", args: ["30d"] },
      { call: "getChartData" },
      { call: "getChartData", args: ["bogus"] },
      { call: "getRecentLogs", args: [5] },
      { call: "getRecentLogs" },
      { call: "getRecentLogs", args: [null] },
      // A day later: a request back-dated by two days lands in its own daily bucket.
      { call: "advance", args: [86400000] },
      { call: "saveRequestUsage", args: [usage({ model: "other", tokens: { prompt_tokens: 1, completion_tokens: 1 }, timestamp: "2026-12-09T00:00:00.000Z", connectionId: null, apiKey: null })] },
      { call: "getChartData", args: ["7d"] },
      { call: "getChartData" },
      { call: "getUsageStats", args: ["7d"] },
      { call: "getActiveRequests" },
      { call: "trackPendingRequest" },
      { call: "trackPendingRequest", args: ["m", null, 5, true] },
      { call: "trackPendingRequest", args: [null, null, null, "yes"] },
      { call: "getActiveRequests" },
      { call: "dump" },
    ],
  },
];
