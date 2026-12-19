// Contract for the per-request pending handle of src/lib/db/repos/usageRepo.js:169-221
// (upstream 0856cacc): `trackPendingRequest(model, provider, connectionId, started)` returns a
// handle `{ finish(failed), touch() }`, ONE idle timer PER REQUEST (15 min, refreshed by
// touch), `finish(true)` sets lastErrorProvider (provider lowercased) and arms the 10 s
// error-highlight timer, and the legacy `started=false` call finishes the FIRST request of the
// group. `activity` is emitted only when a group appears (size 0-1) and when a finish empties
// it (1-0), and the group is deleted from the map at 0. The handle is an opaque `pending#N` id
// in the trace (first-appearance numbering, like a3-norm's uuids): the ops `trackPendingStart`,
// `pendingFinish {id, failed}`, `pendingTouch {id}` and `activeProviders` hold it on both
// probes against the same original.
// Read-only for porting agents: when it fails, fix the port, not this file.
const start = (model, provider, connectionId) => ({
  call: "trackPendingStart",
  args: [model, provider, connectionId],
});
const finish = (id, failed) => ({
  call: "pendingFinish",
  args: failed === undefined ? [id] : [id, failed],
});
const touch = (id) => ({ call: "pendingTouch", args: [id] });

export default () => [
  {
    name: "repo-usage-pending",
    // The pending groups are module state shared by the whole process: kept out of crud-all.
    solo: true,
    ops: [
      { call: "init" },
      // (a) Two starts on one key, finished in reverse order: the counts go 2-1-0, the group
      // is deleted at 0, and the only two `activity` emits are at size 0-1 (the first start)
      // and 1-0 (the finish that empties the group); 1-2 and 2-1 emit nothing.
      start("m1", "p1", "conn-abcdefgh-1"),
      start("m1", "p1", "conn-abcdefgh-1"),
      { call: "getActiveRequests" },
      { call: "activeProviders" },
      finish("pending#2"),
      { call: "getActiveRequests" },
      { call: "activeProviders" },
      finish("pending#1"),
      { call: "getActiveRequests" },
      { call: "activeProviders" },
      // (b) touch() refreshes the idle deadline (15 min): the same advance that would fire an
      // untouched timer one read later now needs the full 15 min from the touch.
      start("m2", "p2", "conn-abcdefgh-1"),
      { call: "advance", args: [899999] },
      { call: "getActiveRequests" },
      touch("pending#3"),
      { call: "advance", args: [1] },
      { call: "getActiveRequests" },
      { call: "advance", args: [899998] },
      { call: "getActiveRequests" },
      // The finish the timeout ran schedules its `pending` stats event 150 ms ahead.
      { call: "advance", args: [150] },
      { call: "activeProviders" },
      // (c) finish(true) sets lastErrorProvider (the provider lowercased) and arms the 10 s
      // highlight timer, whose fire schedules a `pending` stats event 150 ms later.
      start("m3", "P3", "conn-abcdefgh-1"),
      finish("pending#4", true),
      { call: "getActiveRequests" },
      { call: "advance", args: [9999] },
      { call: "getActiveRequests" },
      { call: "advance", args: [150] },
      { call: "getActiveRequests" },
      { call: "activeProviders" },
      // Two failures back to back: clearTimeout(lastErrorProvider.timer) drops the first
      // highlight, only the second one fires and reports "p5".
      start("m4", "p4", null),
      start("m5", "p5", null),
      finish("pending#5", true),
      finish("pending#6", true),
      { call: "getActiveRequests" },
      { call: "advance", args: [9999] },
      { call: "advance", args: [150] },
      { call: "getActiveRequests" },
      // (d) The legacy `started=false` call finishes the FIRST request of the group: finishing
      // that same request again is a no-op, so the count stays at 1.
      start("m6", "p6", "conn-abcdefgh-1"),
      start("m6", "p6", "conn-abcdefgh-1"),
      { call: "getActiveRequests" },
      { call: "trackPendingRequest", args: ["m6", "p6", "conn-abcdefgh-1", false] },
      finish("pending#7"),
      { call: "getActiveRequests" },
      finish("pending#8"),
      { call: "getActiveRequests" },
      { call: "activeProviders" },
      // (e) An idle timeout finishes exactly ONE request: the second starts 1 read later, so
      // its timer fires 15 min later and the counts go 2-1-0 in two separate advances.
      start("m7", "p7", "conn-abcdefgh-1"),
      { call: "advance", args: [899999] },
      start("m7", "p7", "conn-abcdefgh-1"),
      { call: "getActiveRequests" },
      { call: "advance", args: [1] },
      { call: "getActiveRequests" },
      { call: "advance", args: [899998] },
      { call: "getActiveRequests" },
      { call: "activeProviders" },
      { call: "dump" },
    ],
  },
];
