/**
 * 网页版的笔记 AI（PRD-21-061 / 062，TDD-17 §5.8）：请求体由 WASM `note_ai_request` 组装（与桌面同一份代码），
 * 这里只编排 `POST /inference/v1/jobs` 与它的 SSE 流，把服务端的命名帧译成与桌面同一套 `FloatingMenuEvent`。
 * 只走云端——额度用完、没订阅都如实失败，绝不退回本机。正文、提示词与输出一概不写日志。
 */

import type { FloatingMenuEvent } from "@lunarca/editor-core/floating-menu-state";
import type { FloatingMenuLanding } from "@lunarca/editor-core/ai-landing";
import { ApiError, IDEMPOTENCY_KEY_HEADER, NETWORK_ERROR, paths } from "./api";
import type { NoteAiInput, WorkerEvent } from "./protocol";
import type { WasmApi } from "./wasm-api";

/** 一个命名 SSE 帧（`event:` 缺席时是 `message`）。 */
export interface SseFrame {
  event: string;
  data: string;
}

/** 逐帧读一条 `text/event-stream`（以空行分帧；注释行与没有 `data:` 的帧跳过）。 */
export async function* sseFrames(body: ReadableStream<Uint8Array>): AsyncGenerator<SseFrame> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffer = "";
  // 行尾 `\r\n` 可能被拆在两块之间：块末单独的 `\r` 留到下一块再归一，免得多出一个空行把帧切开。
  let carriage = "";
  for (;;) {
    const { done, value } = await reader.read();
    let chunk = carriage + decoder.decode(value, { stream: !done });
    carriage = !done && chunk.endsWith("\r") ? "\r" : "";
    if (carriage) chunk = chunk.slice(0, -1);
    buffer += chunk.replace(/\r\n?/g, "\n");
    let boundary = buffer.indexOf("\n\n");
    while (boundary !== -1) {
      const frame = parseFrame(buffer.slice(0, boundary));
      buffer = buffer.slice(boundary + 2);
      if (frame) yield frame;
      boundary = buffer.indexOf("\n\n");
    }
    if (done) return;
  }
}

function parseFrame(block: string): SseFrame | null {
  let event = "message";
  const data: string[] = [];
  for (const line of block.split("\n")) {
    if (line.startsWith(":")) continue;
    const colon = line.indexOf(":");
    const field = colon === -1 ? line : line.slice(0, colon);
    const value = colon === -1 ? "" : line.slice(colon + 1).replace(/^ /, "");
    if (field === "event") event = value;
    else if (field === "data") data.push(value);
  }
  return data.length > 0 ? { event, data: data.join("\n") } : null;
}

/** 一帧译成什么：要发的事件、首帧里的任务号与执行模型、是不是终帧。 */
export interface FrameStep {
  events: FloatingMenuEvent[];
  jobId?: string;
  model?: string;
  terminal: boolean;
}

/**
 * 服务端的命名帧 → 共享归约器的事件。`text` 是这一轮已收到的正文（`done` 要带全文：归约器在 `done` 上整段替换）；
 * `sawThinking` 是这一轮见没见过推理过程。`thinking` 与认不出的帧不归约。
 */
export function stepOf(frame: SseFrame, text: string, sawThinking: boolean): FrameStep {
  const payload = parseJson(frame.data);
  switch (frame.event) {
    case "accepted": {
      const model = stringAt(payload, "executed_by", "model");
      const jobId = stringAt(payload, "job_id");
      return { events: [{ kind: "started" }], terminal: false, ...(jobId ? { jobId } : {}), ...(model ? { model } : {}) };
    }
    case "delta": {
      const delta = stringAt(payload, "text");
      return { events: delta ? [{ kind: "token", data: delta }] : [], terminal: false };
    }
    case "done":
      // 推理把额度花光、正文一个字都没有：与桌面云端 Provider 同一个码（`stream_terminal`），不当成功。
      return text === "" && sawThinking
        ? { events: [{ kind: "failed", data: { code: EMPTY_AFTER_THINKING } }], terminal: true }
        : { events: [{ kind: "done", data: text }], terminal: true };
    case "error":
      return { events: [{ kind: "failed", data: { code: stableCode(stringAt(payload, "error")) } }], terminal: true };
    default:
      return { events: [], terminal: false };
  }
}

function parseJson(data: string): unknown {
  try {
    return JSON.parse(data);
  } catch {
    return null;
  }
}

function stringAt(value: unknown, ...keys: string[]): string | undefined {
  let current = value;
  for (const key of keys) {
    if (!current || typeof current !== "object") return undefined;
    current = (current as Record<string, unknown>)[key];
  }
  return typeof current === "string" ? current : undefined;
}

function stableCode(code: string | undefined): string {
  return code && /^[a-z][a-z0-9_]*$/.test(code) ? code : "internal";
}

/** 流断了却没有终帧（与桌面云端 Provider 同一个码）。 */
export const STREAM_TRUNCATED = "TRUNCATED";
/** 只有推理过程、没有正文（与桌面 `JobError::EmptyAfterThinking` 同一个码）。 */
export const EMPTY_AFTER_THINKING = "EMPTY_AFTER_THINKING";

/** 额度类失败：附上文本 AI 额度最早什么时候恢复（读 `GET /v1/usage`，PRD-21-062）。 */
const ALLOWANCE_CODES = new Set(["quota_exhausted", "spend_cap_reached", "free_quota_withheld"]);

