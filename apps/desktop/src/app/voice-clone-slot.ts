/// <reference types="vite/client" />
/**
 * 语音克隆的装配插槽（ADR-182 ②）。语音克隆只在官方源码树里：在就经 `module.ts` 装上，
 * 公开源码树里没有那个目录，glob 什么都取不到，这里是 `undefined`，空间与孪生浮窗都不出现。
 */

import type { ComponentType } from "react";
import type { ConfirmOptions } from "../components/ConfirmHost";
import type { RecordingSlot } from "../features/creator/ProjectWorkspace";

export interface VoiceCloneModule {
  /** 活动栏里的语音克隆空间。`homeRequest` 每变一次，就从二级页回到首页（深链到达）。 */
  Space: ComponentType<{ homeRequest?: number }>;
  /** `voice-clone-twin` 窗口的内容。 */
  TwinFloat: ComponentType;
  /** 创作项目的录制页签：「我来念 / 配音」（PRD-19-047）。 */
  RecordingTab: ComponentType<RecordingSlot>;
  /** 切出语音克隆空间前的离页确认（`true` = 照常切换）。 */
  confirmLeaving: (
    fromSpace: string,
    toSpace: string,
    ask: (options: ConfirmOptions) => Promise<boolean>,
    t: (key: string) => string,
  ) => Promise<boolean>;
}

const found = import.meta.glob<VoiceCloneModule>("../features/voice-clone/module.ts", {
  eager: true,
  import: "voiceCloneModule",
});

export const voiceCloneModule: VoiceCloneModule | undefined = Object.values(found)[0];
