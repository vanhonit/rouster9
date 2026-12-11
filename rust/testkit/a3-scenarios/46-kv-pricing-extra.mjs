import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";

function seed(dataDir) {
  fs.mkdirSync(path.join(dataDir, "db"), { recursive: true });
  const db = new DatabaseSync(path.join(dataDir, "db", "data.sqlite"));
  db.exec("CREATE TABLE IF NOT EXISTS kv (scope TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (scope, key))");
  const insert = db.prepare("INSERT OR IGNORE INTO kv(scope, key, value) VALUES(?, ?, ?)");
  for (const row of [
    ["pricing", "p", "[1,2]"], ["disabledModels", "p", "5"],
    ["modelAliases", "a", "\"x\""], ["mitmAlias", "t", "3"],
    ["customModels", "p|m|llm", "\"bad\""],
  ]) insert.run(...row);
  db.exec("PRAGMA wal_checkpoint(TRUNCATE)");
  db.close();
}

export default () => [{
    name: "repo-kv-pricing-extra",
  setup: seed,
  ops: [
    { call: "init" },
    { call: "getPricingForModel", args: [{ $undefined: true }, { $undefined: true }] },
    { call: "getPricingForModel", args: ["", ""] },
    { call: "getPricingForModel", args: [{ $undefined: true }, "m"] },
    { call: "getPricingForModel", args: [0, "m"] },
    { call: "resetPricing", args: [{ $undefined: true }, "m"] },
    { call: "resetPricing", args: ["p", { $undefined: true }] },
    { call: "resetPricing", args: [5, "m"] },
    { call: "resetPricing", args: [true, "m"] },
    { call: "updatePricing", args: [5] },
    { call: "updatePricing", args: [{ $undefined: true }] },
    { call: "updatePricing", args: [{ p: null }] },
    { call: "resetAllPricing" },
    { call: "getDisabledModels" },
    { call: "getDisabledByProvider", args: [{ $undefined: true }] },
    { call: "disableModels", args: [{ $undefined: true }, ["x"]] },
    { call: "disableModels", args: ["p", 3] },
    { call: "disableModels", args: ["p", []] },
    { call: "enableModels", args: [{ $undefined: true }, ["x"]] },
    { call: "enableModels", args: ["p", 3] },
    { call: "enableModels", args: ["p", []] },
    { call: "getMitmAlias", args: [{ $undefined: true }] },
    { call: "getMitmAlias", args: [null] },
    { call: "getMitmAlias", args: [3] },
    { call: "getModelAliases" },
    { call: "setModelAlias", args: [] },
    { call: "setModelAlias", args: [null, 3] },
    { call: "deleteModelAlias", args: [] },
    { call: "addCustomModel", args: [{ $undefined: true }] },
    { call: "addCustomModel", args: [null] },
    { call: "addCustomModel", args: [3] },
    { call: "addCustomModel", args: ["s"] },
    { call: "deleteCustomModel", args: [] },
    { call: "deleteCustomModel", args: [3] },
    { call: "dump" },
  ],
}];