/** `WASM note_ai_request` 的输出。 */
interface CloudRequest {
  body: string;
  landing: Exclude<FloatingMenuLanding, "discard">;
  truncated: number | null;
  sent_chars: number;
  context_chars: number;
}

interface Run {
  controller: AbortController;
  jobId: string | null;
  cancelled: boolean;
}

export interface NoteAiDeps {
  /** 带 access 的调用（令牌过期刷新一次再发同一个 `init`——幂等键随之不变）。 */
  request(path: string, init: RequestInit): Promise<Response>;
  post(event: WorkerEvent): void;
  setTimeout(run: () => void, ms: number): unknown;
  wasm: Pick<WasmApi, "noteAiRequest" | "noteLocalOnly" | "newId">;
}

export class NoteAiRuns {
  private readonly deps: NoteAiDeps;
  private readonly runs = new Map<number, Run>();
  private sequence = 0;

  constructor(deps: NoteAiDeps) {
    this.deps = deps;
  }

  /** 起一轮：先核「只在本机处理」，再由 WASM 组装请求体；流在应答发出之后才开始（事件不会抢在 `run` 之前）。 */
  start(input: NoteAiInput, note: string): { run: number } {
    if (this.deps.wasm.noteLocalOnly(note)) throw new ApiError(0, "note_local_only");
    const request = JSON.parse(this.deps.wasm.noteAiRequest(JSON.stringify(input))) as CloudRequest;
    const run = ++this.sequence;
    const state: Run = { controller: new AbortController(), jobId: null, cancelled: false };
    this.runs.set(run, state);
    // 应答经 Promise 链在本轮微任务里发出；计时器是下一个宏任务，故 `run` 先到主线程。
    this.deps.setTimeout(() => void this.stream(run, state, request), 0);
    return { run };
  }

  /** 停止：服务端已受理的取消（穿透到上游、停止计费），断开流，发 `cancelled`。 */
  async cancel(run: number): Promise<null> {
    const state = this.runs.get(run);
    if (!state || state.cancelled) return null;
    state.cancelled = true;
    state.controller.abort();
    this.runs.delete(run);
    if (state.jobId) {
      try {
        await this.deps.request(paths.job(state.jobId), { method: "DELETE" });
      } catch {
        // 已结束（404）或断网：流已断开，服务端随断开收尾。
      }
    }
    this.emit(run, { kind: "cancelled" });
    return null;
  }

  /** 锁定 / 退出：断开全部在途的流，不再发任何事件。 */
  abortAll(): void {
    for (const state of this.runs.values()) {
      state.cancelled = true;
      state.controller.abort();
    }
    this.runs.clear();
  }

  private emit(run: number, data: FloatingMenuEvent, extra: { model?: string; resets_at?: string | null } = {}): void {
    this.deps.post({ event: "ai", run, data, ...extra });
  }

  private async stream(run: number, state: Run, request: CloudRequest): Promise<void> {
    if (state.cancelled) return;
    this.emit(run, {
      kind: "floating_menu",
      data: {
        suggested_landing: request.landing,
        on_server: true,
        sent_chars: request.sent_chars,
        context_chars: request.context_chars,
        chunks: 0,
      },
    });
    if (request.truncated !== null) this.emit(run, { kind: "truncated", data: request.truncated });
    let text = "";
    let sawThinking = false;
    try {
      const response = await this.deps.request(paths.jobs, {
        method: "POST",
        signal: state.controller.signal,
        headers: {
          "content-type": "application/json",
          accept: "text/event-stream",
          [IDEMPOTENCY_KEY_HEADER]: this.deps.wasm.newId(),
        },
        body: request.body,
      });
      if (!response.body) throw new ApiError(0, STREAM_TRUNCATED);
      for await (const frame of sseFrames(response.body)) {
        if (state.cancelled) return;
        sawThinking ||= frame.event === "thinking";
        const step = stepOf(frame, text, sawThinking);
        if (step.jobId) state.jobId = step.jobId;
        for (const event of step.events) {
          if (event.kind === "token") text += event.data;
          this.emit(run, event, event.kind === "started" && step.model ? { model: step.model } : {});
        }
        if (step.terminal) return;
      }
      throw new ApiError(0, STREAM_TRUNCATED);
    } catch (error) {
      if (state.cancelled) return;
      const code = error instanceof ApiError ? error.code : NETWORK_ERROR;
      const resetsAt = ALLOWANCE_CODES.has(code) ? await this.resetsAt() : undefined;
      this.emit(run, { kind: "failed", data: { code } }, resetsAt === undefined ? {} : { resets_at: resetsAt });
    } finally {
      if (this.runs.get(run) === state) this.runs.delete(run);
    }
  }

  /** 文本 AI 额度最早什么时候恢复；读不到为 `null`。 */
  private async resetsAt(): Promise<string | null> {
    try {
      const usage = (await (await this.deps.request(paths.usage, {})).json()) as {
        inference?: Array<{ group?: string; state?: string; resets_at?: string | null }>;
      };
      const text = usage.inference?.find((item) => item.group === "text" && item.state === "exhausted");
      return text?.resets_at ?? null;
    } catch {
      return null;
    }
  }
}
