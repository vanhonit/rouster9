#!/usr/bin/env node
// F7b(c): causal composition oracle for the unstubbed streaming scenario (real
// streamHandler.js/stream.js on Node, the real LiveStream pump on Rust). Scheduling
// boundary is explicit: Node WHATWG microtask/timer order is NOT compared against the
// Rust tokio pump. Each trace is projected into independent ordered lanes (every row
// kept, full values), and cross-layer causal prerequisites are checked on BOTH sides.
// Exactly two observed scheduler differences are admitted, nothing more:
//   (1) sink-write deferral — Node's sink flushes a chunk's converted writes past the
//       next chunk's tap block (activity/touch/dbg/timer re-arm); the Rust pump writes
//       them right after the chunk's own effects. The write lane itself (bytes, order)
//       must still be identical.
//   (2) terminal onFinish — the controller's final pendingFinish lands AFTER the client
//       close/finish rows on Node and BEFORE them on Rust (chatCore.js:547/553 vs the
//       pump's done_callback). It must stay after the completion rows on both sides.
// Unknown row kinds, missing/extra rows, wrong payloads, wrong lane order, probe
// errors and any violated prerequisite are rejected. The gate is pinned to this one
// scenario and its 62 rows; drift must be re-pinned deliberately.
import { mkdtempSync, readFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
const repo = resolve(new URL('../..', import.meta.url).pathname);
const scenario = join(repo, 'rust/testkit/f3-scenarios/smoke-stream-real.json');
const EXPECTED_ROWS = 62;
const root = mkdtempSync(join(process.env.HERMES_SCRATCH_DIR || process.env.TMPDIR || '/tmp', 'f7b-'));
function run(side, output) {
  const cmd = side === 'node'
    ? ['node', '--import', './rust/testkit/f3-loader-register.mjs', '--import', './rust/testkit/crypto-global-register.mjs', 'rust/testkit/f3-node-probe.mjs', scenario, output]
    : ['cargo', 'run', '--quiet', '--manifest-path', 'rust/nr-chat-core/Cargo.toml', '--example', 'f3_chat_probe', '--', scenario, output];
  const result = spawnSync('bash', [join(repo, 'rust/testkit/heavy.sh'), '--', ...cmd], { cwd: repo, encoding: 'utf8', timeout: 120000 });
  if (result.error || result.status !== 0) throw Error(`${side} process failed (status ${result.status}): ${result.error || result.stderr || result.stdout}`);
  const text = readFileSync(output, 'utf8');
  if (!text.trim()) throw Error(`${side} trace empty`);
  const rows = text.trim().split('\n').map(JSON.parse);
  if (rows.some(row => row.ev === 'probe_error' || row.ev === 'NOT_PORTED')) throw Error(`${side} trace is incomplete or stubbed`);
  return rows;
}
// Known row vocabulary. Anything outside it is a probe/contract change, not a
// scheduling difference: reject instead of silently lane-grouping a new kind.
const USAGE_FNS = new Set(['trackPendingRequest', 'pendingTouch', 'pendingFinish', 'appendRequestLog', 'saveRequestDetail', 'saveRequestUsage', 'saveUsageStats']);
const SINK_OPS = new Set(['write', 'activity', 'close', 'finish']);
const TIMER_OPS = new Set(['set', 'clear']);
const DBG_TAGS = new Set(['STREAM', 'SSE']);
function laneOf(row) {
  if (row.ev === 'usage') { if (!USAGE_FNS.has(row.fn)) throw Error(`unknown usage fn: ${JSON.stringify(row)}`); return 'usage'; }
  if (row.ev === 'sink') { if (!SINK_OPS.has(row.op)) throw Error(`unknown sink op: ${JSON.stringify(row)}`); return row.op === 'write' ? 'sinkWrite' : 'sinkLifecycle'; }
  if (row.ev === 'timer') { if (!TIMER_OPS.has(row.op)) throw Error(`unknown timer op: ${JSON.stringify(row)}`); return 'timer'; }
  if (row.ev === 'dbg') { if (!DBG_TAGS.has(row.tag)) throw Error(`unknown dbg tag: ${JSON.stringify(row)}`); return 'dbg'; }
  if (row.ev === 'rlog' || row.ev === 'exec' || row.ev === 'result') return 'flow';
  throw Error(`unknown row kind: ${JSON.stringify(row)}`);
}
// Project into ordered lanes. No row is discarded and no value is normalized; only the
// interleaving BETWEEN lanes is allowed to differ (the WHATWG/tokio boundary).
function lanes(rows) {
  const out = {};
  for (const row of rows) (out[laneOf(row)] ??= []).push(JSON.stringify(row));
  return out;
}
const starts = (row, prefix) => row.ev === 'dbg' && String(row.msg || '').startsWith(prefix);
const positions = (rows, pred) => rows.map((r, i) => pred(r) ? i : -1).filter(i => i >= 0);
// Causal prerequisites that hold under BOTH schedulers. `side` names the trace in errors.
function checkCausality(rows, side) {
  const errs = [];
  const fail = msg => errs.push(`${side}: ${msg}`);
  const results = positions(rows, r => r.ev === 'result');
  if (results.length !== 1 || results[0] !== rows.length - 1) fail('the single result row must be last');
  const writes = positions(rows, r => r.ev === 'sink' && r.op === 'write');
  const closes = positions(rows, r => r.ev === 'sink' && r.op === 'close');
  const finishes = positions(rows, r => r.ev === 'sink' && r.op === 'finish');
  if (closes.length !== 1 || finishes.length !== 1) fail('exactly one sink close and one sink finish expected');
  else {
    if (writes.length && Math.max(...writes) > closes[0]) fail('sink write after sink close');
    if (closes[0] > finishes[0]) fail('sink close after sink finish');
  }
  // onActivity (per raw chunk) then its touch callback; the pipe-start touch precedes all.
  const touches = positions(rows, r => r.ev === 'usage' && r.fn === 'pendingTouch');
  const acts = positions(rows, r => r.ev === 'sink' && r.op === 'activity');
  if (acts.length !== touches.length - 1) fail(`activity/touch pairing: ${acts.length} activities vs ${touches.length} touches`);
  else if (acts.some((a, i) => !(touches[i] < a && a < touches[i + 1]))) fail('activity not between its previous and following touch');
  // Watchdog lane: strict set/clear alternation with sequential ids.
  let expect = 'set', id = 1;
  for (const row of rows.filter(r => r.ev === 'timer')) {
    if (row.op !== expect || row.id !== id) { fail(`timer lane: expected ${expect} id ${id}, got ${JSON.stringify(row)}`); break; }
    if (expect === 'set') { expect = 'clear'; } else { id += 1; expect = 'set'; }
  }
  // Tap resets the watchdog (clear, set) after the chunk dbg and BEFORE that chunk's
  // provider log rows (the transform runs after the tap re-arms the deadline).
  const rlogs = positions(rows, r => r.ev === 'rlog');
  for (const p of positions(rows, r => starts(r, 'chunk #'))) {
    const q = rlogs.find(q => q > p) ?? rows.length;
    const ops = rows.slice(p + 1, q).filter(r => r.ev === 'timer').map(r => r.op);
    if (JSON.stringify(ops) !== JSON.stringify(['clear', 'set'])) fail(`chunk dbg @${p + 1}: tap timer re-arm not (clear,set) before the chunk's provider log`);
  }
  // EOF clears the stall deadline before the flush debug line.
  const eof = positions(rows, r => starts(r, 'upstream EOF'));
  const flush = positions(rows, r => starts(r, 'flush'));
  if (eof.length === 1 && flush.length === 1 && !rows.slice(eof[0] + 1, flush[0]).some(r => r.ev === 'timer' && r.op === 'clear')) fail('EOF did not clear the timer before flush');
  // Every written line was produced (and provider-logged) earlier, in write order.
  let cursor = 0;
  for (const w of writes) {
    const data = rows[w].data;
    const q = rlogs.slice(cursor).findIndex(q => rows[q].args?.[0] === data);
    if (q === -1 || rlogs[cursor + q] >= w) { fail(`write @${w + 1}: converted bytes not provider-logged earlier in order`); break; }
    cursor += q + 1;
  }
  // flush -> saveRequestDetail -> saveRequestUsage -> complete (streamingHandler.js:140-155)
  const detail = positions(rows, r => r.ev === 'usage' && r.fn === 'saveRequestDetail');
  const usage = positions(rows, r => r.ev === 'usage' && r.fn === 'saveRequestUsage');
  const complete = positions(rows, r => starts(r, 'complete'));
  if (flush.length === 1 && complete.length === 1 && !(flush[0] < detail.at(-1) && detail.at(-1) < usage.at(-1) && usage.at(-1) < complete[0])) fail('flush/detail/usage not ordered before complete');
  // Completion precedes the final pendingFinish, which may straddle close/finish (boundary 2).
  const pendFin = positions(rows, r => r.ev === 'usage' && r.fn === 'pendingFinish');
  if (complete.length !== 1 || !pendFin.length || !(complete[0] < pendFin.at(-1) && pendFin.at(-1) < rows.length - 1)) fail('final pendingFinish not between complete debug and result');
  if (errs.length) throw Error(errs.join('; '));
}
function compare(nodeRows, rustRows) {
  for (const [side, rows] of [['Node', nodeRows], ['Rust', rustRows]]) {
    if (rows.length !== EXPECTED_ROWS) throw Error(`${side} trace has ${rows.length} rows; gate pinned to ${EXPECTED_ROWS} — re-pin deliberately if the scenario changed`);
  }
  checkCausality(nodeRows, 'Node');
  checkCausality(rustRows, 'Rust');
  // Only the client reader's writes and final controller callback may move.
  // Preserve the entire remaining cross-layer sequence, not just lane order.
  function stableFlow(rows) {
    const lastFinish = positions(rows, r => r.ev === 'usage' && r.fn === 'pendingFinish').at(-1);
    return rows.filter((r, i) => i !== lastFinish && !(r.ev === 'sink' && r.op === 'write')).map(r => JSON.stringify(r));
  }
  const aFlow = stableFlow(nodeRows), bFlow = stableFlow(rustRows);
  if (JSON.stringify(aFlow) !== JSON.stringify(bFlow)) {
    const k = aFlow.findIndex((row, i) => row !== bFlow[i]);
    throw Error(`non-scheduler order differs at stable row ${k + 1}`);
  }
  const nodeLanes = lanes(nodeRows), rustLanes = lanes(rustRows);
  for (const name of Object.keys(nodeLanes)) if (!rustLanes[name]) throw Error(`Rust trace missing lane ${name}`);
  for (const name of Object.keys(rustLanes)) if (!nodeLanes[name]) throw Error(`Rust trace has unexpected lane ${name}`);
  for (const name of Object.keys(nodeLanes)) {
    const a = nodeLanes[name], b = rustLanes[name];
    if (a.length !== b.length) throw Error(`lane ${name}: Node ${a.length} rows vs Rust ${b.length}`);
    const k = a.findIndex((x, i) => x !== b[i]);
    if (k >= 0) throw Error(`lane ${name} row ${k + 1} differs:\n  Node: ${a[k]}\n  Rust: ${b[k]}`);
  }
  return Object.fromEntries(Object.entries(nodeLanes).map(([k, v]) => [k, v.length]));
}
// Mutate a copied trace for --selftest; every mutation must be rejected.
const mutate = {
  wrongBytes(rows) { const i = positions(rows, r => r.ev === 'sink' && r.op === 'write')[0]; rows[i] = { ...rows[i], data: rows[i].data.replace('chatcmpl', 'MUTATED') }; },
  missingTimer(rows) { const i = positions(rows, r => r.ev === 'timer').at(-1); rows.splice(i, 1); },
  reversedUsage(rows) { const d = positions(rows, r => r.ev === 'usage' && r.fn === 'saveRequestDetail').at(-1); const u = positions(rows, r => r.ev === 'usage' && r.fn === 'saveRequestUsage').at(-1); [rows[d], rows[u]] = [rows[u], rows[d]]; },
  invalidCausalOrder(rows) { const w = positions(rows, r => r.ev === 'sink' && r.op === 'write').at(-1); const c = positions(rows, r => r.ev === 'sink' && r.op === 'close')[0]; rows.splice(c + 1, 0, rows.splice(w, 1)[0]); },
};
function main() {
  if (process.argv.includes('--selftest')) {
    const first = compare(run('node', join(root, 'n1.jsonl')), run('rust', join(root, 'r1.jsonl')));
    const second = compare(run('node', join(root, 'n2.jsonl')), run('rust', join(root, 'r2.jsonl')));
    if (JSON.stringify(first) !== JSON.stringify(second)) throw Error('non-deterministic lane projection between runs');
    const nodeRows = run('node', join(root, 'n3.jsonl'));
    const rustRows = run('rust', join(root, 'r3.jsonl'));
    for (const [name, mutateFn] of Object.entries(mutate)) {
      const copy = rustRows.map(r => ({ ...r }));
      mutateFn(copy);
      try { compare(nodeRows, copy); } catch { continue; }
      throw Error(`mutation not rejected: ${name}`);
    }
    console.log(`SELFTEST PASS F7b(c): original twice identical, ${Object.keys(mutate).length} mutations rejected (${Object.keys(mutate).join(', ')})`);
    return;
  }
  const counts = compare(run('node', join(root, 'node.jsonl')), run('rust', join(root, 'rust.jsonl')));
  console.log(`PASS F7b(c) ${EXPECTED_ROWS} rows: ${Object.entries(counts).map(([k, v]) => `${k}=${v}`).join(' ')}; ordered lanes + causal prerequisites`);
  console.log('Boundary: WHATWG/tokio scheduling interleaving is not asserted; only the two documented differences are admitted (sink-write deferral, terminal onFinish vs close/finish).');
}
try { main(); } catch (error) {
  console.error(`RED F7b(c) composition mismatch: ${error.message}`);
  console.error('Boundary: WHATWG microtask/timer interleaving is intentionally not asserted.');
  process.exitCode = 1;
}
