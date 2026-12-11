// Extra database import/export coverage.
export default () => [
  {
    name: "repo-db-export-import-extra",
    ops: [
      { call: "init" },
      { call: "importDb", args: [{ providerConnections: [], providerNodes: [], proxyPools: [], apiKeys: [], combos: [], modelAliases: {}, customModels: [], mitmAlias: {}, pricing: {} }] },
      { call: "exportDb" },
      { call: "importDb", args: [{ apiKeys: [{ id: "bad", key: "k", access: { restricted: false, allow: ["x"] } }] }] },
      { call: "exportDb" },
      { call: "dump" },
    ],
  },
];
