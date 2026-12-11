// Scan harness artifacts for likely real secrets and run a deterministic self-test.
import { mkdtemp, writeFile, rm } from "node:fs/promises";
import { existsSync, statSync, readFileSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const SKIP = new Set([".git", "node_modules", ".scratch"]);
const fakeValue = value => value.includes("TEST-") || value.includes("ONLY") || value.startsWith("***");
// The A3 scenario fixtures (rust/testkit/a3-scenarios) seed obviously fake keys of this shape.
const fakePrefix = value => /^sk-fake-/.test(value);
const tokenPatterns = [
  /eyJ[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+\.[A-Za-z0-9_-]+/g,
  /sk-(?!test-FAKE-)[A-Za-z0-9_-]{20,}/g,
  /ya29\.[A-Za-z0-9_-]+/g,
  /AKIA[A-Z0-9]{16}/g,
  /ghp_[A-Za-z0-9_]{20,}/g,
  /xox[baprs]-[A-Za-z0-9-]{10,}/g,
  /-----BEGIN [^-]+ PRIVATE KEY-----/g,
];
function isBinary(path) {
  try { return readFileSync(path).includes(0); } catch { return true; }
}
function scanFile(path, hits) {
  if (isBinary(path)) return;
  const lines = readFileSync(path, "utf8").split("\n");
  lines.forEach((line, index) => {
    for (const pattern of tokenPatterns) {
      for (const match of line.matchAll(pattern)) {
        if (!fakeValue(match[0]) && !fakePrefix(match[0])) {
          hits.push(`${path}:${index + 1}:${match[0].slice(0, 16)}…`);
        }
      }
    }
    const keyWord = /(key|token|secret|authorization|password|bearer)/i.test(line);
    if (keyWord && /\b[A-Fa-f0-9]{40,}\b/.test(line)) {
      hits.push(`${path}:${index + 1}:key-like-hex`);
    }
  });
}
function scanPath(path, hits) {
  const stat = statSync(path);
  if (!stat.isDirectory()) return scanFile(path, hits);
  for (const name of readdirSync(path)) {
    if (!SKIP.has(name)) scanPath(join(path, name), hits);
  }
}
async function selfTest() {
  const directory = await mkdtemp(join(tmpdir(), "9router-scan-"));
  const path = join(directory, "fixture.txt");
  const jwt = ["eyJaaa", "bbb", "ccc"].join(".");
  const key = "sk-" + "abcdefghijklmnopqrstuvwx";
  await writeFile(path, `jwt ${jwt}\napi ${key}\n`);
  const hits = [];
  scanPath(path, hits);
  await rm(directory, { recursive: true });
  if (hits.length !== 2) throw new Error(`selftest expected 2 hits, got ${hits.length}`);
  console.log("selftest: detected fake JWT and sk key");
}
if (process.argv.includes("--selftest")) await selfTest();
const hits = [];
for (const path of process.argv.slice(2).filter(value => value !== "--selftest")) {
  if (existsSync(path)) scanPath(path, hits);
}
if (hits.length) {
  console.error(hits.join("\n"));
  process.exit(1);
}
console.log("secret scan clean");
