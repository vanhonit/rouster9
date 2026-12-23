import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../..");
const require = createRequire(path.join(repo, "package.json"));
const SHARED = pathToFileURL(path.join(repo, "rust/testkit/f3-shared.mjs")).href;
const srcUrl = (rel) => pathToFileURL(path.join(repo, "src", rel)).href;
const withJs = (s) => path.extname(s) ? s : `${s}.js`;
const p = (rel) => path.normalize(path.join(repo, rel));
const swaps = {
  // usageDb fake (F7c 2a, pending-handle contract): the creation row keeps the legacy
  // {ev:"usage",fn:"trackPendingRequest",args} shape (rust/nr-chat-core recorders.rs
  // track_pending mirrors it verbatim). started=true additionally returns a handle whose
  // finish/touch record {ev:"usage",fn:"pendingFinish",id,failed} / {ev:"usage",fn:"pendingTouch",id};
  // id="pending#N" where N is the process-local first-appearance counter of started=true calls.
  // Legacy calls (started!==true) record as before and return undefined.
  "src/lib/usageDb.js": `import { usage, enc, trace } from ${JSON.stringify(SHARED)}; export const appendRequestLog=usage.appendRequestLog; export const saveRequestDetail=usage.saveRequestDetail; export const saveRequestUsage=usage.saveRequestUsage; export const saveUsageStats=usage.saveUsageStats; let pendingSeq=0; export function trackPendingRequest(...a){ const started=a[3]; trace({ev:"usage",fn:"trackPendingRequest",args:enc(a)}); if(started!==true)return undefined; pendingSeq+=1; const id="pending#"+pendingSeq; return { finish(failed){ trace({ev:"usage",fn:"pendingFinish",id:id,failed:failed===undefined?false:failed}); }, touch(){ trace({ev:"usage",fn:"pendingTouch",id:id}); } }; }`,
  "open-sse/utils/requestLogger.js": `import { recorderLogger } from ${JSON.stringify(SHARED)}; export async function createRequestLogger(){ return recorderLogger(); }`,
  "open-sse/utils/streamHandler.js": `import { trace } from ${JSON.stringify(SHARED)}; export function createStreamController({onDisconnect,onError,onFinish,onActivity}={}){const c=new AbortController(); let done=false; const row=(op,data)=>trace({ev:"sink",op,data:data===undefined?undefined:(typeof data==="string"?data:Array.from(data))}); return {signal:c.signal,startTime:Date.now(),isConnected:()=>!done,handleDisconnect:(r)=>{if(done)return;done=true;row("disconnect",r);onFinish?.();onDisconnect?.(r)},handleComplete:()=>{if(done)return;done=true;row("close");onFinish?.()},handleError:(e)=>{if(done)return;done=true;row("error",e?.message||String(e));onFinish?.();onError?.(e)},abort:()=>{row("abort");c.abort()},onActivity}} export function pipeWithDisconnect(...a){return a[0].body} export function createDisconnectAwareStream(...a){return a[0]}`,
  "open-sse/services/tokenRefresh.js": `import { F3, trace } from ${JSON.stringify(SHARED)}; export async function refreshWithRetry(fn){const step=(F3.scenario.refreshSteps||[]).shift(); trace({ev:"refresh",step:step||null}); if(!step)return null; if(step.throw)throw Object.assign(new Error(step.message||"refresh failed"),{name:step.name||"Error"}); return step.credentials||null;} export const getRefreshLeadMs=()=>300000; export const isUnrecoverableRefreshError=()=>false; export const parseVertexSaJson=()=>null; export const refreshAccessToken=async()=>null; export const refreshKimiToken=async()=>null; export const refreshKiroToken=async()=>null; export const refreshGoogleToken=async()=>null; export const refreshCodexToken=async()=>null; export const refreshClaudeOAuthToken=async()=>null; export const refreshIflowToken=async()=>null; export const refreshGitHubToken=async()=>null; export const refreshCopilotToken=async()=>null; export const refreshCodebuddyToken=async()=>null; export const refreshCodebuddyIntlToken=async()=>null; export const refreshTraeToken=async()=>null; export const refreshZedToken=async()=>null; export const refreshWindsurfToken=async()=>null; export const refreshMiniMaxCodeToken=async()=>null; export const refreshNousToken=async()=>null; export const classifyOAuthRefreshError=()=>null; export const refreshTokenByProvider=async()=>null; export const getAccessToken=async()=>null; export const formatProviderCredentials=(p,c)=>c; export const getAllAccessTokens=async()=>[]; export const refreshVertexToken=async()=>null;`,
  "open-sse/rtk/headroom.js": `import { trace } from ${JSON.stringify(SHARED)}; export async function compressWithHeadroom(body,o={}){if(o.enabled)trace({ev:"saver",name:"headroom"}); if(o.diagnostics)o.diagnostics.reason="disabled"; return null;} export const formatHeadroomLog=()=>null; export const formatHeadroomSizeLog=()=>null; export const isHeadroomPhantomSavings=()=>false;`,
  "open-sse/rtk/pxpipe.js": `import { trace } from ${JSON.stringify(SHARED)}; export async function compressWithPxpipe(body,o={}){if(o.enabled)trace({ev:"saver",name:"pxpipe"}); return {body,summary:null};}`,
  "open-sse/translator/concerns/prefetch.js": "export async function prefetchRemoteImages(){return 0;}",
  "open-sse/utils/debugLog.js": `import { trace } from ${JSON.stringify(SHARED)}; export function dbg(tag,msg){trace({ev:"dbg",tag,msg});} export const isDebugEnabled=true;`,
  "open-sse/utils/bypassHandler.js": `import { F3 } from ${JSON.stringify(SHARED)}; export function handleBypassRequest(){return F3.scenario.bypass||null;}`,
  "open-sse/executors/index.js": `import { F3, trace, responseFromStep } from ${JSON.stringify(SHARED)}; class Scripted { constructor(p){this.provider=p;this.noAuth=Boolean(F3.scenario.call?.noAuth)} async execute(a){const s=F3.scenario.upstream.shift(); if(!s)throw new Error("f3: no scripted upstream step left"); trace({ev:"exec",provider:this.provider,model:a.model,stream:a.stream,credentials:{accessToken:"<placeholder>",refreshToken:"<placeholder>"},url:s.url||"https://offline.invalid/"+this.provider,headers:Object.entries(s.headers||{}),transformedBody:a.body,proxyOptions:a.proxyOptions,providerOverrides:a.providerOverrides}); if(s.throw)throw Object.assign(new Error(s.message||"executor failed"),{name:s.name||"Error"}); return {response:responseFromStep(s),url:s.url||"https://offline.invalid/"+this.provider,headers:s.headers||{},transformedBody:a.body,responseFormat:s.responseFormat};} async refreshCredentials(){return F3.scenario.refreshCredentials||null;} parseError(){return null;} } export function getExecutor(p){return new Scripted(p)} export function hasSpecializedExecutor(){return false}`,
};
// F7b(c) `--unstubbed-stream` / scenario.unstubbedStream. The streamHandler swap is dual-mode and
// branches on globalThis.__F3_UNSTUBBED_STREAM at RUN time (main realm — module hooks run in a
// separate loader thread, so a global set by the probe is invisible inside load(); the probe sets
// it before importing chatCore). Stubbed mode keeps the old fake verbatim; unstubbed mode runs the
// REAL createStreamController/pipeWithDisconnect/createDisconnectAwareStream (via the ?f4real
// pass-through) and only re-emits the fake's {ev:"sink",...} vocabulary around the real callbacks
// so the Rust probe can mirror rows 1:1: activity/finish are new ops (the real code signals them
// via callbacks), close/disconnect/error/abort keep the fake's op names and data encoding. The
// real pipe calls handleComplete/handleError/handleDisconnect on the object chatCore handed it
// (this module's wrapper) and reads onActivity off it directly, so the wrappers below fire where
// the fake's rows fired, plus the real chain's own rows (dbg/timer/usage from unswapped stream.js
// and the debugLog/usageDb fakes). Importing the real module emits no trace rows, so stubbed-mode
// output is unchanged.
swaps["open-sse/utils/streamHandler.js"] = `import { trace } from ${JSON.stringify(SHARED)};
import * as real from "./streamHandler.js?f4real";
const unstub=()=>globalThis.__F3_UNSTUBBED_STREAM===true;
const row=(op,data)=>trace({ev:"sink",op,data:data===undefined?undefined:(typeof data==="string"?data:Array.from(data))});
export function createStreamController(o={}){
  if(!unstub()){ const {onDisconnect,onError,onFinish,onActivity}=o; const c=new AbortController(); let done=false; return {signal:c.signal,startTime:Date.now(),isConnected:()=>!done,handleDisconnect:(r)=>{if(done)return;done=true;row("disconnect",r);onFinish?.();onDisconnect?.(r)},handleComplete:()=>{if(done)return;done=true;row("close");onFinish?.()},handleError:(e)=>{if(done)return;done=true;row("error",e?.message||String(e));onFinish?.();onError?.(e)},abort:()=>{row("abort");c.abort()},onActivity}; }
  const c=real.createStreamController({...o,
    onActivity:o.onActivity?(...a)=>{row("activity");return o.onActivity(...a);}:o.onActivity,
    onFinish:o.onFinish?(...a)=>{row("finish");return o.onFinish(...a);}:o.onFinish});
  return Object.assign({},c,{
    handleComplete:(...a)=>{row("close");return c.handleComplete(...a);},
    handleDisconnect:(...a)=>{row("disconnect",a[0]);return c.handleDisconnect(...a);},
    handleError:(...a)=>{row("error",a[0]?.message||String(a[0]));return c.handleError(...a);},
    abort:(...a)=>{row("abort");return c.abort(...a);}});
}
export function pipeWithDisconnect(...a){return unstub()?real.pipeWithDisconnect(...a):a[0].body}
export function createDisconnectAwareStream(...a){return unstub()?real.createDisconnectAwareStream(...a):a[0]}
`;
const SWAPS = new Map(Object.entries(swaps).map(([rel, source]) => [p(rel), source]));
export async function resolve(specifier, context, nextResolve) {
  if (specifier.startsWith("@/")) return nextResolve(srcUrl(withJs(specifier.slice(2))), context);
  if (/^\.\.?\//.test(specifier) && !path.extname(specifier)) { try{return await nextResolve(withJs(specifier),context)}catch{return nextResolve(specifier,context)} }
  return nextResolve(specifier, context);
}
export async function load(url, context, nextLoad) {
  // A `?f4real` URL is the pass-through to the real file (each swap of the same path re-exports
  // the real module's names through it; the F3 unstubbed-stream swap below issues one too).
  if (url.includes("?f4real")) return nextLoad(url,context);
  let file; try { file=path.normalize(fileURLToPath(url)); } catch { return nextLoad(url,context); }
  const source=SWAPS.get(file); return source===undefined?nextLoad(url,context):{format:"module",source,shortCircuit:true};
}
