/**
 * 网页版的笔记 AI 面板（PRD-21-060 / 061 / 062，TDD-17 §5.8）：停在正文旁边（与「本篇信息」同一处），里面是与桌面
 * 同一份指令框（`AiComposer`）与结果区（`AiResultPanel`），不带桌面专属的插槽。动作只有核心几样；预览、接受 / 丢弃 /
 * 重试 / 追问与落地方式和桌面一致。面板写明这次发什么（作用域与字数）、由哪个模型执行（首帧到达后）。
 *
 * 没订阅的账户也看得到入口，打开只说明需要什么方案，不发请求（真正的闸在服务端）。
 */

import { useEffect, useRef, useState, type KeyboardEvent, type MutableRefObject } from "react";
import { useTranslation } from "react-i18next";
import { AiComposer, type ComposerItem } from "@lunarca/editor-core/AiComposer";
import { AiResultPanel } from "@lunarca/editor-core/AiResultPanel";
import { orderedLandings, type FloatingMenuLanding, type FloatingMenuScope } from "@lunarca/editor-core/ai-landing";
import { TRANSLATE_TARGET_LANGS } from "@lunarca/editor-core/floating-menu-state";
import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { CheckIcon, CloseIcon, LanguagesIcon, PencilIcon, PlusIcon, SparklesIcon, SpeakIcon } from "@lunarca/editor-core/Icon";
import { webMarkdownHost } from "../../lib/markdown-host";
import { PlanRecheck } from "../../lib/plan-recheck";
import type { NoteAiAction, NoteAiInput } from "../../worker/protocol";
import type { WorkerClient } from "../../worker/worker-client";
import { useNoteAi } from "./use-note-ai";
import { webEditorUi } from "./web-editor-ui";

/** 面板打开时冻结的那段输入（选区 / 光标前文 / 整篇）与选区前后段落的原样切片。 */
export interface NoteAiScope {
  scope: FloatingMenuScope;
  text: string;
  context: { before: string; after: string } | null;
  /** 从「总结整篇」进来：打开即跑。 */
  autoRun?: { action: NoteAiAction; summaryStyle?: NoteAiInput["summary_style"] } | null;
}

/** 编辑器键位（Esc / ⌘↩）经它调到面板（键位表只建一次）。 */
export interface NoteAiControls {
  escape(): boolean;
  accept(): boolean;
}

export const AI_TOGGLE_SHORTCUT = "cmd_or_ctrl+j";
const ACCEPT_SHORTCUT = "cmd_or_ctrl+enter";
const SUMMARY_STYLES = ["bullets", "paragraph", "one_line"] as const;
const TONES = [
  ["formal", "tone_formal"],
  ["casual", "tone_casual"],
  ["concise", "tone_concise"],
] as const;

interface NoteAiPanelProps {
  client: WorkerClient;
  session: NoteAiScope;
  /** `compute.cloud_modes`：没订阅只给说明。 */
  entitled: boolean;
  /** 再问一次有没有订阅。 */
  recheck(): Promise<boolean>;
  note(): string;
  onLand(landing: FloatingMenuLanding, text: string): void;
  /** 「总结整篇」：宿主把作用域换成整篇再开一扇面板。 */
  onWholeNote(style: NoteAiInput["summary_style"]): void;
  onClose(): void;
  controlsRef: MutableRefObject<NoteAiControls | null>;
}

