import { useState } from "react";
import { Channel } from "@tauri-apps/api/core";
import {
  applyFloatingMenuEvent,
  currentCandidate,
  NO_OPTIONS,
  pushCandidate,
  updateCandidate,
  type FloatingMenuCandidates,
  type FloatingMenuMessages,
  type FloatingMenuResult as SharedFloatingMenuResult,
} from "@lunarca/editor-core/floating-menu-state";
import {
  commands,
  type FloatingMenuAction,
  type FloatingMenuLanding,
  type FloatingMenuOptionsDto,
  type FloatingMenuPendingDto,
  type FloatingMenuScope,
  type MemoryInfoDto,
  type SearchHitDto,
  type TranslateEvent,
} from "../../ipc/bindings";
import { failureMessage } from "../../i18n/failure";
import { i18n } from "../../i18n/i18n";

/** 桌面的一份候选：动作名与记忆回执取生成的类型（形状与归约见 `@lunarca/editor-core/floating-menu-state`）。 */
export type FloatingMenuResult = SharedFloatingMenuResult<FloatingMenuAction, MemoryInfoDto>;

export interface FloatingMenuSearchState {
  status: "idle" | "loading" | "done" | "error";
  query: string;
  hits: SearchHitDto[];
  message: string | null;
}

/** 选区前后段落的原样切片（`ai-session.ts::contextAround`）；取不取由 Rust 定。 */
export interface FloatingMenuContext {
  before: string;
  after: string;
}

export interface FloatingMenuRunOptions {
  scope: FloatingMenuScope;
  instruction?: string | null;
  /** 文字来自哪篇笔记：Rust 据此判定这次能不能离开本机，整篇总结还据此装配会议纪要。 */
  noteRel?: string | null;
  context?: FloatingMenuContext | null;
  /** 子菜单选择（翻译目标语言 / 总结风格）；缺省走设置。 */
  options?: FloatingMenuOptionsDto;
}

/** 归约器要的两句人话：错误码走唯一失败注册表，拒收原因用包自带的文案。 */
const MESSAGES: FloatingMenuMessages = {
  failure: failureMessage,
  rejected: (reason) => i18n.t(`editor-core:floating.rejected.${reason}`),
};

const INITIAL_CANDIDATES: FloatingMenuCandidates<FloatingMenuAction, MemoryInfoDto> = { items: [], index: 0 };

const INITIAL_SEARCH: FloatingMenuSearchState = {
  status: "idle",
  query: "",
  hits: [],
  message: null,
};

interface FloatingMenuRequest {
  text: string;
  action: FloatingMenuAction;
  options: FloatingMenuRunOptions;
}

