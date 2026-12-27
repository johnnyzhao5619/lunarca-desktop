// 笔记 AI 面板的流式状态（PRD-06-021、TDD-17 §5.8）：把一轮生成的流事件归约成结果区要画的那份状态，
// 外加候选列表的增删改。纯函数，不碰传输——桌面经 Tauri `Channel` 收事件，网页经服务端 SSE，
// 两边把事件原样喂进同一个归约器，结果区（`AiResultPanel`）看到的是同一份形状。
//
// 事件与本轮事实的形状在这里声明（只含归约器认得的那几支），与桌面生成的 `TranslateEvent` /
// `FloatingMenuMeta` 结构兼容：桌面滤掉它不归约的两支后原样传入，字段一改名就是类型错。

import type { FloatingMenuLanding } from "./ai-landing";

/** 本轮事实：建议落地方式、执行位置、实际发送字数（流首下发；前端只投影，不判定）。 */
export interface FloatingMenuMeta {
  /** 建议落地方式（结果区主按钮）。 */
  suggested_landing: FloatingMenuLanding;
  /** 这一轮是否交给服务端跑（本机 = `false`）。 */
  on_server: boolean;
  /** 实际发出去的字符数（含上下文）。 */
  sent_chars: number;
  /** 其中上下文占的字符数。 */
  context_chars: number;
  /** 分段摘要的段数；`0` = 没分段。 */
  chunks: number;
}

/** 一轮生成的流事件（归约器认得的全部几支）；`Memory` 是宿主的记忆回执形状（ADR-185 ⑥）。 */
export type FloatingMenuEvent<Memory = unknown> =
  | { kind: "started" }
  | { kind: "token"; data: string }
  | { kind: "done"; data: string }
  | { kind: "cache_hit"; data: string }
  /** 稳定错误码（由宿主译成修复文案，绝不裸显）。 */
  | { kind: "failed"; data: { code: string } }
  | { kind: "cancelled" }
  /** 输入超长已截断：保留的字符数（PRD-06-025）。 */
  | { kind: "truncated"; data: number }
  | { kind: "floating_menu"; data: FloatingMenuMeta }
  | { kind: "floating_chunk"; data: { done: number; total: number } }
  /** 跑完了但结果不能放进正文（表格 AI 抽不出表等）：拒收原因码。 */
  | { kind: "floating_rejected"; data: string }
  | { kind: "memory"; data: Memory }
  | { kind: "library"; data: FloatingMenuLibrary };

/** 这一轮从笔记库找到的参考（ADR-026 ⑤）：一篇可以给出几段，`sources` 按段列。 */
export interface FloatingMenuLibrary {
  sources: readonly { path: string; title: string }[];
  /** 检索出错，这一轮没用上笔记库。 */
  failed: boolean;
}

export type FloatingMenuStatus = "idle" | "running" | "done" | "failed" | "cancelled" | "error";

/**
 * 一份候选的结果。`Action` 是宿主的动作名联合（桌面是生成的 `FloatingMenuAction`），`Memory` 是宿主的
 * 记忆回执形状；不关心的一方用缺省即可。
 */
export interface FloatingMenuResult<Action extends string = string, Memory = unknown> {
  status: FloatingMenuStatus;
  output: string;
  message: string | null;
  /** 引擎报的稳定错误码：只给宿主挑去处用，不显示。 */
  failureCode?: string;
  action: Action | null;
  /** 输入超长被截断时保留的字符数（PRD-06-025 显式质量边界提示）。 */
  truncatedChars: number | null;
  /** 本轮事实（建议落地 / 执行位置 / 发送字数），流首下发；提交前为 `null`。 */
  meta: FloatingMenuMeta | null;
  /** 分段摘要走到第几段；`null` = 不是分段任务。 */
  chunkProgress: { done: number; total: number } | null;
  /** 本轮带上的记忆（只有 Ask 会带，ADR-185 ⑥）；`null` = 这一轮没带。 */
  memory: Memory | null;
  /** 本轮从笔记库找到的参考（只有打开「参考笔记库」的 Ask 会带）；`null` = 这一轮没找。 */
  library: FloatingMenuLibrary | null;
}

/**
 * 候选列表（PRD-06-021，Word Copilot 版本导航对标）：重试 / 追问不覆盖上一版，而是追加
 * 一份候选，用户可左右翻；落地取当前候选。新动作开新列表。
 */
export interface FloatingMenuCandidates<Action extends string = string, Memory = unknown> {
  items: FloatingMenuResult<Action, Memory>[];
  /** 当前显示的候选下标。 */
  index: number;
}