export function NoteAiPanel({ client, session, entitled, recheck, note, onLand, onClose, onWholeNote, controlsRef }: NoteAiPanelProps) {
  const { t } = useTranslation("web");
  const [contextEnabled, setContextEnabled] = useState(true);
  const ai = useNoteAi(client, note, contextEnabled);
  const { scope, text, context } = session;
  const { result } = ai;
  const running = result.status === "running";
  const canUseResult = result.status === "done" && result.output.trim().length > 0;
  const hasContext = context !== null && (context.before.length > 0 || context.after.length > 0);
  const chars = [...text].length;

  function run(action: NoteAiAction, options: { summaryStyle?: NoteAiInput["summary_style"]; targetLang?: string } = {}) {
    void ai.run({ action, scope, text, context: contextEnabled ? context : null, ...options });
  }

  const autoRan = useRef(false);
  useEffect(() => {
    if (entitled && session.autoRun && !autoRan.current) {
      autoRan.current = true;
      run(session.autoRun.action, { summaryStyle: session.autoRun.summaryStyle });
    }
  });

  function land(landing: FloatingMenuLanding, landingText: string = result.output) {
    onLand(landing, landingText);
    ai.reset();
  }

  function close() {
    if (running) ai.stop();
    onClose();
  }

  controlsRef.current = {
    escape: () => {
      if (running) ai.stop();
      else onClose();
      return true;
    },
    accept: () => {
      if (!canUseResult) return false;
      land(orderedLandings(scope, result.meta?.suggested_landing ?? null)[0]);
      return true;
    },
  };

  function onKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      controlsRef.current?.escape();
    } else if ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === "j") {
      event.preventDefault();
      close();
    } else if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && controlsRef.current?.accept()) {
      event.preventDefault();
    }
  }

  // 动作清单（核心动作，PRD-21-061）：选区可改写 / 校对 / 改语气 / 翻译 / 总结 / 续写；光标处续写；整篇总结。
  const items: ComposerItem[] = [];
  if (scope === "selection") {
    items.push(
      { id: "optimize", group: "edit", label: t("editor-core:floating.action.optimize"), icon: <PencilIcon size={14} />, run: () => run("optimize") },
      { id: "proofread", group: "edit", label: t("editor-core:floating.action.proofread"), icon: <CheckIcon size={14} />, run: () => run("proofread") },
      {
        id: "tone",
        group: "edit",
        label: t("editor-core:floating.action.tone"),
        icon: <SpeakIcon size={14} />,
        children: TONES.map(([tone, action]) => ({
          id: `tone-${tone}`,
          group: "edit" as const,
          label: t(`editor-core:floating.tone.${tone}`),
          icon: <SpeakIcon size={14} />,
          run: () => run(action),
        })),
      },
    );
  }
  if (scope !== "doc") {
    items.push({ id: "continue", group: "generate", label: t("editor-core:floating.action.continue"), icon: <PlusIcon size={14} />, run: () => run("continue") });
  }
  if (scope !== "cursor") {
    items.push({
      id: "summarize",
      group: "understand",
      label: t("editor-core:floating.action.summarize"),
      icon: <SparklesIcon size={14} />,
      children: SUMMARY_STYLES.map((style) => ({
        id: `summary-${style}`,
        group: "understand" as const,
        label: t(`editor-core:floating.summary.${style}`),
        icon: <SparklesIcon size={14} />,
        run: () => run("summarize", { summaryStyle: style }),
      })),
    });
  }
  if (scope === "selection") {
    // 翻译 ▸ 目标语言：与桌面同一张语言表；「自动」不点名目标，由 Rust 判方向（母语译成另一种）。
    items.push({
      id: "translate",
      group: "understand",
      label: t("editor-core:floating.action.translate"),
      icon: <LanguagesIcon size={14} />,
      children: [
        { id: "translate-auto", group: "understand" as const, label: t("ai.translateAuto"), icon: <LanguagesIcon size={14} />, run: () => run("translate") },
        ...TRANSLATE_TARGET_LANGS.map((code) => ({
          id: `translate-${code}`,
          group: "understand" as const,
          label: t(`editor-core:lang.${code}`),
          icon: <LanguagesIcon size={14} />,
          run: () => run("translate", { targetLang: code }),
        })),
      ],
    });
  }
  if (scope !== "doc") {
    items.push({
      id: "summarize-note",
      group: "understand",
      label: t("ai.summarizeNote"),
      icon: <SparklesIcon size={14} />,
      children: SUMMARY_STYLES.map((style) => ({
        id: `summary-note-${style}`,
        group: "understand" as const,
        label: t(`editor-core:floating.summary.${style}`),
        icon: <SparklesIcon size={14} />,
        run: () => onWholeNote(style),
      })),
    });
  }

  const beforeLabel =
    scope === "selection" ? t(contextEnabled && hasContext ? "ai.route.selection_context" : "ai.route.selection", { count: chars }) : t(scope === "cursor" && chars === 0 ? "ai.route.cursor_start" : `ai.route.${scope}`, { count: chars });
  const meta = result.meta;
  const afterLabel = meta
    ? ai.model
      ? t("ai.route.sent_model", { model: ai.model, count: meta.sent_chars })
      : t("ai.route.sent", { count: meta.sent_chars })
    : null;

  return (
    <aside className="luna-web-surface luna-web-panel luna-web-ai" data-testid="ai-panel" data-scope={scope} aria-label={t("editor-core:floating.title")} onKeyDown={onKeyDown}>
      <header className="luna-web-surface__head">
        <h2 className="luna-web-surface__title">
          <SparklesIcon size={16} />
          <span>{t(`editor-core:floating.scope.${scope}`)}</span>
        </h2>
        <button
          type="button"
          className="luna-web-icon-button"
          aria-label={t(running ? "editor-core:floating.action.stop_close" : "editor-core:floating.action.close")}
          title={t(running ? "editor-core:floating.action.stop_close" : "editor-core:floating.action.close")}
          onClick={close}
        >
          <CloseIcon size={16} />
        </button>
      </header>
      {!entitled ? (
        <div className="luna-web-ai__plan" data-testid="ai-subscription">
          <p className="luna-web-ai__plan-title">{t("ai.subscription.title")}</p>
          <p className="luna-web-hint">{t("ai.subscription.body")}</p>
          <PlanRecheck check={recheck} />
        </div>
      ) : result.status !== "idle" ? (
        <AiResultPanel
          scope={scope}
          result={result}
          originalText={text}
          candidateIndex={ai.candidateIndex}
          candidateCount={ai.candidateCount}
          onSelectCandidate={ai.select}
          markdown={webMarkdownHost}
          ui={webEditorUi}
          routeLabel={afterLabel}
          acceptShortcut={formatShortcut(ACCEPT_SHORTCUT)}
          onStop={ai.stop}
          onRetry={ai.retry}
          onReject={() => {
            ai.reset();
          }}
          onLand={land}
          onFollowUp={ai.followUp}
        />
      ) : (
        <AiComposer
          ui={webEditorUi}
          items={items}
          placeholder={t("editor-core:floating.ask_placeholder")}
          routeLabel={beforeLabel}
          contextToggle={scope === "selection" && hasContext ? { enabled: contextEnabled, onToggle: () => setContextEnabled((on) => !on) } : null}
          hint={t("editor-core:floating.hint", { toggle: formatShortcut(AI_TOGGLE_SHORTCUT), accept: formatShortcut(ACCEPT_SHORTCUT) })}
          onAsk={(instruction) => {
            void ai.run({ action: "ask", scope, text, instruction, context: contextEnabled ? context : null });
          }}
        />
      )}
    </aside>
  );
}
