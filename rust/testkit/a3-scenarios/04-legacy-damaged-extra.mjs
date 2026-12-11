// More shapes of the legacy files that no released version wrote (03-legacy-damaged.mjs has the
// first fourteen): the remaining lists, a row that is an array, and the usage / disabled /
// request-details files. One damaged shape per scenario. `solo`: these seed legacy files of
// their own and stay out of `crud-all`. Read-only for porting agents.
const OPS = [{ call: "init" }, { call: "advance", args: [6000] }, { call: "dump" }];

export default ({ w }) => {
  const file = (name, fileName, data) => ({
    name: `legacy-damaged-extra-${name}`,
    solo: true,
    ops: OPS,
    setup: (dir) => {
      w(dir, fileName, data);
    },
  });
  const main = (name, data) => file(name, "db.json", data);
  return [
    main("node-string-table", { providerNodes: "ab" }),
    main("node-object-table", { providerNodes: { a: 1 } }),
    main("keys-string-table", { apiKeys: "x" }),
    main("keys-object-table", { apiKeys: {} }),
    main("combos-number-table", { combos: 7 }),
    main("pools-boolean-table", { proxyPools: true }),
    main("custom-models-object", { customModels: { id: "m" } }),
    main("custom-models-number", { customModels: 3 }),
    main("custom-model-string", { customModels: ["ab"] }),
    main("row-is-array", { providerConnections: [[1, 2]], combos: [[1]] }),
    main("row-is-boolean", { providerNodes: [true] }),
    main("disabled-number", { disabled: 5 }),
    main("daily-summary-number", { dailySummary: 5 }),
    main("daily-summary-string", { dailySummary: "ab" }),
    main("history-object", { history: { a: 1 } }),
    main("history-string-entry", { history: ["ab"] }),
    main("lifetime-string", { totalRequestsLifetime: "5" }),
    main("records-number", { records: 5 }),
    file("usage-null-entry", "usage.json", { history: [null] }),
    file("usage-string-history", "usage.json", { history: "ab" }),
    file("usage-object-history", "usage.json", { history: { a: 1 } }),
    file("usage-disabled-null", "disabledModels.json", null),
    file("usage-disabled-number", "disabledModels.json", 5),
    file("usage-disabled-array", "disabledModels.json", ["m"]),
    file("usage-disabled-string-entry", "disabledModels.json", { p: 5 }),
    file("details-null-record", "request-details.json", { records: [null] }),
    file("details-string-record", "request-details.json", { records: ["ab"] }),
    file("details-records-object", "request-details.json", { records: { a: 1 } }),
  ];
};
