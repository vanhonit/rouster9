// Contract for the deterministic runtime of the probe (timers, process hooks, Math.random),
// the part A3b needs: usageRepo and requestDetailsRepo keep module-level state and schedule
// work with setTimeout. The test operations below live in BOTH probes (rust/testkit/
// a3-node-probe.mjs and rust/nr-db/examples/probe.rs); they are not ported code.
//
//   timerSet [delay, label, nestedDelay?]   setTimeout(() => { console.log("timer", label, Date.now());
//                                               if (nestedDelay !== undefined)
//                                                 setTimeout(() => console.log("timer", label + "-child", Date.now()), nestedDelay);
//                                             }, delay); returns the timer id (1, 2, 3, ...; never reused)
//   timerClear [id]                         clearTimeout(id); an unknown or missing id does nothing
//   hookOn [event, label]                   process.on(event, () => console.log("hook", event, label))
//   hookOff [event]                         removes every handler of that event
//   processEmit [event]                     runs the handlers of that event
//   random [n]                              n Math.random() values, each as Math.random().toString(36)
//   clockNow                                Date.now()
//   advance [ms]                            moves the fake clock and fires the due timers
//
// Runtime rules (both sides):
//   R1 every Date.now() / new Date() read adds 1 ms to the fake clock (A3_FAKE_NOW is the first read)
//   R2 setTimeout(fn, delay): due = clock (read without a tick) + ToInt32(delay), a negative delay is 0
//      (NaN, undefined and a non-numeric string are 0); timers fire by (due, scheduling order)
//   R3 advance(ms): target = clock + ms (no tick); while a live timer is due (due <= target): the clock
//      is set to max(clock, due), the callback runs; afterwards the clock is at least target. A timer
//      scheduled by a callback joins the same round when it is due.
//   R4 process handlers of an event run in registration order; an async handler runs to completion
//      before the next one and before the operation returns. The database adapter owns
//      beforeExit / SIGINT / SIGTERM once `init` ran (its SIGINT and SIGTERM handlers exit the
//      process): 52-request-details.mjs covers them; this file uses signal names nobody owns.
//   R5 Math.random() returns 1/36, 2/36, ..., 35/36, 1/36, ... (exactly representable: "0.1" ... "0.z")
// `solo`: test operations of the probes, not repository behaviour. Read-only for porting agents.
export default () => [
  {
    name: "runtime-timers",
    solo: true,
    ops: [
      { call: "init" },
      { call: "timerSet", args: [150, "a"], as: "t1" },
      { call: "timerSet", args: [100, "b"], as: "t2" },
      { call: "timerSet", args: [100, "c"], as: "t3" },
      { call: "timerSet", args: [-5, "neg"], as: "t4" },
      { call: "timerSet", args: [{ $undefined: true }, "und"], as: "t5" },
      { call: "timerSet", args: [2147483648, "wrap"], as: "t6" },
      { call: "timerSet", args: [1.9, "frac"], as: "t7" },
      { call: "timerSet", args: ["50", "str"], as: "t8" },
      { call: "timerSet", args: ["abc", "nan"], as: "t9" },
      { call: "clockNow" },
      { call: "advance", args: [0] },
      { call: "clockNow" },
      { call: "timerClear", args: ["$t2"] },
      { call: "timerSet", args: [100, "p", 30], as: "t10" },
      { call: "advance", args: [100] },
      { call: "clockNow" },
      { call: "advance", args: [29] },
      { call: "advance", args: [1] },
      { call: "timerSet", args: [200, "x"] },
      { call: "timerSet", args: [200, "y"] },
      { call: "advance", args: [200] },
      { call: "timerClear", args: [null] },
      { call: "timerClear", args: [999] },
      { call: "timerSet", args: [50, "cleared"] },
      { call: "timerClear", args: [13] },
      { call: "advance", args: [50] },
      { call: "hookOn", args: ["exit", "h1"] },
      { call: "hookOn", args: ["exit", "h2"] },
      { call: "hookOn", args: ["SIGUSR2", "h3"] },
      { call: "processEmit", args: ["exit"] },
      { call: "processEmit", args: ["SIGUSR2"] },
      { call: "processEmit", args: ["SIGUSR1"] },
      { call: "hookOff", args: ["exit"] },
      { call: "processEmit", args: ["exit"] },
      { call: "random", args: [5] },
      { call: "random", args: [2] },
      { call: "clockNow" },
      { call: "advance", args: [5000] },
      { call: "clockNow" },
      { call: "dump" },
    ],
  },
];