export function useFloatingMenu() {
  const [candidates, setCandidates] = useState<FloatingMenuCandidates<FloatingMenuAction, MemoryInfoDto>>(INITIAL_CANDIDATES);
  const [lastRequest, setLastRequest] = useState<FloatingMenuRequest | null>(null);
  const [searchState, setSearchState] = useState<FloatingMenuSearchState>(INITIAL_SEARCH);
  const result = currentCandidate(candidates);

  async function submit(
    text: string,
    action: FloatingMenuAction,
    options: FloatingMenuRunOptions,
    fresh: boolean,
  ) {
    const inputText = text.trim();
    if (!inputText) {
      return;
    }
    const instruction = options.instruction?.trim() ?? null;
    if ((action === "ask" || action === "table_fill_column") && !instruction) {
      return;
    }
    setLastRequest({ text: inputText, action, options });
    setSearchState(INITIAL_SEARCH);
    const running: FloatingMenuResult = {
      status: "running",
      output: "",
      message: null,
      action,
      truncatedChars: null,
      meta: null,
      chunkProgress: null,
      memory: null,
      library: null,
    };
    // 这一轮候选的下标在提交那一刻定下来，流事件只改它自己那一份。
    let slot = -1;
    setCandidates((current) => {
      const next = pushCandidate(current, running, fresh);
      slot = next.index;
      return next;
    });
    const channel = new Channel<TranslateEvent>();
    channel.onmessage = (event) => {
      // `meta` 是弹窗翻译的结果性质、`auto_copied` 是它的剪贴板回执（PRD-01-029/032），悬浮菜单不归约；
      // 其余各支原样交给共享归约器（字段与包里声明的形状对不上即类型错）。
      if (event.kind === "meta" || event.kind === "auto_copied") return;
      setCandidates((current) =>
        updateCandidate(current, slot, (item) => applyFloatingMenuEvent(item, event, MESSAGES)),
      );
    };
    const outcome = await commands.submitFloatingMenu(
      inputText,
      action,
      options.scope,
      instruction,
      options.noteRel ?? null,
      options.context ? { before: options.context.before, after: options.context.after } : null,
      options.options ?? NO_OPTIONS,
      channel,
    );
    if (outcome.status === "error") {
      setCandidates((current) =>
        updateCandidate(current, slot, (item) => ({
          ...item,
          status: "error",
          output: "",
          message: outcome.error,
        })),
      );
    }
  }

  /** 新动作：清空旧候选，开一份新的。 */
  async function run(text: string, action: FloatingMenuAction, options: FloatingMenuRunOptions) {
    await submit(text, action, options, true);
  }

  /** 追问（PRD-06-021）：以当前候选的输出为输入，按新指令继续改写，追加为新候选。 */
  async function followUp(instruction: string) {
    if (result.status !== "done" || !result.output.trim() || !lastRequest) {
      return;
    }
    const { scope, noteRel } = lastRequest.options;
    await submit(result.output, "ask", { scope, noteRel, instruction }, false);
  }

  /** 「这次不用」某条记忆：同一请求排除它再跑一次，追加为新候选（与重新生成同一形状）。 */
  function skipMemory(id: string) {
    if (!lastRequest || !result.memory) {
      return;
    }
    const options = lastRequest.options.options ?? NO_OPTIONS;
    void submit(
      lastRequest.text,
      lastRequest.action,
      {
        ...lastRequest.options,
        options: { ...options, excluded_memory: [...result.memory.excluded, id] },
      },
      false,
    );
  }

  /** 停止当前生成（保留已产 token，后端回 `cancelled` 终态）。 */
  function stop() {
    void commands.floatingMenuStop();
  }

  async function search(text: string) {
    const selectedText = text.trim();
    if (!selectedText) {
      return;
    }
    setCandidates(INITIAL_CANDIDATES);
    setSearchState({
      status: "loading",
      query: selectedText,
      hits: [],
      message: null,
    });
    const outcome = await commands.search({
      text: selectedText,
      note_types: [],
      tag: null,
      path_prefix: null,
      limit: 20,
    });
    if (outcome.status === "ok") {
      setSearchState({
        status: "done",
        query: selectedText,
        hits: outcome.data,
        message: null,
      });
      return;
    }
    setSearchState({
      status: "error",
      query: selectedText,
      hits: [],
      message: outcome.error,
    });
  }

  /** 重新生成：同一请求再跑一次，追加为新候选（失败态则原地重跑，不堆失败候选）。 */
  function retry() {
    if (!lastRequest) {
      return;
    }
    const failed =
      result.status === "failed" || result.status === "error" || result.status === "cancelled";
    if (failed) {
      setCandidates((current) => ({
        items: current.items.filter((_, i) => i !== current.index),
        index: Math.max(0, current.index - 1),
      }));
    }
    void submit(lastRequest.text, lastRequest.action, lastRequest.options, candidates.items.length <= 1 && failed);
  }

  function selectCandidate(index: number) {
    setCandidates((current) => ({
      ...current,
      index: Math.max(0, Math.min(index, current.items.length - 1)),
    }));
  }

  /**
   * 落地回执（PRD-06-021）：这一份结果最终替换 / 插入 / 丢弃了——Rust 记进用量库，
   * 接受率才算得出来。只报动作名与方式，不含正文。
   */
  function land(landing: FloatingMenuLanding) {
    if (result.action) {
      void commands.floatingMenuLanded(result.action, landing);
    }
  }

  /**
   * 注入一份**后台跑完、等着落地**的结果（PRD-06-021）：它是这扇面板的唯一候选，
   * 与前台跑出来的那份走同一套落地按钮与回执——后台不另开一条落地通路。
   */
  function seed(pending: FloatingMenuPendingDto) {
    setCandidates({
      items: [
        {
          status: "done",
          output: pending.output,
          message: null,
          action: pending.action,
          truncatedChars: null,
          meta: pending.meta,
          chunkProgress: null,
          memory: null,
          library: null,
        },
      ],
      index: 0,
    });
    setSearchState(INITIAL_SEARCH);
  }

  function reset() {
    setCandidates(INITIAL_CANDIDATES);
    setSearchState(INITIAL_SEARCH);
  }

  /** 最近一次自定义指令（追问也算）；「存为预设」用。 */
  const lastInstruction =
    lastRequest?.action === "ask" ? (lastRequest.options.instruction?.trim() ?? null) : null;

  return {
    result,
    lastInstruction,
    candidateIndex: candidates.index,
    candidateCount: candidates.items.length,
    selectCandidate,
    searchState,
    run,
    followUp,
    stop,
    search,
    retry,
    skipMemory,
    land,
    seed,
    reset,
  };
}