/** 子菜单选择（翻译目标语言 / 总结风格 / 表格列 / 目标秒数 / 这次不用的记忆 / 参考笔记库）。 */
export interface FloatingMenuOptions {
  target_lang: string | null;
  summary_style: string | null;
  table_column: number | null;
  target_seconds: number | null;
  excluded_memory: string[];
  use_library: boolean;
}

/** 归约器要宿主给的两句人话：错误码与拒收原因各自怎么说（文案归宿主，码表各自不同）。 */
export interface FloatingMenuMessages {
  failure(code: string): string;
  rejected(reason: string): string;
}

export const INITIAL_RESULT: FloatingMenuResult<never, never> = {
  status: "idle",
  output: "",
  message: null,
  action: null,
  truncatedChars: null,
  meta: null,
  chunkProgress: null,
  memory: null,
  library: null,
};

/**
 * 翻译子菜单的目标语言（与设置页翻译目标语言同一张表，`luna-config::TRANSLATE_TARGET_LANGS`）；桌面与网页版共用，
 * 标签是 `editor-core:lang.<code>`。
 */
export const TRANSLATE_TARGET_LANGS = ["zh", "en", "ja", "ko", "fr", "de", "es", "pt", "ru", "it"] as const;

/** 无子菜单选择（跟随设置）。 */
export const NO_OPTIONS = {
  target_lang: null,
  summary_style: null,
  table_column: null,
  target_seconds: null,
  excluded_memory: [] as string[],
  use_library: false,
} satisfies FloatingMenuOptions;

export function applyFloatingMenuEvent<Action extends string, Memory>(
  current: FloatingMenuResult<Action, Memory>,
  event: FloatingMenuEvent<Memory>,
  messages: FloatingMenuMessages,
): FloatingMenuResult<Action, Memory> {
  switch (event.kind) {
    case "started":
      return {
        ...current,
        status: "running",
        output: "",
        message: null,
      };
    case "token":
      return {
        ...current,
        status: "running",
        output: current.output + event.data,
        message: null,
      };
    case "done":
    case "cache_hit":
      return {
        ...current,
        status: "done",
        output: event.data,
        message: null,
      };
    case "failed":
      return {
        ...current,
        status: "failed",
        // 稳定错误码 → 本地化修复文案（绝不裸显错误码）。
        message: messages.failure(event.data.code),
        failureCode: event.data.code,
      };
    case "cancelled":
      return {
        ...current,
        status: "cancelled",
        message: null,
      };
    // 输入超长已截断（PRD-06-025）：随结果保留提示，直到下一轮提交。
    case "truncated":
      return {
        ...current,
        truncatedChars: event.data,
      };
    // 本轮事实（PRD-06-020/021）：建议落地方式、执行位置、实际发送字数。
    case "floating_menu":
      return {
        ...current,
        meta: event.data,
      };
    // 分段摘要的进度（PRD-06-025）：分段之间没有 token 流，不报进度就与卡死无法区分。
    case "floating_chunk":
      return {
        ...current,
        status: "running",
        chunkProgress: { done: event.data.done, total: event.data.total },
      };
    // 表格 AI 跑完了但结果不能放进正文（抽不出表 / 不是一张表）：按失败呈现、不给落地。
    case "floating_rejected":
      return {
        ...current,
        status: "failed",
        message: messages.rejected(event.data),
      };
    // 本轮带上的记忆（ADR-185 ⑥）：只有 Ask 会发，透明行据此渲染。
    case "memory":
      return {
        ...current,
        memory: event.data,
      };
    case "library":
      return {
        ...current,
        library: event.data,
      };
  }
}

/** 当前候选（没有候选时为空闲态）。 */
export function currentCandidate<Action extends string, Memory>(
  candidates: FloatingMenuCandidates<Action, Memory>,
): FloatingMenuResult<Action, Memory> {
  return candidates.items[candidates.index] ?? INITIAL_RESULT;
}

/** 追加一份新候选（生成中）并切到它；`fresh` = 新动作，先清空旧候选。 */
export function pushCandidate<Action extends string, Memory>(
  candidates: FloatingMenuCandidates<Action, Memory>,
  running: FloatingMenuResult<Action, Memory>,
  fresh: boolean,
): FloatingMenuCandidates<Action, Memory> {
  const items = fresh ? [running] : [...candidates.items, running];
  return { items, index: items.length - 1 };
}

/** 把流事件套到指定下标的候选上（其它候选不动）。 */
export function updateCandidate<Action extends string, Memory>(
  candidates: FloatingMenuCandidates<Action, Memory>,
  at: number,
  update: (current: FloatingMenuResult<Action, Memory>) => FloatingMenuResult<Action, Memory>,
): FloatingMenuCandidates<Action, Memory> {
  if (!candidates.items[at]) {
    return candidates;
  }
  const items = candidates.items.map((item, i) => (i === at ? update(item) : item));
  return { ...candidates, items };
}
