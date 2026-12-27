/// <reference types="vite/client" />
/**
 * Worker 一侧的语音克隆装配插槽（ADR-182 ②，与桌面 `app/voice-clone-slot.ts` 同一做法）：模块只在官方源码树里，
 * 在就经 `voice-clone/module.ts` 装上它的命令；公开源码树里没有那个目录，glob 取不到，Worker 里一条语音命令都没有。
 * 模块只经这里给的几样能力碰令牌与库：带 access 的请求、权益、发事件与写一个新文件。
 */

import type { WasmApi, WasmCivil, WasmVaultSession } from "./wasm-api";
import type { WorkerEvent } from "./protocol";

export interface WorkerSlotContext {
  /** 带 access 的调用（令牌过期刷新一次再发；失败抛 `ApiError`）。 */
  request(path: string, init?: RequestInit): Promise<Response>;
  /** 取一次权益表：`value(key)` 是一项的值（缺席为 `undefined`）。 */
  entitlements(): Promise<{ value(key: string): unknown }>;
  /** 发事件；`transfer` 里的缓冲区移交给主线程（之后在 Worker 里不可再用）。 */
  post(event: WorkerEvent, transfer?: Transferable[]): void;
  setTimeout(run: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
  wasm: WasmApi;
  /**
   * 往打开的库里写一个新文件：路径由 `target` 按这个库的设置与此刻时间给出（规则在 WASM），其余同上传——写入闸、
   * 单文件上限、分块加密与提交。
   */
  saveFile(
    target: (session: WasmVaultSession, settingsToml: string | undefined, at: WasmCivil) => string,
    bytes: Uint8Array,
  ): Promise<{ file_id: string; path: string; rev: number }>;
}

export interface WorkerSlot {
  /** 命令名 → 处理（名字与 `SlotCommandMap` 对应）。 */
  commands: Record<string, (args: never) => Promise<unknown>>;
  /** 锁定 / 退出：断开一切、清掉缓存的音频。 */
  wipe(): void;
}

export type WorkerSlotFactory = (context: WorkerSlotContext) => WorkerSlot;

const found = import.meta.glob<WorkerSlotFactory>("./voice-clone/module.ts", { eager: true, import: "voiceCloneWorker" });

export const workerSlots: WorkerSlotFactory[] = Object.values(found);
