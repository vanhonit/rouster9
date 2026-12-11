// Additional settings argument edge cases.
export default () => [
  {
    name: "repo-settings-extra2",
    ops: [
      { call: "init" },
      { call: "mergeWithDefaults", args: [] },
      { call: "mergeWithDefaults", args: [null] },
      { call: "mergeWithDefaults", args: ["x"] },
      { call: "getSettings", args: [null] },
      { call: "updateSettings", args: [] },
      { call: "updateSettings", args: [null] },
      { call: "updateSettings", args: ["x"] },
      { call: "isCloudEnabled", args: [null] },
      { call: "getCloudUrl", args: [null] },
      { call: "dump" },
    ],
  },
];
