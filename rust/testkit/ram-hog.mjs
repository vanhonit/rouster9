// Grows to <GB> GiB of live memory in about five seconds and holds it for a minute: the
// selftest of rust/testkit/capped.py. Usage: node rust/testkit/ram-hog.mjs <GB>
const gb = Number(process.argv[2] || 1);
const one = new Array(128 * 1024).fill(1.07); // 1 MiB of doubles
const blocks = [];
for (let i = 0; i < gb * 1024; i += 1) {
  blocks.push(Float64Array.from(one));
  await new Promise((resolve) => setTimeout(resolve, 4));
}
await new Promise((resolve) => setTimeout(resolve, 60_000));
