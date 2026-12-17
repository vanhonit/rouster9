import * as f3 from "./f3-shared.mjs";
export * from "./f3-shared.mjs";
export const F4 = globalThis.__F4 = globalThis.__F4 || { scenario:null };
export function resetF4(scenario) { F4.scenario=scenario; f3.resetF3(scenario); }
export const authRow=(fn,args)=>f3.trace({ev:"auth",fn,args:f3.enc(args)});
export const plain=(row)=>f3.trace(row);
export const settings=()=>F4.scenario.settings || {};
export const accounts=(provider)=>F4.scenario.accounts || [];
export const model=(name)=>F4.scenario.models?.[name] || null;
export const refresh=(fn,args)=>f3.trace({ev:"refresh",fn,args:f3.enc(args)});
export const chatCore=(args)=>f3.trace({ev:"chatCore",args:{modelInfo:f3.enc(args.modelInfo),connectionId:f3.enc(args.connectionId),endpoint:f3.enc(args.clientRawRequest?.endpoint),stream:f3.enc(args.body?.stream)}});
