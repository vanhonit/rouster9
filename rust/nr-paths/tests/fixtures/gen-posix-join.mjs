// Generates posix_join.json: Node v24 `path.posix.join` / `normalize` over edge cases and
// seeded random token combinations. Run: node rust/nr-paths/tests/fixtures/gen-posix-join.mjs
import { writeFileSync } from "node:fs";
import path from "node:path";

const edge = [
  [], [""], ["."], [".."], ["/"], ["//"], ["///x"], ["./"], ["../"], ["a/"], ["a//b"],
  ["/a/b/../../.."], ["a/b/../../../c/"], ["./rel/../data", "db"], ["", "x"], ["/..", "x"],
  ["é/..", "日本"], ["😀/../😀"], ["a/..b", ".c"], ["...", "x"], ["a/.../.."], [".a/./b"],
];
const tokens = ["a", "b", ".", "..", "...", "/", "//", "é", "日", "😀", ".x", "x.", ""];
let seed = 0x2545f491;
const random = () => ((seed = (seed * 1664525 + 1013904223) >>> 0), seed / 0x100000000);
const cases = [...edge];
while (cases.length < 3200) {
  const count = 1 + Math.floor(random() * 4);
  cases.push(Array.from({ length: count }, () =>
    Array.from({ length: 1 + Math.floor(random() * 3) }, () => tokens[Math.floor(random() * tokens.length)]).join("")));
}
const output = cases.map((parts) => ({
  parts,
  join: path.posix.join(...parts),
  normalize_of_first: path.posix.normalize(parts[0] ?? ""),
}));
writeFileSync(new URL("./posix_join.json", import.meta.url), `${JSON.stringify(output)}\n`);
console.log(`wrote ${output.length} cases`);
