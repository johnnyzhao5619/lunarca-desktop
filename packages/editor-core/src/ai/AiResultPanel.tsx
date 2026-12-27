// AI 结果区（PRD-06-021）：流式预览 → 用户拍板落地。
//
// 三种预览形态（Apple 写作工具 / Word Copilot 对标）：
// · 改写 / 生成类：Markdown 渲染的新文，「显示原文」一键切回原选区比对；
// · 校对：原文上标出逐条变更（删 / 增），每条可单独接受或拒绝，落地文本按接受集合拼出；
// · 候选翻页：重试 / 追问不覆盖上一版，左右翻，落地取当前这份。
// 主按钮 = 后端给的**建议落地方式**，其余落地方式退为次级。接受走 ⌘↩、丢弃走 Esc——刻意不对称。
//
// 桌面与网页共用（TDD-17 §5.8）：宿主专属的附加件（桌面的结果操作条 / 存为预设、记忆透明行、
// 转入后台）经插槽传入；一个都不给时面板照样完整——落地、丢弃、重试、追问都在。

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { MarkdownHost } from "../host";
import type { EditorUi } from "../editor/editor-host";
import { isImeKeyEvent } from "../input/ime-key-event";
import { MarkdownContent } from "../render/MarkdownContent";
import { ChevronLeftIcon, ChevronRightIcon, SendIcon, StopCircleIcon } from "../ui/Icon";
import { applyChanges, diffChanges, diffSegments, type DiffChange } from "./ai-diff";
import { orderedLandings, type FloatingMenuLanding, type FloatingMenuScope } from "./ai-landing";
import type { FloatingMenuResult } from "./floating-menu-state";

export interface AiResultPanelProps {
  scope: FloatingMenuScope;
  result: FloatingMenuResult;
  /** 打开面板时的原文（选区 / 光标前文 / 整篇），供「显示原文」与校对差异。 */
  originalText: string;
  candidateIndex: number;
  candidateCount: number;
  onSelectCandidate: (index: number) => void;
  /** 宿主的渲染能力（结果按 Markdown 渲染）。 */
  markdown: MarkdownHost;
  /** 宿主的控件原语（输入框与按钮的类名）。 */
  ui: EditorUi;
  /** 执行位置标记（流首事实到达后）；`null` / 缺省 = 不渲染。 */
  routeLabel?: string | null;
  acceptShortcut: string;
  onStop: () => void;
  onRetry: () => void;
  onReject: () => void;
  /** 落地：`text` 是最终要写进正文的文本（校对时按接受集合拼出）。 */
  onLand: (landing: FloatingMenuLanding, text: string) => void;
  onFollowUp: (instruction: string) => void;
  /** 校对某处变更的「为什么」（按需、单次）；返回一句解释。缺省 = 不给「为什么」。 */
  onExplain?: ((change: DiffChange) => Promise<string>) | null;
  /**
   * 「压到 N 秒」这一轮（ADR-176 ⑧）：目标秒数与估时（按本人语速算）；结果下面写清约几秒、
   * 超了多出几秒。`null` / 缺省 = 这一轮不是按时长压缩。
   */
  fitTarget?: { seconds: number; estimate: (text: string) => Promise<number | null> } | null;
  /** 插槽：结果条下方的一行（桌面的记忆透明行，ADR-185 ⑥）。 */
  memory?: ReactNode;
  /** 插槽：生成中「停止」旁的附加按钮（桌面的「转入后台」）。 */
  runningActions?: ReactNode;
  /** 插槽：没成时「重试」前的去处（桌面缺 AI 时的登录与下载）。 */
  failureActions?: ReactNode;
  /**
   * 插槽：落地按钮下方、追问框上方的结果操作，拿到的是这一版要落地的文本（桌面的复制 / 朗读 /
   * 存为新笔记 / 重新生成，与存为预设）。缺省时落地行自带一颗「重试」。
   */
  resultActions?: (landingText: string) => ReactNode;
}

/** 结果以逐条差异审阅、而不是整段替换的动作（作用域须为选区）。 */
const DIFF_REVIEW_ACTIONS: ReadonlySet<string> = new Set([
  "proofread",
  "script_tighten",
  "script_hook",
  "script_spoken",
  "script_dictation",
  "prompter_spoken",
  "prompter_fit",
  "prompter_cues",
]);

