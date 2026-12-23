#!/usr/bin/env node
import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";
const repo=resolve(new URL("../..",import.meta.url).pathname), dir=join(repo,"rust/testkit/f3-scenarios"), run=join(process.env.HERMES_SCRATCH_DIR||"/tmp","f3-run"); mkdirSync(run,{recursive:true});
// smoke-stream-real (F7b(c), unstubbed stream) is excluded from the strict byte-exact
// loop: the real streamHandler.js/stream.js chain on Node and the real LiveStream pump on
// Rust interleave sink writes, tap activity and timers differently (WHATWG vs tokio), so
// the plain row-by-row compare is not the right oracle there. The Rust probe
// (f3_chat_probe.rs run_unstubbed_arm) ports the unstubbed rows, and the composition is
// gated by rust/testkit/f7b-composition-diff.mjs (ordered lanes + causal prerequisites,
// pinned to the scenario's 62 rows). Keeping it out of files() leaves this runner's
// rust-diff loop and --selftest at 11/11; exercise the F7b(c) gate directly.
const UNSTUBBED="smoke-stream-real.json";
const files=()=>readdirSync(dir).filter(x=>x.endsWith(".json")&&x!==UNSTUBBED).sort();
const node=(input,out)=>spawnSync("bash",[join(repo,"rust/testkit/heavy.sh"),"--","node","--import","./rust/testkit/f3-loader-register.mjs","--import","./rust/testkit/crypto-global-register.mjs","rust/testkit/f3-node-probe.mjs",input,out],{cwd:repo,encoding:"utf8"});
const rust=(input,out)=>spawnSync("bash",[join(repo,"rust/testkit/heavy.sh"),"--","cargo","run","--quiet","--manifest-path","rust/nr-chat-core/Cargo.toml","--example","f3_chat_probe","--",input,out],{cwd:repo,encoding:"utf8"});
const rows=p=>readFileSync(p,"utf8").trim().split("\n");
function main(){// F7b(c): node-only determinism gate for the unstubbed-stream scenario (run twice, byte compare).
if(process.argv.includes("--unstubbed-selftest")){const a=join(run,"u-a.jsonl"),b=join(run,"u-b.jsonl");node(join(dir,UNSTUBBED),a);node(join(dir,UNSTUBBED),b);if(readFileSync(a,"utf8")!==readFileSync(b,"utf8"))throw Error(`non-deterministic ${UNSTUBBED}`);console.log(`SELFTEST PASS ${UNSTUBBED.replace(".json","")} (unstubbed stream, node-only, run-twice byte-identical)`);return;}
const self=process.argv.includes("--selftest"), list=files(); if(self){for(const f of list){const a=join(run,"a.jsonl"),b=join(run,"b.jsonl"); node(join(dir,f),a);node(join(dir,f),b);if(readFileSync(a,"utf8")!==readFileSync(b,"utf8"))throw Error(`non-deterministic ${f}`);// mutation detection: corrupt one row (valid JSONL) and require the comparator to flag it
const g=rows(a),m=[...g];m[0]=m[0].replace('"ev":"','"ev":"mutated-').replace('"ok":true','"ok":false');if(m[0]===g[0])throw Error(`no byte to mutate ${f}`);const mut=join(run,"mutated.jsonl");writeFileSync(mut,m.join("\n")+"\n");if(!(rows(mut).findIndex((x,i)=>x!==g[i])>=0||rows(mut).length!==g.length))throw Error(`mutation not detected ${f}`);// RED-baseline gate: the NOT_PORTED stub must exit nonzero and must not match Node
const r=join(run,"r.jsonl");const res=rust(join(dir,f),r);if(res.status===0)throw Error(`rust probe exited 0 while stubbed ${f}`);const rr=rows(r);if(!rr.length||rr.length!==1)throw Error(`rust probe output invalid ${f}`);if(!(g.findIndex((x,i)=>x!==rr[i])>=0||g.length!==rr.length))throw Error(`rust stub unexpectedly matches Node ${f}`);}console.log("SELFTEST PASS");return;}let pass=0;for(const f of list){const s=JSON.parse(readFileSync(join(dir,f),"utf8")),a=join(run,`${s.name}.node`),b=join(run,`${s.name}.rust`);node(join(dir,f),a);rmSync(b,{force:true});rust(join(dir,f),b);if(!existsSync(b))throw Error(`the Rust probe wrote nothing for ${f}: does it build?`);const nr=rows(a),rr=rows(b),k=nr.findIndex((x,i)=>x!==rr[i]);if(k<0&&nr.length===rr.length){pass++;console.log(`PASS ${s.name} (${nr.length} rows)`);}else{console.log(`RED ${s.name} row ${(k<0?Math.min(nr.length,rr.length):k)+1}: Node: ${nr[k]||"<missing>"} | Rust: ${rr[k]||"<missing>"}`);}}console.log(`F3 SCENARIOS ${pass}/${list.length} PASS`);if(pass===list.length){console.log("F3 PASS");}else{console.log("F3 RED baseline");process.exitCode=1;}}main();
