// The shim the loader hook returns for "crypto": every named export of node:crypto, with
// randomUUID, randomBytes and randomFillSync drawing from Math.random (pinned by rust-anything
// while it records and diffs). The default export is the real module object with the same three
// functions replaced, so `import crypto from "crypto"` users see the deterministic ones too.
import crypto from "node:crypto";

function byte() {
  return Math.floor(Math.random() * 256);
}

export function randomUUID() {
  const b = new Uint8Array(16);
  for (let i = 0; i < 16; i++) b[i] = byte();
  b[6] = (b[6] & 15) | 64;
  b[8] = (b[8] & 63) | 128;
  const h = [...b].map((x) => x.toString(16).padStart(2, "0")).join("");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`;
}

export function randomBytes(size) {
  const b = Buffer.alloc(size);
  for (let i = 0; i < size; i++) b[i] = byte();
  return b;
}

export function randomFillSync(buffer, offset = 0, size) {
  const end = size === undefined ? buffer.length : offset + size;
  for (let i = offset; i < end; i++) buffer[i] = byte();
  return buffer;
}

crypto.randomUUID = randomUUID;
crypto.randomBytes = randomBytes;
crypto.randomFillSync = randomFillSync;

export default crypto;
export * from "node:crypto";
