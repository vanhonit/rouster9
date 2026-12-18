#!/usr/bin/env node
import { mkdtempSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { spawnSync } from 'node:child_process';
const repo = resolve(new URL('../..', import.meta.url).pathname);
const scenarios = join(repo, 'rust/testkit/f6-scenarios');
const scratch = process.env.HERMES_SCRATCH_DIR;
if (!scratch) throw Error('HERMES_SCRATCH_DIR is required');
const dir = mkdtempSync(join(scratch, 'f6-run-'));
const cases = readdirSync(scenarios).filter(f => f.endsWith('.json')).sort();
if (cases.length !== 8) throw Error(`Expected eight scenarios, got ${cases.length}`);
function execute(side, input, out, example) {
  const cmd = side === 'node'
    ? ['node', 'rust/testkit/f6-node-probe.mjs', input, out]
    : ['cargo', 'run', '--quiet', '--manifest-path', 'rust/nr-chat-core/Cargo.toml', '--example', example, '--', input, out];
  const r = spawnSync('bash', [join(repo, 'rust/testkit/heavy.sh'), '--', ...cmd], {cwd: repo, encoding: 'utf8', timeout: 120000});
  if (r.error || r.status !== 0) throw Error(`${side} failed (${r.status}): ${r.error || r.stderr || r.stdout}`);
  const text = readFileSync(out, 'utf8');
  if (!text.trim()) throw Error(`${side} empty trace`);
  const rows = text.trim().split('\n').map(JSON.parse);
  if (rows.at(-1)?.ev !== 'snapshot' || rows.some(r => r.ev === 'probe-error')) throw Error(`${side} incomplete trace`);
  return rows;
}
// Only V8-generated stack frames for the watchdog's internally created Error are
// runtime-specific. Preserve the error message, logger arguments and duration.
function canonical(rows) {
  return rows.map(row => {
    let copy = row;
    if (row.ev === 'log-error' && row.args[2].startsWith('ERROR: stream stall timeout\n    Error: stream stall timeout\n    at Object.fn (')) {
      copy = {...row, args: [...row.args]};
      copy.args[2] = row.args[2].replace(/\n    Error: stream stall timeout(?:\n    at [^\n]*)*?(?= · [^\n]+ · \d+ms$)/, '');
    }
    return JSON.stringify(copy);
  }).join('\n');
}
let pass = 0;
for (const file of cases) {
  const input = join(scenarios, file);
  const example = file.startsWith('pipe-') ? 'f6_pipe_probe' : 'f6_controller_probe';
  const a = execute('node', input, join(dir, file + '.node'), example);
  const b = execute('rust', input, join(dir, file + '.rust'), example);
  if (canonical(a) !== canonical(b)) {
    console.error(`RED ${file}\nNode ${canonical(a)}\nRust ${canonical(b)}`);
    continue;
  }
  if (process.argv.includes('--selftest')) {
    const repeat = execute('node', input, join(dir, file + '.repeat'), example);
    if (canonical(a) !== canonical(repeat)) throw Error(`nondeterministic ${file}`);
    const changed = JSON.parse(readFileSync(input, 'utf8'));
    changed.provider = 'mutation-provider';
    if (file === 'direct-normal.json' || file === 'direct-abort.json') changed.ops = [{op:'disconnect', reason:'mutation'}, {op:'advance', ms:500}];
    if (file.startsWith('pipe-') && !file.includes('stall') && !file.includes('cancel')) changed.ops[0].timeout += 1;
    const m = join(dir, file + '.mutated.json');
    writeFileSync(m, JSON.stringify(changed));
    const c = execute('node', m, join(dir, file + '.mutated'), example);
    if (canonical(a) === canonical(c)) throw Error(`mutation undetected ${file}`);
  }
  pass++;
  console.log(`PASS ${file} (${a.length} rows)`);
}
console.log(`F6 SCENARIOS ${pass}/${cases.length} PASS (generated stall stack boundary)`);
if (pass !== cases.length) process.exitCode = 1;
else console.log(process.argv.includes('--selftest') ? 'F6 SELFTEST PASS' : 'F6 PASS');
