import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import path from "node:path";
const input = JSON.parse(readFileSync(process.argv[2], "utf8"));
const rows = [];
let now = 0;
let nextId = 1;
const timers = new Map();
const emit = (ev, fields = {}) => rows.push({ ev, ...fields });
const original={setTimeout,clearTimeout,DateNow:Date.now,log:console.log}; Date.now=()=>now;
globalThis.setTimeout=(fn,delay=0)=>{const id=nextId++,ms=Math.max(0,Math.trunc(Number(delay)||0));timers.set(id,{fn,due:now+ms,id});emit("timer-arm",{id,ms});return id};
globalThis.clearTimeout=id=>{if(timers.delete(id))emit("timer-clear",{id})};
const drain = async () => {
  for (let i = 0; i < 30; i++) await Promise.resolve();
};
const advance = async (ms) => {
  const end = now + ms;
  for (;;) {
    const timer = [...timers.values()]
      .filter((candidate) => candidate.due <= end)
      .sort((a, b) => a.due - b.due || a.id - b.id)[0];
    if (!timer) break;
    timers.delete(timer.id);
    now = timer.due;
    emit("timer-fire", { id: timer.id });
    timer.fn();
    await drain();
  }
  now = end;
  await drain();
};
// Compare the actual debug tag/message; the console's wall-clock prefix is presentation only.
console.log = (...args) => {
  const match = args.join(" ").match(/\[DBG:([^\]]+)\] (.*)/s);
  if (match) emit("debug", { tag: match[1], message: match[2] });
};
process.env.NODE_ENV = "development";
const provider=input.provider||"probe",model=input.model||"model",reqTag="f6",log={line:(...args)=>emit("log-line",{args}),errorLine:(...args)=>emit("log-error",{args})};
const controller=await import(pathToFileURL(path.resolve("open-sse/utils/streamHandler.js")));
const ctrl=controller.createStreamController({provider,model,reqTag,log,onDisconnect:x=>emit("disconnect",x),onError:e=>emit("error-callback",{name:e?.name,message:e?.message}),onFinish:()=>emit("finish",{}),onActivity:()=>emit("activity",{})});
ctrl.signal.addEventListener("abort",()=>emit("signal-abort",{at:now})); let failed;
try { for(const op of input.ops||[]){
 if(op.op==="disconnect")ctrl.handleDisconnect(op.reason); else if(op.op==="complete")ctrl.handleComplete(); else if(op.op==="error")ctrl.handleError(Object.assign(new Error(op.message||"failure"),{name:op.name||"Error",stack:op.stack})); else if(op.op==="abort")ctrl.abort(); else if(op.op==="advance")await advance(op.ms);
 else if(op.op==="pipe"){
 let upstream, upstreamClosed=false, upstreamCancelled=false; const body=new ReadableStream({start(c){upstream=c},cancel(r){upstreamCancelled=true;emit("upstream-cancel",{reason:r??null})}}); const abortUpstream=()=>{if(upstreamClosed||upstreamCancelled)return;upstreamClosed=true;try{upstream.error(new DOMException("The operation was aborted.","AbortError"))}catch{}}; if(ctrl.signal.aborted)abortUpstream();else ctrl.signal.addEventListener("abort",abortUpstream,{once:true});
 const closeUpstream=()=>{if(upstreamClosed||upstreamCancelled)return;upstreamClosed=true;try{upstream.close()}catch{}};
 const transform=new TransformStream({transform(chunk,c){if(!op.silentTransform)c.enqueue(chunk)}}); const response=new Response(body);
 const result=controller.pipeWithDisconnect(response,transform,ctrl,op.terminal?(msg=>{emit("terminal",{msg});return new TextEncoder().encode("terminal")}):null,op.timeout??50);
 emit("pipe-ready"); const reader=result.getReader(); let reading=true;
 const consume=(async()=>{try{for(;;){const x=await reader.read();if(x.done){emit("output-close");break}emit("output",{bytes:Array.from(x.value)})}}catch(e){emit("output-error",{name:e?.name,message:e?.message})}finally{reading=false}})();
 for(const event of op.events||[]){await advance(event.at||0); if(event.op==="push"&&!upstreamClosed&&!upstreamCancelled)upstream.enqueue(typeof event.chunk==="string"?new TextEncoder().encode(event.chunk):Uint8Array.from(event.chunk));else if(event.op==="error"&&!upstreamClosed&&!upstreamCancelled){upstreamClosed=true;upstream.error(Object.assign(new Error(event.message||"upstream failure"),{name:event.name||"Error",code:event.code}))}else if(event.op==="eof")closeUpstream(); await drain()}
 if(op.read===false){if(op.cancel){await reader.cancel(op.cancel);emit("reader-cancel",{reason:op.cancel})}} else {await drain(); if(op.waitMs)await advance(op.waitMs); await consume}
 }
 }} catch(e){failed=e;emit("probe-error",{name:e?.name,message:e?.message})}
await drain();
emit("snapshot", { connected: ctrl.isConnected(), aborted: ctrl.signal.aborted, startTime: ctrl.startTime });
writeFileSync(process.argv[3],rows.map(x=>JSON.stringify(x)).join("\n")+"\n");globalThis.setTimeout=original.setTimeout;globalThis.clearTimeout=original.clearTimeout;Date.now=original.DateNow;console.log=original.log;
if(failed)process.exitCode=1;
