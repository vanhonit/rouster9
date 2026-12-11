// Writes the V8 JSON.parse ground truth the Rust parser is compared against:
// /Users/honnguyen/.hermes/cache/scratch/b1-json/cases.json, one array of
//   { text, err: <JSON.stringify of the SyntaxError message, or null>, val: <JSON.stringify(value) or null> }
// `err` and `val` are the STRINGS JSON.stringify prints (a message can hold a lone surrogate
// code unit, `Unexpected token '\ud83d'`), so the file never carries a raw lone-surrogate
// escape, which serde_json refuses. Deterministic: the same node version writes a byte-identical
// file.
import fs from 'node:fs';
import crypto from 'node:crypto';

const out = '/Users/honnguyen/.hermes/cache/scratch/b1-json/cases.json';
fs.mkdirSync('/Users/honnguyen/.hermes/cache/scratch/b1-json', {recursive: true});
const cases = [];
let skippedLoneSurrogates = 0;
// A text that itself holds a lone surrogate code unit cannot reach the Rust parser: a request
// body is bytes, and no UTF-8 decoding produces one. Such texts are counted, not written.
function hasLoneSurrogate(s) {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const next = s.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) i++;
      else return true;
    } else if (c >= 0xdc00 && c <= 0xdfff) return true;
  }
  return false;
}
function add(text) {
  if (hasLoneSurrogate(text)) { skippedLoneSurrogates++; return; }
  let err = null;
  let val = null;
  try { val = JSON.stringify(JSON.parse(text)); } catch (e) { err = JSON.stringify(e.message); }
  cases.push({text, err, val});
}

const hand = [
  '', ' ', '\t', '\n', '\r', 'null', 'true', 'false', '0', '-0', '1', '-1', '1.5', '1e2', '1e-2', '1e+2', '1e400', '-1e400',
  '9007199254740993', '-9007199254740993', '123456789012345678901234567890', '[]', '{}', '[null]', '{"a":1}', '{"a":1,"a":2}',
  '{"__proto__":1}', '""', '"x"', '"\\ud800"', '"\\udfff"', '"\\ud800\\udc00"', '"\\u0000"', '"\\uffff"', '"\\"', '"\\/"',
  '[', '[1', '[1,', '[1 2', '[1,2', '[1,2}', '[,]', '[a]', '[01]', '[1.]', '[1e]', '[1e+]', '["x\n"]', '["x\\q"]', '["x\\u12"]',
  '{', '{"a"', '{"a":', '{"a":1', '{"a":1,', '{"a":1 "b":2}', '{"a":1]', '{a:1}', '{"a":1,}', '{"a":1,"b":2}', '{"a"::1}', '{"a" 1}',
  'nullx', 'true false', 'undefined', 'NaN', 'Infinity', '-Infinity', 'undefinedx', '[undefined]', ' undefined ', '-', '+1', '01',
  '1.', '1e', '1e+', '"x', '"x"x', '"x" 0', '\u00a0null', '\ufeffnull', '\u2028null', '\u0085null', '[\u00a0]', '[\ufeff]', '[\u2028]',
  '"', '{\n"a":1,\n"b":}', '[\n1,\n2,\n]', '{"a": "b", "c": [1,2,3]}', '\ud83d', '\u{1f600}', '"\\uD83D\\uDE00"', '"\\uD800x"', '{"a"\n:1}',
  '{"a":1\n "b":2}', '[12345678901234567890,trunull,12345678901234567890]', '[12345678901234567890,tru]', '[12345678901234567890,tru',
  'abcdefghi0123456789xabcdefgh', '[[[[[[[[[[,]]]]]]]]]]', '{"a":{"b":{"c":[1,2,{]}}}}', '[\n"x"}', '[\r\n}', '[\n\n,]', '["😀",]',
  '[😀]', '[\n😀,]', '[ "😀" , x ]', '[é]', '[\té]', '"é', '"😀', '"\\', '"\\u', '"\\u12', '"\\u12G4"', '"\\q"', '"a\nb"', '"a\rb"',
  '"a\tb"', '"a\u0001b"', '"\x7f"', '"\u2028"', '"\u0085"', '[\v]', '[\f]', '[\u0000]', '-x', '1.e', '-.', '[1e', '00', '0x1', '1.5.5',
  '-0.0e-0', '[1e+]', '[-]', '[-,]', '[1}]', '[1,', '{"a",}', "{'a':1}", '{:1}', '{,"a":1}', '[{"a"}]', '[{"a":1}]',
  // line counting: LF, CRLF, a lone CR
  '[\r}', '[\r\r}', '{"a":\r1}', '[\r\n\r', '"a\rb"', '[\n\r\n]', '{\r}', 'a\r\nb', '[1]\r', '[1,\r]', '[\r', '[\r"x"\r]', '[\n\r]}',
  '[\r\r\n\r"x]', '[\n\n\n\n,]', '{"a":\r\r\r1 "b":2}', '[\n"é"\n"x]\n', '[\n"😀"\n]\n,\n',
];
for (const x of hand) add(x);

const doc = '{"alpha":[1,true,null,{"x":"hello"}],"beta":-12.50}';
for (let i = 0; i < doc.length; i++) add(doc.slice(0, i) + doc.slice(i + 1));
const short = '{"a":[1,2]}';
for (let i = 0; i < short.length; i++) for (const c of '{}[]:,"0a\n') add(short.slice(0, i) + c + short.slice(i + 1));
for (let i = 0; i <= doc.length; i++) add(doc.slice(0, i));
const wide = '{"é":"😀",\n"x":[1,2,{"y":null}]}';
for (let i = 0; i < wide.length; i++) {
  add(wide.slice(0, i) + wide.slice(i + 1));
  add(wide.slice(0, i) + '\n' + wide.slice(i + 1));
}
let seed = 0x9e3779b9;
const toks = ['{', '[', ']', '}', ':', ',', '"', 'a', '1', '.', '-', 'e', 'null', 'true', 'false', '\n', '\t', ' ', '\r', 'é', '😀', '\\', 'u', '0'];
for (let n = 0; n < 6000; n++) {
  let s = '';
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  const count = 1 + (seed % 14);
  for (let i = 0; i < count; i++) {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    s += toks[seed % toks.length];
  }
  add(s);
}
const data = JSON.stringify(cases);
fs.writeFileSync(out, data + '\n');
console.log(`WROTE ${cases.length} ${crypto.createHash('sha256').update(data + '\n').digest('hex')} (lone-surrogate texts not written: ${skippedLoneSurrogates})`);
