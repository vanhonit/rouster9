import { beforeEach, describe, expect, it, vi } from "vitest";

const calls = vi.hoisted(() => []);

vi.mock("node:child_process", () => ({
  execFile: (file, args, callback) => {
    calls.push([file, args]);
    callback(null, { stdout: "", stderr: "" });
  },
}));
vi.mock("node:fs/promises", () => ({
  mkdtemp: async () => "/fake/tts-1",
  readFile: async () => Buffer.from("mp3"),
  rm: async () => {},
}));

const { default: localDevice } = await import("../../open-sse/handlers/ttsProviders/localDevice.js");

describe("local-device TTS arguments", () => {
  beforeEach(() => {
    calls.length = 0;
  });

  // `say -f/some/file` reads that file aloud, so text from a client must never be parsed as an option.
  it.each(["", "Samantha"])("passes option-like text after -- (voice: %j)", async (voice) => {
    const text = "-f/fake/secret.txt";
    await localDevice.synthesize(text, voice);

    const [file, args] = calls[0];
    expect(file).toBe("say");
    expect(args.slice(-2)).toEqual(["--", text]);
    expect(args.indexOf(text)).toBe(args.length - 1);
  });
});
