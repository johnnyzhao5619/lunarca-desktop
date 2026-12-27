/**
 * 网页版笔记 AI 的一扇面板背后的状态（PRD-21-061）：候选列表、重试、追问、停止，与桌面 `use-floating-menu` 同一套
 * 归约（`@lunarca/editor-core/floating-menu-state`）；传输换成 Worker 的 `ai_run` / `ai_cancel` 与 `{ event: "ai" }`。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  applyFloatingMenuEvent,
  currentCandidate,
  pushCandidate,
  updateCandidate,
  type FloatingMenuCandidates,
  type FloatingMenuResult,
} from "@lunarca/editor-core/floating-menu-state";
import type { FloatingMenuScope } from "@lunarca/editor-core/ai-landing";
import type { NoteAiAction, NoteAiInput } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { aiFailureText } from "./ai-failure";

export interface NoteAiRequest {
  action: NoteAiAction;
  scope: FloatingMenuScope;
  text: string;
  instruction?: string;
  context?: { before: string; after: string } | null;
  summaryStyle?: NoteAiInput["summary_style"];
  targetLang?: string;
}

type Candidates = FloatingMenuCandidates<NoteAiAction>;

const NO_CANDIDATES: Candidates = { items: [], index: 0 };

/** 网页没有设置页：母语跟界面语言，外语取另一种；总结默认要点、用母语写。 */
function prefsFor(language: string, contextEnabled: boolean): NoteAiInput["prefs"] {
  const native = language.startsWith("zh") ? "zh" : "en";
  return {
    native_lang: native,
    default_foreign: native === "en" ? "zh" : "en",
    summary_style: "bullets",
    summary_lang: "native",
    context_enabled: contextEnabled,
  };
}

/** `note()` 是此刻的整篇正文：Worker 据它再核一次「只在本机处理」。 */
export function useNoteAi(client: WorkerClient, note: () => string, contextEnabled: boolean) {
  const { t, i18n } = useTranslation("web");
  const [candidates, setCandidates] = useState<Candidates>(NO_CANDIDATES);
  // 候选的下标要在提交那一刻定下来：更新经 ref 同步算好再交给 React。
  const candidatesRef = useRef<Candidates>(NO_CANDIDATES);
  const commit = useCallback((next: (current: Candidates) => Candidates) => {
    candidatesRef.current = next(candidatesRef.current);
    setCandidates(candidatesRef.current);
  }, []);
  /** Worker 的 run → 它那份候选的下标。 */
  const slots = useRef(new Map<number, number>());
  const active = useRef<number | null>(null);
  const lastRequest = useRef<NoteAiRequest | null>(null);
  // shortcut: 只记最近一轮的执行模型，翻回更早的候选时仍显示它；要逐份记时把模型并进候选。
  const [model, setModel] = useState<string | null>(null);
  const live = useRef({ t, language: i18n.language });
  live.current = { t, language: i18n.language };

  useEffect(
    () =>
      client.onEvent((event) => {
        if (event.event !== "ai") return;
        const slot = slots.current.get(event.run);
        if (slot === undefined) return;
        if (event.model) setModel(event.model);
        const { t: translate, language } = live.current;
        commit((current) =>
          updateCandidate(current, slot, (item) =>
            applyFloatingMenuEvent(item, event.data, {
              failure: (code) => aiFailureText(translate, code, event.resets_at, language),
              rejected: () => translate("ai.failure.generic"),
            }),
          ),
        );
        if (event.data.kind === "done" || event.data.kind === "failed" || event.data.kind === "cancelled") {
          slots.current.delete(event.run);
          if (active.current === event.run) active.current = null;
        }
      }),
    [client, commit],
  );

  // 面板关掉（换篇、关闭）时还在生成：停掉它，别让服务端空转计费。
  useEffect(
    () => () => {
      if (active.current !== null) void client.call("ai_cancel", { run: active.current }).catch(() => undefined);
    },
    [client],
  );

  async function submit(request: NoteAiRequest, fresh: boolean) {
    const text = request.text.trim();
    const instruction = request.instruction?.trim();
    if (!text || (request.action === "ask" && !instruction)) return;
    lastRequest.current = request;
    const running: FloatingMenuResult<NoteAiAction> = {
      status: "running",
      output: "",
      message: null,
      action: request.action,
      truncatedChars: null,
      meta: null,
      chunkProgress: null,
      memory: null,
      library: null,
    };
    commit((current) => pushCandidate(current, running, fresh));
    const slot = candidatesRef.current.index;
    const input: NoteAiInput = {
      action: request.action,
      scope: request.scope,
      text,
      prefs: prefsFor(live.current.language, contextEnabled),
      ...(instruction ? { instruction } : {}),
      ...(request.context ? { context: request.context } : {}),
      ...(request.summaryStyle ? { summary_style: request.summaryStyle } : {}),
      ...(request.targetLang ? { target_lang: request.targetLang } : {}),
    };
    try {
      const { run } = await client.call("ai_run", { input, note: note() });
      slots.current.set(run, slot);
      active.current = run;
    } catch (error) {
      const code = error instanceof WorkerError ? error.code : "internal";
      commit((current) =>
        updateCandidate(current, slot, (item) => ({
          ...item,
          status: "error",
          message: aiFailureText(live.current.t, code, null, live.current.language),
        })),
      );
    }
  }

  const result = currentCandidate(candidates);

  return {
    result,
    model,
    candidateIndex: candidates.index,
    candidateCount: candidates.items.length,
    run: (request: NoteAiRequest) => submit(request, true),
    /** 追问：以当前候选的输出为输入，按新指令继续改写，追加为新候选。 */
    followUp(instruction: string) {
      const last = lastRequest.current;
      if (result.status !== "done" || !result.output.trim() || !last) return;
      void submit({ scope: last.scope, action: "ask", text: result.output, instruction }, false);
    },
    /** 同一请求再跑一次，追加为新候选（失败态原地重跑，不堆失败候选）。 */
    retry() {
      const last = lastRequest.current;
      if (!last) return;
      const failed = result.status === "failed" || result.status === "error" || result.status === "cancelled";
      if (failed) {
        commit((current) => ({
          items: current.items.filter((_, i) => i !== current.index),
          index: Math.max(0, current.index - 1),
        }));
      }
      void submit(last, failed && candidatesRef.current.items.length === 0);
    },
    stop() {
      if (active.current !== null) void client.call("ai_cancel", { run: active.current }).catch(() => undefined);
    },
    select(index: number) {
      commit((current) => ({ ...current, index: Math.max(0, Math.min(index, current.items.length - 1)) }));
    },
    reset() {
      commit(() => NO_CANDIDATES);
    },
  };
}
