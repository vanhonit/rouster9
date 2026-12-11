import { writeFileSync } from 'node:fs';
import path from 'node:path';

const edge = [
  [], [''], ['.'], ['..'], ['C:'], ['C:\\'], ['c:/x'],
  ['\\\\server\\share'], ['//server/share'],
  ['///x'],
  ['\\\\.\\PHYSICALDRIVE0'], ['\\\\?\\C:\\x'], ['COM1:'], ['NUL:x'],
  ['a:b'], ['x\\..\\..\\y'], ['a\\'], ['a/'], ['a//b'], ['a\\\\b'],
  ['éé'], ['日本'], ['😀'], ['a', 'b'], ['C:', '\\', 'x'],
  ['//server', 'share'], ['\\\\server', 'share'], ['.', '..', 'x'],
];
const tokens = ['a', 'b', '.', '..', '/', '\\', 'C:', ':', 'COM1', 'é', '日'];
let seed = 0x9e3779b9;
function random() {
  seed = (seed * 1664525 + 1013904223) >>> 0;
  return seed / 0x100000000;
}
const cases = [...edge];
while (cases.length < 3200) {
  const count = 1 + Math.floor(random() * 4);
  cases.push(Array.from({ length: count }, () => tokens[Math.floor(random() * tokens.length)]));
}
const output = cases.map((parts) => ({
  parts,
  join: path.win32.join(...parts),
  normalize_of_first: path.win32.normalize(parts[0] ?? ''),
}));
writeFileSync(new URL('./win32_join.json', import.meta.url), `${JSON.stringify(output)}\n`);
console.log(`wrote ${output.length} cases`);
