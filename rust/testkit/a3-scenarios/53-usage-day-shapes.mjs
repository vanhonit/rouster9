// Contract for the day summaries of usageRepo.js that a foreign or damaged database can hold:
// `usageDaily.data` that is `null`, a number, an array, or holds string totals. The original
// fails inside `saveRequestUsage` exactly where V8 does (logged, transaction rolled back) and
// `getUsageStats` throws on a `null` day; the port must do the same and never panic.
// Read-only for porting agents: when one fails, fix the port, not this file.
import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";

const usage = (over = {}) => ({
  provider: "fakeprov",
  model: "fake-model",
  tokens: { prompt_tokens: 10, completion_tokens: 5 },
  connectionId: "conn-abcdefgh-1",
  apiKey: "sk-fake-0000000000000001",
  status: "ok",
  ...over,
});
const at = (day) => `2026-12-${day}T15:05:00.000Z`;

export default () => [
  {
    name: "repo-usage-day-shapes",
    solo: true,
    ops: [
      { call: "init" },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("10") })] },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("11") })] },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("12") })] },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("13") })] },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("14") })] },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("15") })] },
      { call: "saveRequestUsage", args: [usage({ timestamp: at("16") })] },
      { call: "getUsageHistory" },
      { call: "getUsageStats", args: ["all"] },
      { call: "getUsageStats", args: ["7d"] },
      { call: "getChartData" },
      { call: "getChartData", args: ["30d"] },
      { call: "getRecentLogs" },
      { call: "dump" },
    ],
    setup: (dataDir) => {
      fs.mkdirSync(path.join(dataDir, "db"), { recursive: true });
      const db = new DatabaseSync(path.join(dataDir, "db", "data.sqlite"));
      db.exec("CREATE TABLE IF NOT EXISTS usageDaily (dateKey TEXT PRIMARY KEY, data TEXT NOT NULL)");
      const insert = db.prepare("INSERT OR IGNORE INTO usageDaily(dateKey, data) VALUES(?, ?)");
      const empty = { byModel: {}, byAccount: {}, byApiKey: {}, byEndpoint: {} };
      insert.run("2026-12-10", "null");
      insert.run("2026-12-11", "5");
      insert.run("2026-12-12", JSON.stringify({ requests: 1, promptTokens: 2, completionTokens: 3, cost: 0, byProvider: 5, ...empty }));
      insert.run("2026-12-13", JSON.stringify({ requests: 1, promptTokens: 2, completionTokens: 3, cost: 0, byProvider: { fakeprov: 5 }, ...empty }));
      insert.run("2026-12-14", JSON.stringify({ requests: 1, promptTokens: 2, completionTokens: 3, cost: 0, byProvider: [], ...empty }));
      insert.run("2026-12-15", JSON.stringify({ requests: "5", promptTokens: 2, completionTokens: 3, cost: 0, byProvider: {}, ...empty }));
      insert.run("2026-12-16", JSON.stringify([1, 2]));
      db.exec("PRAGMA wal_checkpoint(TRUNCATE)");
      db.close();
    },
  },
];
