/**
 * 统一处理队列面板（右上角弹出，PRD-04-032/055）。
 *
 * 三段（PRD-04-055 三段修订，2026-09-07）：
 * - **进行中**：运行项显进度条且**可取消**（一路传播到引擎 abort，PRD-05-010）；
 *   排队项显示位次，可上/下调序、可移除；
 * - **未成功**：失败 / 取消项，原因**完整可读**（两行截断、悬停全文），可重试、可逐条移除，
 *   段级「清除未成功」须二次确认；
 * - **已完成**：「打开」跳转对应笔记，「清除已完成」只清本段。
 *
 * 此前只有「进行中 / 已完成」两段，失败项归在「已完成」标题下、原因被 45% 宽 + `nowrap`
 * 截成「任务未能完成。请检查所…」、悬停看到的是诊断码而非人话；「清除已完成」连待重试的
 * 失败一并抹掉（真机 2026-09-07）。
 *
 * 纯展示 + 动作回调；队列状态由后端 `processing://queue` 事件驱动（ADR-003 前端零业务）。
 * Esc / 点外关闭 / 焦点归还由状态栏入口 `ProcessingQueueEntry` 在锚点上用 `useDialogBehavior` 统一给
 * （入口按钮与面板同在锚点内，点入口不算「点到外面」）；本组件只暴露根元素供初始焦点落位。
 */
import { forwardRef } from "react";
import { useTranslation } from "react-i18next";
import type { FolderImportDto, ProcTaskDto } from "../../ipc/bindings";
import {
  ArrowClockwiseIcon,
  CheckIcon,
  ChevronDownIcon,
  ChevronUpIcon,
  CloseIcon,
  TrashIcon,
} from "@lunarca/editor-core/Icon";
import { AiGate } from "../../components/AiGate";
import { useConfirm } from "../../components/ConfirmHost";
import { IconButton } from "../../components/ui/IconButton";
import { HudActionMenu, type HudActionMenuItem } from "../../components/ui/HudActionMenu";
import { FolderImportRow } from "./FolderImportRow";
import { ProcessingProgress } from "./ProcessingProgress";
import {
  isTaskActive,
  isTaskDone,
  isTaskRetryable as retryable,
  isTaskUnsuccessful,
  procKindLabel,
  procServerQueueLabel,
  procServerQueueTierHint,
} from "./processing-labels";
import { useAiGap } from "../../hooks/use-ai-gap";
import { useFailureGuidance } from "../../hooks/use-failure-guidance";
import { isTaskAiMissing, taskFailureText } from "../../lib/task-failure";
import { goTo } from "../../lib/navigate";
import { Tabs } from "../../components/ui/Tabs";
import { ExecutionHistory } from "../usage/ExecutionHistory";
import { EmptyState } from "../../components/ui/EmptyState";

/** 面板的两面：此刻的任务，和跑过的记录。 */
export type QueueView = "now" | "history";

export interface ProcessingQueuePanelProps {
  view: QueueView;
  onViewChange: (view: QueueView) => void;
  items: ProcTaskDto[];
  /** 每次文件夹导入的账，最近的在前；`null` = 还没取到。 */
  folderImports: FolderImportDto[] | null;
  onReorder: (id: string, up: boolean) => void;
  /** 移除排队项或未成功项（运行中 / 已完成不可移除，由 Rust 把关）。 */
  onRemove: (id: string) => void;
  /** 中断运行中的任务（PRD-05-010）。 */
  onCancel: (id: string) => void;
  /** 重跑失败 / 已取消的任务（PRD-05-010）。 */
  onRetry: (id: string) => void;
  /** 因本机忙等着的这一件改由云端现在就做。 */
  onUseCloud: (id: string) => void;
  /** 停下一次文件夹导入（还没做的都不做了）。 */
  onStopFolder: (id: number) => void;
  /** 清走「已完成」段（只清成功项）。 */
  onClearDone: () => void;
  /** 清走「未成功」段（失败 / 取消）。二次确认由本面板发起。 */
  onClearUnsuccessful: () => void;
  onSelectNote: (noteRel: string) => void;
  onClose: () => void;
}

