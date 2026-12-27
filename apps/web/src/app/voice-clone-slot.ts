/// <reference types="vite/client" />
/**
 * 页面一侧的语音克隆装配插槽（ADR-182 ②，与桌面 `app/voice-clone-slot.ts` 同一做法）：模块只在官方源码树里，
 * 在就按需加载（不进首屏）；公开源码树里没有那个目录，glob 取不到，这里是 `null`，编辑器里没有「用我的声音说」。
 */

import { lazy, type ComponentType } from "react";
import type { WorkerClient } from "../worker/worker-client";

/** 要念的文字从哪里取：点「播放」的那一刻读编辑器。 */
export interface SpeakSource {
  selection: string;
  note: string;
}

export interface SpeakButtonProps {
  open: boolean;
  /** 入口自己读权益（`inference.speak`）决定带不带「邀请制」标记（PRD-21-060、TDD-17 §5.8）。 */
  client: WorkerClient;
  onToggle(): void;
}

export interface SpeakPanelProps {
  client: WorkerClient;
  source(): SpeakSource;
  onClose(): void;
}

export interface VoiceCloneEditor {
  SpeakButton: ComponentType<SpeakButtonProps>;
  SpeakPanel: ComponentType<SpeakPanelProps>;
}

const found = import.meta.glob<VoiceCloneEditor>("../features/voice-clone/module.tsx", { import: "voiceCloneEditor" });
const load: (() => Promise<VoiceCloneEditor>) | undefined = Object.values(found)[0];

/**
 * 模块分块取不回来（断网时第一次打开笔记）不能让 lazy 抛错拆掉整个编辑器：退成不渲染。
 * shortcut: 失败后本页不再重试（React.lazy 记住结果），刷新页面才会再取。
 */
const loadSafely = (from: () => Promise<VoiceCloneEditor>) => from().catch(() => ({ SpeakButton: () => null, SpeakPanel: () => null }) satisfies VoiceCloneEditor);

export const voiceCloneEditor: VoiceCloneEditor | null =
  load
    ? {
        SpeakButton: lazy(async () => ({ default: (await loadSafely(load)).SpeakButton })),
        SpeakPanel: lazy(async () => ({ default: (await loadSafely(load)).SpeakPanel })),
      }
    : null;
