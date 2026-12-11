// Extra edge cases for settings and provider nodes.
export default () => [
  {
    name: "repo-settings-extra",
    ops: [
      { call: "init" },
      { call: "mergeWithDefaults", args: [{}] },
      { call: "mergeWithDefaults", args: [{ headroomUrl: null, outboundProxyUrl: "" }] },
      { call: "updateSettings", args: [{ cloudEnabled: false, requireApiKey: true }] },
      { call: "isCloudEnabled" },
      { call: "getCloudUrl" },
      { call: "dump" },
    ],
  },
  {
    name: "repo-nodes-extra",
    ops: [
      { call: "init" },
      { call: "createProviderNode", args: [{ id: "edge", type: "x", name: null }] },
      { call: "getProviderNodes", args: [{ type: "missing" }] },
      { call: "getProviderNodeById", args: ["missing"] },
      { call: "updateProviderNode", args: ["missing", {}] },
      { call: "deleteProviderNode", args: ["missing"] },
      { call: "dump" },
    ],
  },
];
