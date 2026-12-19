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
const SWAPS = new Map(Object.entries(swaps).map(([rel, source]) => [p(rel), source]));
export async function resolve(specifier, context, nextResolve) {
  if (specifier.startsWith("@/")) return nextResolve(srcUrl(withJs(specifier.slice(2))), context);
  if (/^\.\.?\//.test(specifier) && !path.extname(specifier)) { try{return await nextResolve(withJs(specifier),context)}catch{return nextResolve(specifier,context)} }
  return nextResolve(specifier, context);
}
export async function load(url, context, nextLoad) {
  // A `?f4real` URL is the F4 oracle's pass-through to the real file (its own swap of the same
  // path re-exports the real module's names); F3 never issues one.
  if (url.includes("?f4real")) return nextLoad(url,context);
  let file; try { file=path.normalize(fileURLToPath(url)); } catch { return nextLoad(url,context); }
  const source=SWAPS.get(file); return source===undefined?nextLoad(url,context):{format:"module",source,shortCircuit:true};
}
