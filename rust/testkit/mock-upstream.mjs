// Local scripted upstream for isolated 9router tests.
// OpenAI: https://platform.openai.com/docs/api-reference/chat/streaming
// Anthropic: https://docs.anthropic.com/en/docs/build-with-claude/streaming
import http from "node:http";
import { execFileSync } from "node:child_process";

const PORT = 20240;
const requests = [];
const events = [];
const active = new Map();
const config = {
  delayMs: 0,
  chunks: 20,
  chunkDelayMs: 2,
  chunkBytes: 1,
  status: 200,
};

function now() { return new Date().toISOString(); }
function sendJson(res, status, value) {
  const body = Buffer.from(JSON.stringify(value));
  res.writeHead(status, { "content-type": "application/json", "content-length": body.length });
  res.end(body);
}
function safeHeaders(headers) {
  const result = { ...headers };
  if (result.authorization) result.authorization = "REDACTED";
  return result;
}
function readBody(req) {
  return new Promise((resolve, reject) => {
    let body = "";
    req.setEncoding("utf8");
    req.on("data", chunk => { body += chunk; });
    req.on("end", () => resolve(body));
    req.on("error", reject);
  });
}
function chooseScenario(body) {
  const model = String(body.model || "");
  if (model.endsWith("-slow")) return { ...config, delayMs: 2000 };
  if (model.endsWith("-err429")) return { ...config, status: 429 };
  if (model.endsWith("-err401")) return { ...config, status: 401 };
  if (model.endsWith("-err500")) return { ...config, status: 500 };
  if (model.endsWith("-500")) return { ...config, chunks: 500 };
  return { ...config };
}
function text(bytes) { return "x".repeat(Math.max(1, bytes)); }
function writeOpenAiChunk(res, index, chunkBytes, final = false) {
  const data = final
    ? {
      id: "chatcmpl_mock",
      object: "chat.completion.chunk",
      choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
      usage: { prompt_tokens: 1, completion_tokens: index, total_tokens: index + 1 },
    }
    : {
      id: "chatcmpl_mock",
      object: "chat.completion.chunk",
      choices: [{ index: 0, delta: { content: text(chunkBytes) }, finish_reason: null }],
      usage: null,
    };
  res.write(`data: ${JSON.stringify(data)}\n\n`);
}
function writeAnthropicEvent(res, value) {
  res.write(`event: ${value.type}\ndata: ${JSON.stringify(value)}\n\n`);
}
function trackStream(res) {
  const id = `${Date.now()}-${Math.random()}`;
  const state = { bytesWritten: 0, writableLength: 0 };
  active.set(id, state);
  const write = res.write.bind(res);
  res.write = value => {
    state.bytesWritten += Buffer.byteLength(value);
    state.writableLength = res.writableLength;
    return write(value);
  };
  return { id, state };
}
function finishStream(id, timer) {
  if (timer) clearTimeout(timer);
  active.delete(id);
}
// After the last write the counters stay visible until the response has really left this
// process: a slow or paused downstream reader keeps `writableLength` above zero, which is
// how the backpressure test tells "gateway stopped reading" from "gateway buffers all".
function keepUntilFlushed(id, res) {
  const drop = () => active.delete(id);
  res.once("close", drop);
  setTimeout(drop, 60000).unref();
}
function streamOpenAi(res, options) {
  res.writeHead(200, {
    "content-type": "text/event-stream",
    "cache-control": "no-cache",
    connection: "keep-alive",
  });
  const tracked = trackStream(res);
  let index = 0;
  let timer;
  const next = () => {
    if (res.destroyed || res.writableEnded) return finishStream(tracked.id, timer);
    if (index >= options.chunks - 1) {
      writeOpenAiChunk(res, index, options.chunkBytes, true);
      res.write("data: [DONE]\n\n");
      res.end();
      return keepUntilFlushed(tracked.id, res);
    }
    index += 1;
    writeOpenAiChunk(res, index, options.chunkBytes);
    timer = setTimeout(next, options.chunkDelayMs);
  };
  next();
  res.on("close", () => {
    if (index < options.chunks) {
      events.push({ type: "client-disconnect", at: now(), chunksSent: index });
    }
    finishStream(tracked.id, timer);
  });
}
function streamAnthropic(res, options) {
  res.writeHead(200, {
    "content-type": "text/event-stream",
    "cache-control": "no-cache",
    connection: "keep-alive",
  });
  const tracked = trackStream(res);
  writeAnthropicEvent(res, {
    type: "message_start",
    message: {
      id: "msg_mock", type: "message", role: "assistant", content: [], model: "mock-model",
      stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 0 },
    },
  });
  writeAnthropicEvent(res, {
    type: "content_block_start", index: 0, content_block: { type: "text", text: "" },
  });
  let index = 0;
  let timer;
  const next = () => {
    if (res.destroyed || res.writableEnded) return finishStream(tracked.id, timer);
    if (index >= options.chunks) {
      writeAnthropicEvent(res, { type: "content_block_stop", index: 0 });
      writeAnthropicEvent(res, {
        type: "message_delta", delta: { stop_reason: "end_turn", stop_sequence: null },
        usage: { output_tokens: index },
      });
      writeAnthropicEvent(res, { type: "message_stop" });
      res.end();
      return keepUntilFlushed(tracked.id, res);
    }
    index += 1;
    writeAnthropicEvent(res, {
      type: "content_block_delta", index: 0,
      delta: { type: "text_delta", text: text(options.chunkBytes) },
    });
    timer = setTimeout(next, options.chunkDelayMs);
  };
  next();
  res.on("close", () => {
    if (index < options.chunks) {
      events.push({ type: "client-disconnect", at: now(), chunksSent: index });
    }
    finishStream(tracked.id, timer);
  });
}
function recordRequest(req, raw) {
  requests.push({ method: req.method, path: req.url, headers: safeHeaders(req.headers), body: raw });
}
async function handle(req, res) {
  if (req.method === "GET" && req.url === "/health") return sendJson(res, 200, { ok: true });
  if (req.method === "GET" && req.url === "/npm/9router/latest") return sendJson(res, 200, { version: "0.5.131" });
  if (req.method === "GET" && req.url === "/__config") return sendJson(res, 200, config);
  if (req.method === "POST" && req.url === "/__config") {
    Object.assign(config, JSON.parse(await readBody(req)));
    return sendJson(res, 200, config);
  }
  if (req.method === "GET" && req.url === "/__requests") return sendJson(res, 200, requests);
  if (req.method === "DELETE" && req.url === "/__requests") {
    requests.length = 0;
    return sendJson(res, 200, { ok: true });
  }
  if (req.method === "GET" && req.url === "/__events") return sendJson(res, 200, events);
  if (req.method === "GET" && req.url === "/__active") {
    return sendJson(res, 200, [...active.values()]);
  }
  const paths = ["/v1/chat/completions", "/v1/messages"];
  if (req.method !== "POST" || !paths.includes(req.url)) {
    return sendJson(res, 404, { error: "not found" });
  }
  const raw = await readBody(req);
  const body = JSON.parse(raw || "{}");
  recordRequest(req, raw);
  const selected = chooseScenario(body);
  if (selected.status !== 200) {
    return sendJson(res, selected.status, {
      error: { message: "mock forced error", type: "mock_error" },
    });
  }
  setTimeout(() => {
    if (body.stream) {
      const options = { ...selected, chunkBytes: selected.chunkBytes || 1 };
      return req.url === "/v1/messages"
        ? streamAnthropic(res, options)
        : streamOpenAi(res, options);
    }
    if (req.url === "/v1/messages") {
      return sendJson(res, 200, {
        id: "msg_mock", type: "message", role: "assistant", content: [{ type: "text", text: "mock" }],
        model: body.model || "mock-model", stop_reason: "end_turn", usage: { input_tokens: 1, output_tokens: 1 },
      });
    }
    return sendJson(res, 200, {
      id: "chatcmpl_mock", object: "chat.completion",
      choices: [{ index: 0, message: { role: "assistant", content: "mock" }, finish_reason: "stop" }],
      usage: { prompt_tokens: 1, completion_tokens: 1, total_tokens: 2 },
    });
  }, selected.delayMs);
}
const server = http.createServer((req, res) => {
  handle(req, res).catch(error => sendJson(res, 500, { error: error.message }));
});
server.listen(PORT, "127.0.0.1", () => console.log(`mock-upstream listening 127.0.0.1:${PORT}`));
for (const signal of ["SIGINT", "SIGTERM"]) {
  process.on(signal, () => server.close(() => process.exit(0)));
}
// A launcher that starts the mock sets EXIT_WITH_PARENT=1: an orphaned mock (its launcher was
// killed) exits by itself instead of keeping the port.
if (process.env.EXIT_WITH_PARENT === "1") {
  const parentPid = () => Number(execFileSync("ps", ["-o", "ppid=", "-p", String(process.pid)],
    { encoding: "utf8" }).trim());
  const original = parentPid();
  setInterval(() => {
    if (parentPid() !== original) process.exit(0);
  }, 1000).unref();
}