/**
 * 等云端额度的那一行能做什么。二次翻译不改在本机做（ADR-193 ③），装本地模型帮不上它，
 * 给与失败卡同一处判定的去处；其余的装好本地模型就能接着做。
 */
function QuotaHoldAction({ kind }: { kind: string }) {
  const { t } = useTranslation(["workspace", "common"]);
  const fix = useFailureGuidance(kind === "translate" ? "QUOTA_EXHAUSTED" : null);
  return (
    <button
      type="button"
      className="luna-btn luna-btn--secondary luna-btn--sm"
      onClick={() => goTo(fix?.route ?? "settings://ai/models")}
    >
      {fix ? t(fix.labelKey) : t("processing.prepareLocalModel")}
    </button>
  );
}

export const ProcessingQueuePanel = forwardRef<HTMLDivElement, ProcessingQueuePanelProps>(
  function ProcessingQueuePanel(
    {
      view,
      onViewChange,
      items,
      folderImports,
      onReorder,
      onRemove,
      onCancel,
      onRetry,
      onUseCloud,
      onStopFolder,
      onClearDone,
      onClearUnsuccessful,
      onSelectNote,
      onClose,
    },
    ref,
  ) {
    const { t } = useTranslation("workspace");
    // 抓取失败的人话在 `transcribe` 命名空间（文案归功能域）。
    const { t: tTranscribe } = useTranslation("transcribe");
    const ask = useConfirm();
    const active = items.filter(isTaskActive);
    const unsuccessful = items.filter(isTaskUnsuccessful);
    const done = items.filter(isTaskDone);
    const chatGap = useAiGap();
    const translateGap = useAiGap("translate");
    const gapOf = (task: ProcTaskDto) => (task.kind === "translate" ? translateGap : chatGap);
    /** 去处只摆在一行上：补一次，几行都能重试。先摆单独一行的，文件夹名下的要展开才看得见。 */
    const missingAi = unsuccessful.filter(
      (task) =>
        retryable(task) && task.status.state === "failed" && isTaskAiMissing(task.status.data.code) && gapOf(task),
    );
    const gated = missingAi.find((task) => task.folder_import === null) ?? missingAi[0];
    const queuedIds = active.filter((it) => it.status.state === "queued").map((it) => it.id);

    async function clearUnsuccessful() {
      // 不可撤销且清的是「还打算重试」的东西，故二次确认（与通知历史「清空」同口径）。
      const ok = await ask({
        title: t("processing.clearUnsuccessfulConfirm.title"),
        description: t("processing.clearUnsuccessfulConfirm.description"),
        confirmLabel: t("processing.clearUnsuccessful"),
        destructive: true,
      });
      if (!ok) return;
      onClearUnsuccessful();
    }

    /** 任务类型胶囊 + 名称 + 执行者徽标：三段共用的行首。 */
    function identity(item: ProcTaskDto) {
      return (
        <>
          <span className="luna-proc-queue__kind">{procKindLabel(item.kind, t)}</span>
          <span className="luna-proc-queue__item-name" title={item.label}>
            {item.label}
          </span>
          {/* 谁跑的（PRD-17-033）。`null` = 本机——不给本机加徽标：
              本地是默认路径，给它标记会让「没标记」反而变得可疑。
              `leaves_deployment` 由 Rust 判定（ADR-003），前端不按
              kind 字符串自己推「未知算不算离开」。 */}
          {item.executed_by && (
            <span
              className="luna-proc-queue__executor"
              data-leaves={item.executed_by.leaves_deployment}
              title={t("processing.executor.detail", {
                name: item.executed_by.display_name,
                model: item.executed_by.model,
              })}
            >
              {t(`processing.executor.${item.executed_by.kind}`)}
            </span>
          )}
        </>
      );
    }

    /** 逐条移除（未成功项的那一枚；排队项的移除在行菜单里）。 */
    function removeButton(item: ProcTaskDto) {
      return (
        <IconButton
          density="sm"
          className="luna-proc-queue__remove"
          label={t("processing.remove")}
          icon={<TrashIcon size={13} />}
          onClick={() => onRemove(item.id)}
        />
      );
    }

    /** 排着或正在做的一件。 */
    function activeRow(item: ProcTaskDto) {
      const queuedPos = queuedIds.indexOf(item.id);
      return (
        <li
          key={item.id}
          className="luna-proc-queue__item"
          data-state={item.status.state}
        >
          <div className="luna-proc-queue__item-row">
            {identity(item)}
            {item.status.state === "queued" && (
              <span className="luna-proc-queue__item-status">
                {item.held === null
                  ? t("processing.queuedPosition", { position: queuedPos + 1 })
                  : t(`processing.held.${item.held}`)}
              </span>
            )}
            <span className="luna-proc-queue__item-actions">
              {item.status.state === "running" && (
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => onCancel(item.id)}
                >
                  {t("processing.cancel")}
                </button>
              )}
              {item.held === "quota" && <QuotaHoldAction kind={item.kind} />}
              {item.held === "busy" && (
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => onUseCloud(item.id)}
                >
                  {t("processing.useCloudNow")}
                </button>
              )}
              {/* 排队项的三个动作（上移 / 下移 / 移除）收进行菜单（ADR-137 H8：每行只露
                  一个主动作）。上 / 下各一枚**不同**字形：此前两枚都是向下的 chevron，
                  上移靠 CSS 旋转 180° 区分——关闭变换或强制配色下两枚一样。 */}
              {item.status.state === "queued" && (
                <HudActionMenu
                  label={t("processing.reorder")}
                  density="sm"
                  side="bottom"
                  items={[
                    {
                      id: "up",
                      label: t("processing.moveUp"),
                      icon: <ChevronUpIcon size={13} />,
                      disabled: queuedPos <= 0,
                      onSelect: () => onReorder(item.id, true),
                    },
                    {
                      id: "down",
                      label: t("processing.moveDown"),
                      icon: <ChevronDownIcon size={13} />,
                      disabled: queuedPos >= queuedIds.length - 1,
                      onSelect: () => onReorder(item.id, false),
                    },
                    {
                      id: "remove",
                      label: t("processing.remove"),
                      icon: <TrashIcon size={13} />,
                      tone: "danger",
                      onSelect: () => onRemove(item.id),
                    },
                  ]}
                />
              )}
            </span>
          </div>
          {/* 服务端队列里的排位（ADR-049 ⑧）。位次恒在，等待区间可缺——
              服务端还没跑过任何一件时给不出样本，那时只报位次。
              档位的解释挂在 title 上：它回答「为什么我排在后面」。 */}
          {procServerQueueLabel(item, t) !== null && (
            <p
              className="luna-proc-queue__server-queue"
              title={procServerQueueTierHint(item, t)}
            >
              {procServerQueueLabel(item, t)}
            </p>
          )}
          {/* 第二行只写阶段与计数：类型已在行首胶囊里，重复一遍是噪声。 */}
          {item.status.state === "running" && (
            <ProcessingProgress task={item} label="phase" />
          )}
        </li>
      );
    }

    /** 失败或取消的一件。 */
    function unsuccessfulRow(item: ProcTaskDto) {
      const reason =
        item.status.state === "failed"
          ? taskFailureText(item.status.data.code, tTranscribe)
          : null;
      const aiGap = item === gated ? gapOf(item) : null;
      return (
        <li
          key={item.id}
          className="luna-proc-queue__item"
          data-state={item.status.state}
        >
          <div className="luna-proc-queue__item-row">
            <span className="luna-proc-queue__item-icon">
              <CloseIcon size={13} />
            </span>
            {identity(item)}
            {item.status.state === "cancelled" && (
              <span className="luna-proc-queue__item-status">
                {t("processing.cancelled")}
              </span>
            )}
            {/* 上次会话回填的历史（PRD-04-062）：说清它是历史，且没有重试。 */}
            {item.restored && (
              <span className="luna-proc-queue__item-status">
                {t("processing.previousSession")}
              </span>
            )}
            <span className="luna-proc-queue__item-actions">
              {/* 「重试」只在**原样重跑可能成功**时出现——判据由 Rust 按错误码
                  下发（站点已下架 / 区域限制 / 登录墙 / 直播重试只会重复失败，
                  给一个注定失败的按钮比不给更糟，PRD-05-006）。取消恒可重试。 */}
              {retryable(item) && (
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => onRetry(item.id)}
                >
                  <ArrowClockwiseIcon size={13} />
                  {/* 这次失败已经计过一次费（结果取不回）：后果写在按钮上，而不是只留在
                      可能被截断的原因里（C32）。判据由 Rust 下发。 */}
                  <span>
                    {item.status.state === "failed" &&
                    item.status.data.retry_charges_again
                      ? t("processing.retryCharged")
                      : t("processing.retry")}
                  </span>
                </button>
              )}
              {removeButton(item)}
            </span>
          </div>
          {/* 失败原因**完整可读**：两行截断、悬停全文；诊断码另置小字供排障，
              不再塞进 title（那让悬停看到的是 `DISTILL_JOB: QUOTA_EXHAUSTED`）。 */}
          {reason !== null && item.status.state === "failed" && (
            <p className="luna-proc-queue__reason" title={reason}>
              {reason}{" "}
              <code className="luna-proc-queue__code">
                {item.status.data.code.replace(`: ${reason}`, "")}
              </code>
            </p>
          )}
          {aiGap && <AiGate gap={aiGap} primary={false} small />}
        </li>
      );
    }

    /** 做完的一件。 */
    function doneRow(item: ProcTaskDto) {
      const noteRel = item.status.state === "done" ? item.status.data.note_rel : null;
      const awaiting =
        item.status.state === "done" ? item.status.data.awaiting_review : 0;
      return (
        <li
          key={item.id}
          className="luna-proc-queue__item"
          data-state={item.status.state}
        >
          <div className="luna-proc-queue__item-row">
            <span className="luna-proc-queue__item-icon">
              <CheckIcon size={13} />
            </span>
            {identity(item)}
            <span className="luna-proc-queue__item-status">
              {/* 「完成」在这条队列上有两种意思：东西写好了，或者建议算好了
                  等你确认（归入的建议档）。Rust 用 `awaiting_review` 分开它们
                  ——前端只渲染，不重判（ADR-003）。真机 2026-08-31：用户连点五次
                  「立即归入」看到五条绿勾，而主题页一个字节都没动。 */}
              {awaiting > 0
                ? t("processing.awaitingReview", { count: awaiting })
                : t("processing.done")}
            </span>
            {/* 「打开」是一枚真按钮，键盘可达；此前整行 `li` 挂 onClick，Tab 到不了。 */}
            {noteRel !== null && (
              <span className="luna-proc-queue__item-actions">
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => onSelectNote(noteRel)}
                >
                  {t("processing.open")}
                </button>
              </span>
            )}
          </div>
          {item.asr_model_fallback && (
            <p className="luna-proc-queue__reason">{t("processing.modelFallback")}</p>
          )}
        </li>
      );
    }

    const taskRow = (item: ProcTaskDto) =>
      isTaskActive(item) ? activeRow(item) : isTaskUnsuccessful(item) ? unsuccessfulRow(item) : doneRow(item);

    // 一次文件夹导入收成一行（PRD-06-065）：名下的任务不再各占一行。账只留最近几次，更早的照旧一份一行。
    const folders = (folderImports ?? [])
      .map((item) => ({ item, tasks: items.filter((task) => task.folder_import === item.id) }))
      .filter(({ tasks }) => tasks.length > 0);
    const loose = (task: ProcTaskDto) =>
      task.folder_import === null ||
      (folderImports !== null && !folderImports.some((item) => item.id === task.folder_import));
    const ended = folders.filter(({ item }) => item.pending === 0);
    const hasUnsuccessful = ({ tasks }: (typeof folders)[number]) => tasks.some(isTaskUnsuccessful);
    const sections = [
      {
        title: t("processing.active"),
        folders: folders.filter(({ item }) => item.pending > 0),
        rows: active.filter(loose),
      },
      { title: t("processing.unsuccessful"), folders: ended.filter(hasUnsuccessful), rows: unsuccessful.filter(loose) },
      { title: t("processing.doneSection"), folders: ended.filter((folder) => !hasUnsuccessful(folder)), rows: done.filter(loose) },
    ].filter((section) => section.folders.length + section.rows.length > 0);
    const recent = (folderImports ?? []).filter((item) => item.pending === 0);

    const headerMenu: HudActionMenuItem[] = [
      ...(done.length > 0
        ? [
            {
              id: "clear-done",
              label: t("processing.clearDone"),
              onSelect: onClearDone,
            },
          ]
        : []),
      ...(unsuccessful.length > 0
        ? [
            {
              id: "clear-unsuccessful",
              label: t("processing.clearUnsuccessful"),
              tone: "danger" as const,
              onSelect: () => void clearUnsuccessful(),
            },
          ]
        : []),
    ];

    return (
      <div
        ref={ref}
        className="luna-proc-queue"
        role="dialog"
        aria-label={t("processing.title")}
        tabIndex={-1}
      >
        <header className="luna-proc-queue__header">
          <Tabs<QueueView>
            label={t("processing.title")}
            idPrefix="luna-proc-queue-tab"
            panelId="luna-proc-queue-panel"
            value={view}
            tabs={[
              { id: "now", label: t("processing.view.now") },
              { id: "history", label: t("processing.view.history") },
            ]}
            onChange={onViewChange}
          />
          <div className="luna-proc-queue__header-actions">
            {/* 两枚「清除」是低频整理动作，收进「⋯」（ADR-137 H8）：此前它们与关闭并排、
                比任何一行的动作都显眼。「清除未成功」不可撤销，菜单里标危险色并仍二次确认。 */}
            {view === "now" && headerMenu.length > 0 ? (
              <HudActionMenu
                label={t("processing.more")}
                density="sm"
                side="bottom"
                items={headerMenu}
              />
            ) : null}
            <IconButton
              density="sm"
              label={t("processing.close")}
              icon={<CloseIcon size={14} />}
              onClick={onClose}
            />
          </div>
        </header>

        <div
          id="luna-proc-queue-panel"
          role="tabpanel"
          aria-labelledby={`luna-proc-queue-tab-${view}`}
        >
        {view === "history" ? (
          <>
            {recent.length > 0 && (
              <section className="luna-proc-queue__section">
                <h4 className="luna-proc-queue__section-title">{t("folderImport.recent")}</h4>
                <ul className="luna-proc-queue__list">
                  {recent.map((item) => (
                    <FolderImportRow key={item.id} item={item} />
                  ))}
                </ul>
              </section>
            )}
            <ExecutionHistory />
          </>
        ) : items.length === 0 ? (
          <EmptyState title={t("processing.empty")} />
        ) : (
          <div className="luna-proc-queue__body">
            {sections.map((section) => (
              <section key={section.title} className="luna-proc-queue__section">
                <h4 className="luna-proc-queue__section-title">{section.title}</h4>
                <ul className="luna-proc-queue__list">
                  {section.folders.map(({ item, tasks }) => (
                    <FolderImportRow
                      key={`folder:${item.id}`}
                      item={item}
                      tasks={tasks}
                      renderTask={taskRow}
                      onStop={onStopFolder}
                    />
                  ))}
                  {section.rows.map(taskRow)}
                </ul>
              </section>
            ))}
          </div>
        )}
        </div>
      </div>
    );
  },
);
