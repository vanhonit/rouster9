// Contract for `getKeyUsage` and `getUsageStats(period, keyId)`: the usage of one saved API key,
// a key without requests, a deleted key, requests without a key, and old requests per period.
// Read-only for porting agents: when one fails, fix the port, not this file.
const PERIODS = ["today", "24h", "7d", "30d", "60d", "all"];
const usage = (over) => ({
  call: "saveRequestUsage",
  args: [{ provider: "p1", model: "m1", tokens: { prompt_tokens: 10, completion_tokens: 5, cached_tokens: 2 }, connectionId: "conn-abcdefgh-1", endpoint: "/v1/chat/completions", status: "ok", ...over }],
});

export default () => [
  {
    name: "repo-usage-by-key",
    ops: [
      { call: "init" },
      { call: "createApiKey", args: ["Team", "machine-1"], as: "k1" },
      { call: "createApiKey", args: ["Team", "machine-2"], as: "k2" },
      { call: "createApiKey", args: ["Idle", "machine-3"], as: "k3" },
      { call: "createApiKey", args: ["Gone", "machine-4"], as: "k4" },
      { call: "getKeyUsage" },
      usage({ apiKey: "$k1.key" }),
      usage({ apiKey: "$k1.key", model: "m2", connectionId: null, endpoint: null }),
      usage({ apiKey: "$k2.key", provider: "p2" }),
      usage({ apiKey: "$k4.key" }),
      usage({ apiKey: null, model: "keyless" }),
      ...["2026-12-10T01:00:00.000Z", "2026-12-06T12:00:00.000Z", "2026-11-20T12:00:00.000Z", "2026-10-20T12:00:00.000Z", "2020-01-01T00:00:00.000Z"]
        .map((timestamp, i) => usage({ apiKey: "$k1.key", timestamp, model: `old-${i}` })),
      { call: "trackPendingRequest", args: ["m1", "p1", "conn-abcdefgh-1", true] },
      { call: "trackPendingRequest", args: ["m1", "p1", "conn-abcdefgh-1", false, true] },
      { call: "trackPendingRequest", args: ["m1", "p1", "conn-abcdefgh-1", true] },
      { call: "deleteApiKey", args: ["$k4.id"] },
      ...PERIODS.flatMap((period) => [
        { call: "getKeyUsage", args: [period] },
        { call: "getKeyUsage", args: [period, "$k1.id"] },
        { call: "getUsageStats", args: [period, "$k1.id"] },
      ]),
      { call: "getUsageStats", args: ["7d", "$k3.id"] },
      { call: "getUsageStats", args: ["7d", null] },
      { call: "getUsageStats", args: ["7d", "nope"] },
      { call: "getUsageStats", args: ["bogus", "$k1.id"] },
      { call: "getKeyUsage", args: ["7d", "nope"] },
      { call: "getKeyUsage", args: ["bogus"] },
      { call: "getKeyUsage", args: ["7d", null] },
      { call: "dump" },
    ],
  },
];
