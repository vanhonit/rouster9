// Where two JSONL traces of the F2 / F3 harness first differ, down to the character.
// Usage: node rust/testkit/first-diff.mjs <node.jsonl> <rust.jsonl>
import { readFileSync } from "node:fs";

const [left, right] = process.argv.slice(2, 4).map((file) => readFileSync(file, "utf8").split("\n"));
const row = left.findIndex((line, i) => line !== right[i]);
if (row < 0 && left.length === right.length) {
  console.log("no difference");
} else {
  const at = row < 0 ? left.length : row;
  const [a, b] = [left[at] ?? "", right[at] ?? ""];
  let i = 0;
  while (i < a.length && a[i] === b[i]) i++;
  const cut = (text) => text.slice(Math.max(0, i - 160), i + 200);
  console.log(`row ${at + 1}, character ${i}\nleft:  ${cut(a)}\nright: ${cut(b)}`);
}
