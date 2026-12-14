// Registers the crypto-random loader hook. Use as a Node preload:
//   node --import /Users/honnguyen/Workspace/9router/rust/testkit/crypto-random-register.mjs app.mjs
// or as a rust-anything argument: --node-arg=--import=/Users/honnguyen/Workspace/9router/rust/testkit/crypto-random-register.mjs
import { register } from "node:module";

register("./crypto-random-loader.mjs", import.meta.url);
