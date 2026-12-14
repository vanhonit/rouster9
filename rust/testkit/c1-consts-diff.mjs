import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
import { ROLE, GEMINI_ROLE } from "../../open-sse/translator/schema/roles.js";
import {
  OPENAI_BLOCK, CLAUDE_BLOCK, COMMANDCODE_BLOCK, RESPONSES_ITEM,
  VALID_OPENAI_CONTENT_TYPES, VALID_OPENAI_MESSAGE_TYPES,
} from "../../open-sse/translator/schema/blocks.js";
import {
  OPENAI_FINISH, CLAUDE_STOP, GEMINI_FINISH, RESPONSES_STATUS,
  RESPONSES_INCOMPLETE_REASON,
} from "../../open-sse/translator/schema/finishReasons.js";
import {
  CLAUDE_EVENT, CLAUDE_DELTA, RESPONSES_EVENT, RESPONSES_EVENT_PREFIX,
} from "../../open-sse/translator/schema/streamEvents.js";
import { MODEL_FALLBACK, DEFAULT_IMAGE_MIME } from "../../open-sse/translator/schema/defaults.js";
import { FORMATS } from "../../open-sse/translator/formats.js";
import {
  DEFAULT_THINKING_CLAUDE_SIGNATURE, DEFAULT_THINKING_AG_SIGNATURE,
  DEFAULT_THINKING_VERTEX_SIGNATURE, DEFAULT_THINKING_GEMINI_CLI_SIGNATURE,
} from "../../open-sse/config/defaultThinkingSignature.js";
import { DEFAULT_MAX_TOKENS, DEFAULT_MIN_TOKENS } from "../../open-sse/config/runtimeConfig.js";
import {
  KIRO_TOOL_NAME_MAX_LENGTH, KIRO_TOOL_DESCRIPTION_MAX_LENGTH,
  KIRO_TOOL_ID_MAX_LENGTH, KIRO_AGENTIC_SYSTEM_PROMPT,
} from "../../open-sse/config/kiroConstants.js";
import { CLAUDE_SYSTEM_PROMPT, CLAUDE_TOOL_SUFFIX, CC_DEFAULT_TOOLS } from "../../open-sse/config/appConstants.js";
import {
  TRANSIENT_COOLDOWN_MS, MAX_RATE_LIMIT_COOLDOWN_MS,
} from "../../open-sse/config/errorConfig.js";
import { MEMORY_CONFIG } from "../../open-sse/config/runtimeConfig.js";
import {
  OPENCODE_FINGERPRINT_TOOLS, GATED_TOOL_NAME_RE,
} from "../../open-sse/utils/opencodeFingerprint.js";

const regexValue = {
  pattern: GATED_TOOL_NAME_RE.source,
  flags: GATED_TOOL_NAME_RE.flags,
};
const memoryValues = Object.fromEntries(
  Object.entries(MEMORY_CONFIG).map(([key, value]) => [
    key.replace(/([a-z])([A-Z])/g, "$1_$2").toUpperCase(), value,
  ]),
);
const setValues = [...CC_DEFAULT_TOOLS];
const fingerprintTools = [...OPENCODE_FINGERPRINT_TOOLS];


