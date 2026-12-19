import { readFileSync, writeFileSync } from "node:fs";
import * as shared from "./f3-shared.mjs";

const scenario = JSON.parse(readFileSync(process.argv[2], "utf8"));
const output = process.argv[3];
globalThis.fetch = () => Promise.reject(new Error("f5: offline"));
shared.installFakeRuntime();
shared.resetF3(scenario);
const emit = (row) => shared.trace(row);

async function settle() {
  await new Promise((resolve) => setImmediate(resolve));
}

try {
  const stream = await import("../../open-sse/utils/stream.js");
  const logger = shared.recorderLogger();
  const complete = (content, usage, ttftAt) => emit({ ev: "complete", content: shared.enc(content), thinking: shared.enc(content?.thinking), usage: shared.enc(usage), ttftAt: shared.enc(ttftAt) });
  // stream.js (upstream 0856cacc): `onTerminal` is the last factory argument of both
  // factories and fires at [DONE], Claude message_stop, Responses terminal and in
  // finalizeStream; the Rust probe records the same `{ev:"terminal"}` row.
  const terminal = () => emit({ ev: "terminal" });
  const args = scenario.args || {};
  const transform = scenario.mode === "translate"
    ? stream.createSSETransformStreamWithLogger(args.targetFormat, args.sourceFormat, scenario.provider, logger, null, scenario.model, scenario.connectionId, args.body, complete, "<fake-key>", [], args.credentials || {}, terminal)
    : stream.createPassthroughStreamWithLogger(scenario.provider, logger, scenario.model, scenario.connectionId, args.body, complete, "<fake-key>", null, terminal);
  const writer = transform.writable.getWriter();
  const reader = transform.readable.getReader();
  // Each output chunk is labelled with the input that produced it (or "close" for flush), so a
  // port that buffers until flush cannot match: the Rust probe labels transform() and flush()
  // results the same way.
  let after = 0;
  const reading = (async () => {
    for (;;) {
      const item = await reader.read();
      if (item.done) return;
      emit({ ev: "out", after, text: shared.textDecoder.decode(item.value) });
    }
  })();
  const chunks = scenario.chunks || [];
  for (let index = 0; index < chunks.length; index += 1) {
    const raw = chunks[index];
    after = index;
    const bytes = Array.isArray(raw) ? Uint8Array.from(raw) : new TextEncoder().encode(raw);
    await writer.write(bytes);
    await settle();
  }
  after = "close";
  await writer.close();
  await reading;
} catch (error) {
  emit({ ev: "error", message: error?.message || String(error) });
}
writeFileSync(output, shared.F3.trace.map(shared.line).join("\n") + "\n");
