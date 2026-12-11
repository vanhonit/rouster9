// Compares nr-auth's V8-compatible JSON parser (examples/b1_json_probe.rs) with JSON.parse of the
// node on PATH (pinned: 24.19.0) over the cases b1-json-cases.mjs wrote.
//   node b1-json-diff.mjs             PASS n/n (exit 0) or FAIL mismatches k/n (exit 1)
//   node b1-json-diff.mjs --selftest  five altered expectations must be reported (exit 1)
import fs from 'node:fs';
import {spawnSync} from 'node:child_process';

const CASES = '/Users/honnguyen/.hermes/cache/scratch/b1-json/cases.json';
const MUTATED = CASES + '.mutated';
const selftest = process.argv.includes('--selftest');

let cases = JSON.parse(fs.readFileSync(CASES, 'utf8'));
if (selftest) {
  // A copy whose first five error messages are replaced by a plausible but wrong text.
  let changed = 0;
  for (const c of cases) {
    const message = c.err === null ? null : JSON.parse(c.err);
    if (changed < 5 && message !== null && message !== 'Unexpected end of JSON input') {
      c.err = JSON.stringify('Unexpected end of JSON input');
      changed++;
    }
  }
  fs.writeFileSync(MUTATED, JSON.stringify(cases));
}
const file = selftest ? MUTATED : CASES;

const run = spawnSync(
  'cargo',
  ['run', '--quiet', '--manifest-path', '../nr-auth/Cargo.toml', '--example', 'b1_json_probe', '--', file],
  {encoding: 'utf8', maxBuffer: 1 << 28},
);
if (run.status !== 0) {
  console.log(`FAIL probe exited ${run.status}\n${(run.stderr || '').slice(-3000)}`);
  process.exit(1);
}
const rows = run.stdout.split('\n').filter((x) => x.trim()).map((x) => JSON.parse(x));

function equal(a, b) {
  if (typeof a === 'number' && typeof b === 'number') return a === b;
  if (a === null || b === null || typeof a !== 'object' || typeof b !== 'object') return a === b;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const ka = Object.keys(a);
  const kb = Object.keys(b);
  return ka.length === kb.length && ka.every((k) => equal(a[k], b[k]));
}

const bad = [];
const known = {nonfinite: 0, surrogate: 0, beyond53: 0, skipped: 0};
cases.forEach((c, i) => {
  const r = rows[i];
  if (!r || r.skip) {
    if (r && r.skip) known.skipped++;
    return;
  }
  const expectedError = c.err === null ? null : JSON.parse(c.err);
  if (expectedError !== null) {
    const got = r.err === null ? 'parsed as ' + r.val : JSON.parse(r.err);
    if (r.err === null || got !== expectedError) bad.push([i, c.text, expectedError, got]);
    return;
  }
  if (r.err !== null) {
    bad.push([i, c.text, 'parses', JSON.parse(r.err)]);
    return;
  }
  if (r.nonfinite) {
    known.nonfinite++;
    return;
  }
  if (r.sur) {
    known.surrogate++;
    return;
  }
  const v = JSON.parse(r.val);
  const expectedValue = c.val === null ? null : JSON.parse(c.val);
  if (Number.isInteger(expectedValue) && Math.abs(expectedValue) >= 2 ** 53) known.beyond53++;
  if (!equal(v, expectedValue)) bad.push([i, c.text, expectedValue, v]);
});

const n = cases.length;
console.log(
  `known differences: non-finite numbers ${known.nonfinite}, lone surrogates ${known.surrogate}, ` +
    `integers beyond 2^53 kept exact ${known.beyond53}`,
);
if (bad.length || rows.length !== n || known.skipped) {
  console.log(
    `FAIL mismatches ${bad.length}/${n} (probe rows ${rows.length}, skipped ${known.skipped})`,
  );
  for (const [i, text, expected, got] of bad.slice(0, 30)) {
    console.log(
      `  #${i} ${JSON.stringify(text)}\n      expected ${JSON.stringify(expected)}\n      got      ${JSON.stringify(got)}`,
    );
  }
  process.exit(1);
}
if (selftest) {
  console.log('FAIL selftest: the mutated expectations were not detected');
  process.exit(1);
}
console.log(`PASS ${n}/${n}`);