const exportsInOrder = [
  ["ROLE", ROLE], ["GEMINI_ROLE", GEMINI_ROLE], ["OPENAI_BLOCK", OPENAI_BLOCK],
  ["CLAUDE_BLOCK", CLAUDE_BLOCK], ["COMMANDCODE_BLOCK", COMMANDCODE_BLOCK],
  ["RESPONSES_ITEM", RESPONSES_ITEM], ["VALID_OPENAI_CONTENT_TYPES", VALID_OPENAI_CONTENT_TYPES],
  ["VALID_OPENAI_MESSAGE_TYPES", VALID_OPENAI_MESSAGE_TYPES], ["OPENAI_FINISH", OPENAI_FINISH],
  ["CLAUDE_STOP", CLAUDE_STOP], ["GEMINI_FINISH", GEMINI_FINISH], ["RESPONSES_STATUS", RESPONSES_STATUS],
  ["RESPONSES_INCOMPLETE_REASON", RESPONSES_INCOMPLETE_REASON], ["CLAUDE_EVENT", CLAUDE_EVENT],
  ["CLAUDE_DELTA", CLAUDE_DELTA], ["RESPONSES_EVENT", RESPONSES_EVENT],
  ["RESPONSES_EVENT_PREFIX", RESPONSES_EVENT_PREFIX], ["MODEL_FALLBACK", MODEL_FALLBACK],
  ["DEFAULT_IMAGE_MIME", DEFAULT_IMAGE_MIME], ["FORMATS", FORMATS],
  ["DEFAULT_THINKING_CLAUDE_SIGNATURE", DEFAULT_THINKING_CLAUDE_SIGNATURE],
  ["DEFAULT_THINKING_AG_SIGNATURE", DEFAULT_THINKING_AG_SIGNATURE],
  ["DEFAULT_THINKING_VERTEX_SIGNATURE", DEFAULT_THINKING_VERTEX_SIGNATURE],
  ["DEFAULT_THINKING_GEMINI_CLI_SIGNATURE", DEFAULT_THINKING_GEMINI_CLI_SIGNATURE],
  ["DEFAULT_MAX_TOKENS", DEFAULT_MAX_TOKENS], ["DEFAULT_MIN_TOKENS", DEFAULT_MIN_TOKENS],
  ["KIRO_TOOL_NAME_MAX_LENGTH", KIRO_TOOL_NAME_MAX_LENGTH],
  ["KIRO_TOOL_DESCRIPTION_MAX_LENGTH", KIRO_TOOL_DESCRIPTION_MAX_LENGTH],
  ["KIRO_TOOL_ID_MAX_LENGTH", KIRO_TOOL_ID_MAX_LENGTH],
  ["KIRO_AGENTIC_SYSTEM_PROMPT", KIRO_AGENTIC_SYSTEM_PROMPT],  ["CLAUDE_SYSTEM_PROMPT", CLAUDE_SYSTEM_PROMPT],
  ["TRANSIENT_COOLDOWN_MS", TRANSIENT_COOLDOWN_MS],
  ["MAX_RATE_LIMIT_COOLDOWN_MS", MAX_RATE_LIMIT_COOLDOWN_MS],
  ["MEMORY_CONFIG", memoryValues],
  ["CC_DEFAULT_TOOLS", setValues],
  ["CLAUDE_TOOL_SUFFIX", CLAUDE_TOOL_SUFFIX],
  ["OPENCODE_FINGERPRINT_TOOLS", fingerprintTools],
  ["GATED_TOOL_NAME_RE", regexValue],
];
const jsonLines = exportsInOrder.map(([name, value]) => `${name}\t${JSON.stringify(value)}`);
let rustLines;
try {
  rustLines = execFileSync(resolve("/Users/honnguyen/Workspace/9router/rust/nr-xlate-consts/target/debug/examples/consts_probe"), { encoding: "utf8" }).trimEnd().split("\n");
  const generated = await import("node:fs").then(({ readFileSync }) =>
    readFileSync(resolve("/Users/honnguyen/Workspace/9router/rust/nr-xlate-consts/src/generated.rs"), "utf8"));
  const value = (name) => generated.match(new RegExp(`pub const ${name}: [^=]+ = [\"']?([^;\"']+)[\"']?;`))[1];
  const block = (name) => generated.match(new RegExp(`pub (?:const|mod) ${name}[\\s\\S]*?\\n(?:\\}|\\];)`))[0];
  const strings = (text) => [...text.matchAll(/    \"([^\"]+)\",/g)].map(([, item]) => item);
  const memory = Object.fromEntries([...block("MEMORY_CONFIG").matchAll(/pub const ([A-Z_]+): i64 = ([0-9]+);/g)].map(([, key, item]) => [key, Number(item)]));
  const generatedLines = [
    `TRANSIENT_COOLDOWN_MS\t${value("TRANSIENT_COOLDOWN_MS")}`,
    `MAX_RATE_LIMIT_COOLDOWN_MS\t${value("MAX_RATE_LIMIT_COOLDOWN_MS")}`,
    `MEMORY_CONFIG\t${JSON.stringify(memory)}`,
    `CC_DEFAULT_TOOLS\t${JSON.stringify(strings(block("CC_DEFAULT_TOOLS")))}`,
    `CLAUDE_TOOL_SUFFIX\t${JSON.stringify(value("CLAUDE_TOOL_SUFFIX"))}`,
    `OPENCODE_FINGERPRINT_TOOLS\t${JSON.stringify(strings(block("OPENCODE_FINGERPRINT_TOOLS")))}`,
    `GATED_TOOL_NAME_RE\t${JSON.stringify({ pattern: value("PATTERN"), flags: value("FLAGS") })}`,
  ];
  rustLines = rustLines.concat(generatedLines);
} catch (error) {
  console.error(`consts: probe failed (${error.message.split("\n")[0]})`);
  process.exit(1);
}
if (process.argv.includes("--selftest")) rustLines[0] = rustLines[0].replace("user", "wrong");
let equal = 0;
for (let i = 0; i < jsonLines.length; i++) {
  const expectedName = jsonLines[i].split("\t", 1)[0];
  const actualName = (rustLines[i] ?? "").split("\t", 1)[0];
  if (jsonLines[i] === rustLines[i]) equal++;
  else console.log(`difference: ${expectedName}${actualName !== expectedName ? ` (Rust: ${actualName || "missing"})` : ""}`);
}
if (rustLines.length !== jsonLines.length) console.log(`difference: line count (Rust: ${rustLines.length})`);
console.log(`consts: ${equal} of ${jsonLines.length} equal`);
process.exit(equal === jsonLines.length && rustLines.length === jsonLines.length ? 0 : 1);