export function AiResultPanel({
  scope,
  result,
  originalText,
  candidateIndex,
  candidateCount,
  onSelectCandidate,
  markdown,
  ui,
  routeLabel = null,
  acceptShortcut,
  onStop,
  onRetry,
  onReject,
  onLand,
  onFollowUp,
  onExplain = null,
  fitTarget = null,
  memory = null,
  runningActions = null,
  failureActions = null,
  resultActions,
}: AiResultPanelProps) {
  const { t } = useTranslation("editor-core");
  const outputRef = useRef<HTMLDivElement | null>(null);
  const [draft, setDraft] = useState("");
  const [showOriginal, setShowOriginal] = useState(false);
  const running = result.status === "running";
  const done = result.status === "done";
  const canUseResult = done && result.output.trim().length > 0;
  const failed =
    result.status === "failed" || result.status === "error" || result.status === "cancelled";
  // 逐条差异审阅：校对与视频脚本的四个改稿动作（PRD-19-014：改稿以差异呈现，确认才替换）。
  const reviewByDiff = scope === "selection" && result.action !== null && DIFF_REVIEW_ACTIONS.has(result.action);
  const landings = orderedLandings(scope, result.meta?.suggested_landing ?? null);

  // 校对差异：定稿后一次算好；逐条接受集合默认全选。
  const changes = useMemo<DiffChange[]>(
    () => (reviewByDiff && done ? diffChanges(originalText, result.output) : []),
    [reviewByDiff, done, originalText, result.output],
  );
  const [rejected, setRejected] = useState<ReadonlySet<number>>(new Set());
  /** 最近悬停 / 聚焦的那处变更（解释行跟着它）。 */
  const [focusedChange, setFocusedChange] = useState<number | null>(null);
  type Explanation = { status: "loading" } | { status: "done"; text: string } | { status: "failed" };
  const [explanations, setExplanations] = useState<ReadonlyMap<number, Explanation>>(new Map());
  useEffect(() => {
    setRejected(new Set());
    setShowOriginal(false);
    setFocusedChange(null);
    setExplanations(new Map());
  }, [candidateIndex, result.status]);

  function explain(change: DiffChange) {
    if (!onExplain) {
      return;
    }
    setExplanations((current) => new Map(current).set(change.id, { status: "loading" }));
    void onExplain(change).then(
      (text) => {
        setExplanations((current) => new Map(current).set(change.id, { status: "done", text }));
      },
      () => {
        setExplanations((current) => new Map(current).set(change.id, { status: "failed" }));
      },
    );
  }
  const accepted = useMemo(
    () => new Set(changes.filter((change) => !rejected.has(change.id)).map((change) => change.id)),
    [changes, rejected],
  );
  const landingText = reviewByDiff ? applyChanges(originalText, changes, accepted) : result.output;
  const canLand = canUseResult && !showOriginal && (!reviewByDiff || accepted.size > 0);

  // 按时长压缩：估的是「接受后会写进正文的那一版」，逐条取舍时跟着变。
  const [fitSeconds, setFitSeconds] = useState<number | null>(null);
  useEffect(() => {
    if (!fitTarget || !canUseResult) {
      setFitSeconds(null);
      return;
    }
    let live = true;
    void fitTarget.estimate(landingText).then((seconds) => {
      if (live) {
        setFitSeconds(seconds);
      }
    });
    return () => {
      live = false;
    };
  }, [fitTarget, canUseResult, landingText]);
  const fitOver = fitTarget && fitSeconds !== null ? fitSeconds - fitTarget.seconds : null;

  // 流式输出跟到底：用户看的是「正在写到哪」，不是开头。
  useEffect(() => {
    const element = outputRef.current;
    if (element && running) {
      element.scrollTop = element.scrollHeight;
    }
  }, [result.output, running]);

  function submitFollowUp() {
    const instruction = draft.trim();
    if (!instruction) {
      return;
    }
    setDraft("");
    onFollowUp(instruction);
  }

  function toggleChange(id: number) {
    setRejected((current) => {
      const next = new Set(current);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  }

  const segments = reviewByDiff && done ? diffSegments(originalText, changes) : [];

  return (
    <section className="luna-floating-menu__result" aria-live="polite">
      <div className="luna-floating-menu__result-bar">
        {routeLabel ? <span className="luna-floating-menu__route">{routeLabel}</span> : null}
        {candidateCount > 1 ? (
          <span className="luna-floating-menu__pager" role="group" aria-label={t("floating.result.candidates")}>
            <button
              type="button"
              className="luna-floating-menu__pager-btn"
              aria-label={t("floating.result.prev")}
              disabled={candidateIndex <= 0}
              onClick={() => onSelectCandidate(candidateIndex - 1)}
            >
              <ChevronLeftIcon size={12} />
            </button>
            <span>
              {t("floating.result.candidate", { index: candidateIndex + 1, count: candidateCount })}
            </span>
            <button
              type="button"
              className="luna-floating-menu__pager-btn"
              aria-label={t("floating.result.next")}
              disabled={candidateIndex >= candidateCount - 1}
              onClick={() => onSelectCandidate(candidateIndex + 1)}
            >
              <ChevronRightIcon size={12} />
            </button>
          </span>
        ) : null}
        {canUseResult && !reviewByDiff ? (
          <button
            type="button"
            className="luna-floating-menu__context-toggle"
            aria-pressed={showOriginal}
            onClick={() => setShowOriginal((current) => !current)}
          >
            {t("floating.result.show_original")}
          </button>
        ) : null}
      </div>
      {memory}
      {result.truncatedChars !== null ? (
        <p className="luna-floating-menu__notice" role="status">
          {t("floating.truncated", { count: result.truncatedChars })}
        </p>
      ) : null}
      {running ? (
        <div className="luna-floating-menu__status">
          <span className="luna-floating-menu__spinner" aria-hidden="true" />
          <span>
            {result.chunkProgress && result.chunkProgress.total > 0
              // 逐行填写这一列（T6）与分段摘要共用同一条进度事件，文案按动作分开：这里是第几行，不是第几段摘要。
              ? t(result.action === "table_fill_column" ? "floating.table.fill_progress" : "floating.preflight.progress", {
                  done: Math.min(result.chunkProgress.done + 1, result.chunkProgress.total),
                  total: result.chunkProgress.total,
                })
              : t("floating.status.running")}
          </span>
          <button
            type="button"
            className={`${ui.buttonClassName.secondary} luna-floating-menu__stop`}
            onClick={onStop}
          >
            <StopCircleIcon size={14} />
            {t("floating.action.stop")}
          </button>
          {runningActions}
        </div>
      ) : null}
      {failed ? (
        <p className="luna-floating-menu__status" role="status">
          {t(`floating.status.${result.status}`)}
          {result.message ? `: ${result.message}` : ""}
        </p>
      ) : null}
      {fitTarget && fitSeconds !== null && fitOver !== null ? (
        <p
          className={fitOver > 0 ? "luna-floating-menu__notice" : "luna-floating-menu__fit"}
          role="status"
        >
          {fitOver > 0
            ? t("floating.prompter.fit_over", { secs: fitSeconds, target: fitTarget.seconds, over: fitOver })
            : t("floating.prompter.fit_ok", { secs: fitSeconds, target: fitTarget.seconds })}
        </p>
      ) : null}
      {reviewByDiff && done ? (
        <div className="luna-floating-menu__output luna-floating-menu__diff">
          {changes.length === 0 ? (
            <p className="luna-floating-menu__diff-empty">{t("floating.diff.none")}</p>
          ) : (
            <>
              <p className="luna-floating-menu__diff-summary">
                {t("floating.diff.count", { count: changes.length, accepted: accepted.size })}
                <button
                  type="button"
                  className="luna-floating-menu__diff-all"
                  onClick={() => setRejected(new Set())}
                >
                  {t("floating.diff.accept_all")}
                </button>
                <button
                  type="button"
                  className="luna-floating-menu__diff-all"
                  onClick={() => setRejected(new Set(changes.map((change) => change.id)))}
                >
                  {t("floating.diff.reject_all")}
                </button>
              </p>
              <p className="luna-floating-menu__diff-text">
                {segments.map((segment, i) =>
                  segment.kind === "text" ? (
                    <span key={i}>{segment.text}</span>
                  ) : (
                    <button
                      key={i}
                      type="button"
                      className="luna-floating-menu__diff-change"
                      aria-pressed={!rejected.has(segment.change.id)}
                      title={t("floating.diff.toggle_title")}
                      onMouseEnter={() => setFocusedChange(segment.change.id)}
                      onFocus={() => setFocusedChange(segment.change.id)}
                      onClick={() => toggleChange(segment.change.id)}
                    >
                      {segment.change.original ? <del>{segment.change.original}</del> : null}
                      {segment.change.replacement ? <ins>{segment.change.replacement}</ins> : null}
                    </button>
                  ),
                )}
              </p>
              {focusedChange !== null && changes[focusedChange] ? (
                <p className="luna-floating-menu__diff-explain">
                  <span className="luna-floating-menu__diff-explain-what">
                    {changes[focusedChange].original || "∅"} → {changes[focusedChange].replacement || "∅"}
                  </span>
                  {(() => {
                    const state = explanations.get(focusedChange);
                    if (!onExplain) {
                      return null;
                    }
                    if (!state) {
                      return (
                        <button
                          type="button"
                          className="luna-floating-menu__diff-all"
                          onClick={() => explain(changes[focusedChange])}
                        >
                          {t("floating.diff.explain")}
                        </button>
                      );
                    }
                    if (state.status === "loading") {
                      return <span>{t("floating.diff.explaining")}</span>;
                    }
                    if (state.status === "failed") {
                      return <span>{t("floating.diff.explain_failed")}</span>;
                    }
                    return <span>{state.text}</span>;
                  })()}
                </p>
              ) : null}
            </>
          )}
        </div>
      ) : showOriginal ? (
        <pre className="luna-floating-menu__output luna-floating-menu__output--original">
          {originalText}
        </pre>
      ) : result.output ? (
        <div ref={outputRef} className="luna-floating-menu__output">
          <MarkdownContent host={markdown} content={result.output} streaming={running} />
        </div>
      ) : null}
      {canUseResult ? (
        <>
          <div className="luna-floating-menu__landing">
            {landings.map((landing, index) => (
              <button
                key={landing}
                type="button"
                className={index === 0 ? ui.buttonClassName.primary : ui.buttonClassName.secondary}
                disabled={!canLand}
                title={
                  index === 0
                    ? t("editor.toolbar.labelShortcut", {
                        label: t(`floating.action.${landing}`),
                        shortcut: acceptShortcut,
                      })
                    : undefined
                }
                onClick={() => {
                  onLand(landing, landingText);
                }}
              >
                {t(`floating.action.${landing}`)}
              </button>
            ))}
            {resultActions ? null : (
              <button type="button" className={ui.buttonClassName.secondary} onClick={onRetry}>
                {t("floating.action.retry")}
              </button>
            )}
            <button type="button" className={ui.buttonClassName.secondary} onClick={onReject}>
              {t("floating.action.reject")}
            </button>
          </div>
          {resultActions?.(landingText)}
          <div className="luna-floating-menu__ask">
            <input
              type="text"
              className={`${ui.fieldClassName} luna-floating-menu__input`}
              value={draft}
              placeholder={t("floating.followup_placeholder")}
              aria-label={t("floating.ask_label")}
              onChange={(event) => {
                setDraft(event.target.value);
              }}
              onKeyDown={(event) => {
                if (isImeKeyEvent(event)) return;
                if (event.key === "Enter") {
                  event.preventDefault();
                  submitFollowUp();
                }
              }}
            />
            <button
              type="button"
              className={`${ui.buttonClassName.secondary} luna-floating-menu__send`}
              disabled={!draft.trim()}
              aria-label={t("floating.action.send")}
              onClick={submitFollowUp}
            >
              <SendIcon size={14} />
            </button>
          </div>
        </>
      ) : null}
      {/* 失败，或完成了却一个字都没有（没有可落地的东西）：都给重试 / 丢弃，面板不卡住。 */}
      {failed || (done && !canUseResult) ? (
        <div className="luna-floating-menu__landing">
          {failed ? failureActions : null}
          <button type="button" className={ui.buttonClassName.secondary} onClick={onRetry}>
            {t("floating.action.retry")}
          </button>
          <button type="button" className={ui.buttonClassName.secondary} onClick={onReject}>
            {t("floating.action.reject")}
          </button>
        </div>
      ) : null}
    </section>
  );
}
