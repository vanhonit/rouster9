#!/usr/bin/env node
// E3 RTK harness: the ORIGINAL compressMessages (open-sse/rtk/index.js:63) against the Rust port
// (nr_xlate_shared::rtk_index::compress::compress_messages) over one deterministic corpus.
// Each row compares the answer (stats or null), the body AFTER the call (the function mutates in
// place, partial mutation before a caught throw included) and every console.warn line.
//   node rust/testkit/e3-rtk-compress-diff.mjs              compare (exit 0 only when every row matches)
//   node rust/testkit/e3-rtk-compress-diff.mjs --selftest   Node against Node, then a mutated row
// Corpus texts: every string argument the recorded and test inputs of the RTK filter and autodetect
// crates hold (rust/nr-rtk-*/cases.jsonl, test-inputs.jsonl), each also repeated to cross the size
// floors, plus synthetic edges. Every text is wrapped in every message shape compressMessages reads.
import { mkdirSync, readdirSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";

const repo = resolve(new URL("../..", import.meta.url).pathname);
const run = join(process.env.HERMES_SCRATCH_DIR || process.env.TMPDIR || "/tmp", "e3-rtk-run");
mkdirSync(run, { recursive: true });

function corpusTexts() {
  const texts = new Set();
  const rustDir = join(repo, "rust");
  for (const crate of readdirSync(rustDir).filter((name) => name.startsWith("nr-rtk-")).sort()) {
    for (const file of ["test-inputs.jsonl", "cases.jsonl"]) {
      const path = join(rustDir, crate, file);
      if (!existsSync(path)) continue;
      for (const line of readFileSync(path, "utf8").split("\n")) {
        if (!line) continue;
        const row = JSON.parse(line);
        for (const arg of row.args || []) if (typeof arg === "string") texts.add(arg);
      }
    }
  }
  const base = [...texts].sort();
  const out = [];
  for (const text of base) {
    out.push(text);
    // Repeat short fixtures past MIN_COMPRESS_SIZE (500) and the 250-line floor.
    if (text.length > 0 && text.length < 500) out.push(Array(Math.ceil(600 / text.length) + 1).fill(text).join("\n"));
    if (text.length > 0 && text.split("\n").length < 250 && text.length * 260 < 200_000) out.push(Array(260).fill(text).join("\n"));
  }
  const filler = "INFO worker heartbeat ok id=7";
  out.push("x".repeat(499), "x".repeat(500), "y\n".repeat(250));
  out.push(Array(30).fill(`\x1b[32m${filler}\x1b[0m   `).join("\r\n"));
  out.push(Array(30).fill(`progress 10%\rprogress 50%\r${filler}\t `).join("\n"));
  out.push(Array(40).fill(`${filler} 中文 😀`).join("\n"));
  out.push(Array(40).fill(`\x1b]0;title\x07${filler}`).join("\n"));
  out.push(`${filler}\n`.repeat(15) + "WARN slow tick 2\n" + `${filler}\n`.repeat(15));
  // Autodetect edges (autodetect.js:20-29 and the helpers): each probe at the start, after a
  // filler block, with CRLF endings, and repeated, so the detection order and the regex anchors
  // (line start under /m, `$` before LF only, the 1024-unit window) decide the filter.
  const probes = [
    "On branch main", "x On branch main", "nothing to commit, working tree clean", "Changes to be committed:", " Changes not staged",
    "Untracked files:", "  Untracked files:", "commit abcdef1", "  commit 0123456789abcdef0123", "* | commit abcdef1", "commit abcdef1 extra",
    "commit ABCDEF1", "commit abc123", "xcommit abcdef1", "diff --git a/x b/x", " diff --git a/x b/x", "@@ -1,2 +1,2 @@", "x @@ -1 +1 @@",
    "=== test session starts ===", "x=== test session starts",
    '{"Action":"run","Package":"p","Test":"T"}', '{"Action":"output","Output":""}', '{"Time":"t","Action":"pass","Elapsed":0}',
    '\ufeff{"Action":"start","Package":"p"}', 'go: downloading x v1\n{"Action":"run","Test":"T"}', '{"Action":"bogus","Package":"p"}',
    '{"Action":"","Package":"p"}', '{"Action":"run"}', '[{"Action":"run","Package":"p"}]', '  {"Action":"skip","Package":"p"}',
    "  Compiling foo v1.0.0", "NPM WARN deprecated x", "npm ERR! code E1", "yarn error x", "Downloading crates", "added 12 packages",
    "[ERROR] boom", "BUILD SUCCESS", "BUILD FAILED", "   Finished dev", "Successfully installed a", "ERROR: x", "error: x",
    " M a.js\n?? b.js\nA  c.js", "MM a\nD  b\nR  c -> d\nxx e", "   12|a\n   13|b\n   14|c", " M a\n 1|b\n 2|c",
    "src/a.js:12:foo", "a:b:c", "a:1", "C:\\x\\y.js:10:z", ".\n./a\n./b/c", "a/b\nc/d\ne/f", "C:\\Users\\me\nC:/x/y\nD:\\z",
    "a/b:1\nc/d\ne/f", "├── a\n└── b", "│  x", "total 12", "total 12 x", "drwxr-xr-x 2 u g\n-rw-r--r-- 1 u g\nlrwxrwxrwx 1 u g",
    "Result of search in '/x' (total 3 files):", "Result of search in '/x' (total 1 file):", "Result of search in '/x' (total x files):",
    // Review findings: line terminators inside a line, \s spanning lines, and near-misses.
    "a\rcommit abcdef1", "a\rdiff --git x", "a\u2028On branch x", "added 12 files", "added 12 packages ok", "Compiling\tfoo",
    "Finished\nnext", "Finished", "\nCompiling\nfoo", " M \n M \n M ", " M a\n M b\n M c", "1:/x/y\n2:/z\n3:/w", "a:/x/y\nb:/z\nc:/w",
    "├ ── a\n└ ── b", "├──", "total \nx", "total 1\r", "Result of 'x' search in '/x' (total 3 files):", "Result of search in 'a'b' (total 3 files):",
    "\u00a0Compiling x", "\u0085Compiling x", "\ufeffCompiling x", "npm Err! x", "yarn WARN x", "BUILD success", "Successfully built x",
  ];
  const neutral = Array(24).fill("plain words here").join("\n");
  for (const probe of probes) {
    out.push(`${probe}\n${neutral}`);
    out.push(`${neutral}\n${probe}`);
    out.push(`${probe}\n${neutral}`.split("\n").join("\r\n"));
    out.push(Array(30).fill(probe).join("\n"));
  }
  // The 1024-unit window: a marker just inside, just outside, and a surrogate pair split by it.
  out.push(`${"a".repeat(1000)}\nOn branch main\n${neutral}`, `${"a".repeat(1030)}\nOn branch main\n${neutral}`);
  out.push(`${"a".repeat(1023)}😀\ncommit abcdef1\n${neutral}`, `${"é".repeat(1010)}\ncommit abcdef1\n${neutral}`);
  out.push(Array(260).fill("   7|code line").join("\n"), Array(260).fill("code line").join("\n"), Array(240).fill("x").join("\n"));
  return out;
}

// Each wrapper answers [body, label] for one text; names cover a read tool, a normal tool and no name.
const NAMES = ["bash", "read_file", "View", null];
function shapes(text, i) {
  const name = NAMES[i % NAMES.length];
  const calls = name ? [{ id: "c1", type: "function", function: { name, arguments: "{}" } }] : [];
  const uses = name ? [{ type: "tool_use", id: "t1", name, input: {} }] : [];
  return [
    { messages: [{ role: "assistant", content: null, tool_calls: calls }, { role: "tool", tool_call_id: "c1", content: text }] },
    { messages: [{ role: "assistant", tool_calls: calls }, { role: "tool", tool_call_id: "c1", content: [{ type: "text", text }, { type: "image" }, null] }] },
    { messages: [{ role: "assistant", content: uses }, { role: "user", content: [{ type: "tool_result", tool_use_id: "t1", content: text }] }] },
    { messages: [{ role: "assistant", content: uses }, { role: "user", content: [{ type: "tool_result", tool_use_id: "t1", content: [{ type: "text", text }, { type: "text", text: 5 }] }] }] },
    { messages: [{ role: "user", content: [{ type: "tool_result", tool_use_id: "t1", is_error: true, content: text }] }] },
    { input: [...(name ? [{ type: "function_call", call_id: "f1", name }] : []), { type: "function_call_output", call_id: "f1", output: text }] },
    { input: [{ type: "function_call", call_id: "f1", name: name || "x" }, { type: "function_call_output", call_id: "f1", output: [{ type: "input_text", text }, { type: "output_text", text }] }] },
    { conversationState: { history: [{ assistantResponseMessage: { toolUses: name ? [{ toolUseId: "k1", name }] : [] } }, { userInputMessage: { userInputMessageContext: { toolResults: [{ toolUseId: "k1", content: [{ text }, { json: 1 }] }, { toolUseId: "k1", status: "error", content: [{ text }] }] } } }] } },
    { conversationState: { history: [], currentMessage: { userInputMessage: { userInputMessageContext: { toolResults: [{ toolUseId: "k9", content: [{ text }] }] } } } } },
  ];
}

const EDGES = [
  null, {}, { messages: "x" }, { messages: [null, 5, "s", { role: "tool", content: 7 }] }, { input: {} },
  { messages: [{ role: "user", content: [null, { type: "tool_result" }, { type: "tool_result", content: null }] }] },
  { messages: [{ tool_calls: [null, { id: "a" }, { id: "b", function: {} }] }, { content: [{ type: "tool_use", id: "", name: "n" }] }] },
  { conversationState: null }, { conversationState: { history: "h" } },
  { conversationState: { history: [{ userInputMessage: { userInputMessageContext: { toolResults: [null] } } }] } },
  { conversationState: { history: [{ userInputMessage: { userInputMessageContext: { toolResults: [{ content: [{ text: "q".repeat(600) }] }, null] } } }] } },
  { messages: [{ role: "tool", content: "a\n".repeat(400) }], input: [{ type: "function_call_output", output: "b" }] },
];

function buildCorpus(path) {
  const rows = [];
  let id = 0;
  const texts = corpusTexts();
  texts.forEach((text, i) => {
    for (const body of shapes(text, i)) rows.push({ id: id++, enabled: true, body });
  });
  // Detection rows: every corpus text straight into detectFilter / autoDetectFilter.
  for (const text of texts) rows.push({ id: id++, detect: text });
  for (const body of EDGES) for (const enabled of [true, 1, "on"]) rows.push({ id: id++, enabled, body });
  for (const enabled of [false, 0, "", null]) rows.push({ id: id++, enabled, body: shapes("x".repeat(900), 0)[0] });
  // RAW_CAP (10 MiB): one row just over the cap, one at it.
  for (const size of [10 * 1024 * 1024 + 1, 10 * 1024 * 1024]) rows.push({ id: id++, enabled: true, body: shapes("w\n".repeat(size / 2 | 0) + (size % 2 ? "w" : ""), 0)[0] });
  writeFileSync(path, rows.map((row) => JSON.stringify(row)).join("\n") + "\n");
  return { rows: rows.length, texts: texts.length };
}

const heavy = (args) => spawnSync("bash", [join(repo, "rust/testkit/heavy.sh"), "--", ...args], { cwd: repo, encoding: "utf8", maxBuffer: 1 << 26 });
const node = (corpus, out) => heavy(["node", "rust/testkit/e3-rtk-node-probe.mjs", corpus, out]);
const rust = (corpus, out) => heavy(["cargo", "run", "--quiet", "--release", "--manifest-path", "rust/nr-chat-core/Cargo.toml", "--example", "e3_rtk_probe", "--", corpus, out]);
const rows = (path) => (existsSync(path) ? readFileSync(path, "utf8").trim().split("\n").filter(Boolean) : []);
const short = (text) => (text && text.length > 700 ? `${text.slice(0, 700)}...(${text.length} chars)` : text);

function compare(a, b, expected) {
  if (a.length !== expected || b.length !== expected) return { diffs: [`row count: node ${a.length}, rust ${b.length}, corpus ${expected}`], same: 0 };
  const diffs = [];
  let same = 0;
  a.forEach((line, i) => (line === b[i] ? same++ : diffs.push(i)));
  return { diffs, same };
}

function main() {
  const corpus = join(run, "corpus.jsonl");
  const { rows: total, texts } = buildCorpus(corpus);
  console.log(`corpus: ${total} rows from ${texts} texts`);
  if (total === 0) throw Error("empty corpus");
  const a = join(run, "node.jsonl");
  const resA = node(corpus, a);
  if (resA.status !== 0) {
    console.log(`node probe exit ${resA.status}: ${short(resA.stderr)}`);
    process.exit(1);
  }
  if (process.argv.includes("--selftest")) {
    const b = join(run, "node2.jsonl");
    node(corpus, b);
    const base = compare(rows(a), rows(b), total);
    if (base.diffs.length) throw Error(`Node against Node differs: ${base.diffs.length}`);
    const mutated = rows(a);
    mutated[7] = mutated[7].replace('"body":', '"body":{"m":1},"x":');
    const m = compare(rows(a), mutated, total);
    if (m.diffs.length !== 1) throw Error("a mutated row was not detected");
    console.log("SELFTEST PASS");
    return;
  }
  const r = join(run, "rust.jsonl");
  const resR = rust(corpus, r);
  if (resR.status !== 0) {
    console.log(`rust probe exit ${resR.status}: ${short(resR.stderr)}`);
    process.exit(1);
  }
  const { diffs, same } = compare(rows(a), rows(r), total);
  const nodeRows = rows(a);
  const rustRows = rows(r);
  // Mismatch classes: the filters Node and Rust applied, and whether the warnings differ.
  const label = (ret) => (ret && typeof ret === "object" ? (ret.hits || []).map((hit) => hit.filter).join("+") || "none" : String(ret));
  const classes = new Map();
  for (const k of diffs) {
    if (typeof k === "string") continue;
    const n = JSON.parse(nodeRows[k]);
    const m = JSON.parse(rustRows[k]);
    if ("detect" in n) {
      const key = `detect node ${n.detect} | rust ${m.detect}`;
      const entry = classes.get(key) || { count: 0, first: k };
      entry.count++;
      classes.set(key, entry);
      continue;
    }
    const key = `node ${label(n.ret)} | rust ${label(m.ret)}${JSON.stringify(n.warns) === JSON.stringify(m.warns) ? "" : " | warns differ"}`;
    const entry = classes.get(key) || { count: 0, first: k };
    entry.count++;
    classes.set(key, entry);
  }
  for (const [key, entry] of [...classes].sort((x, y) => y[1].count - x[1].count)) console.log(`CLASS ${entry.count} rows (first ${entry.first}): ${key}`);
  for (const k of diffs.slice(0, 5)) {
    if (typeof k === "string") console.log(k);
    else console.log(`DIFF row ${k}\n  corpus: ${short(rows(corpus)[k])}\n  node:   ${short(nodeRows[k])}\n  rust:   ${short(rustRows[k])}`);
  }
  console.log(`E3 RTK ${same}/${total} rows match`);
  if (diffs.length) process.exit(1);
  console.log("E3 RTK PASS");
}
main();
