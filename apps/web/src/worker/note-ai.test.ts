import { describe, expect, it } from "vitest";
import { sseFrames } from "./note-ai";

async function framesOf(chunks: string[]) {
  const encoder = new TextEncoder();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const chunk of chunks) controller.enqueue(encoder.encode(chunk));
      controller.close();
    },
  });
  const frames = [];
  for await (const frame of sseFrames(body)) frames.push(frame);
  return frames;
}

describe("SSE 分帧", () => {
  it("\\r\\n 被拆在两块之间：不多出空行，帧不被切开", async () => {
    expect(await framesOf(["event: delta\r", "\ndata: a\r", "\n\r", "\nevent: done\r\ndata: {}\r\n\r\n"])).toEqual([
      { event: "delta", data: "a" },
      { event: "done", data: "{}" },
    ]);
  });

  it("单独的 \\r 也是行尾；流在 \\r 上结束时它照样算", async () => {
    expect(await framesOf(["data: a\r\rdata: b\r", "\r"])).toEqual([
      { event: "message", data: "a" },
      { event: "message", data: "b" },
    ]);
  });
});
