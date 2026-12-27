/**
 * 工作区底栏上那几颗**自带订阅**的指示（PRD-07-045）。
 *
 * **高频订阅住在渲染它的叶子里，不在工作区根**（2026-10-15 真机卡顿）：同步每一轮发好几次总览、
 * 录音计时每秒走一格、索引扫描逐批报进度；放在 `WorkspaceApp` 里，每一拍都会把编辑器、回放、
 * 知识库页整个重渲染一遍。
 *
 * 前端零业务（ADR-003）：判定与投影仍是 Rust 快照 + 各自的纯函数，这里只取数、订阅、渲染。
 */

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "../ipc/bindings";
import { BellIcon, CloseIcon } from "@lunarca/editor-core/Icon";
import { IconButton } from "../components/ui/IconButton";
import { useIndexStatus } from "../hooks/use-index-status";
import { useSyncOverviewSelector } from "../hooks/use-sync-overview";
import { useNotificationUnread } from "../features/notifications/use-notification-unread";
import {
  projectStatusBarSync,
  type StatusBarSyncKind,
  type StatusBarSyncProjection,
} from "../features/workspace/statusbar-sync-status";
import {
  recordingIndicatorElapsedMs,
  type RecordingIndicator,
} from "../features/workspace/recording-indicator";
import { formatClock } from "../lib/format-duration";
import { goTo } from "../lib/navigate";
import { DELETION_ROUTE } from "../features/account/AccountData";

/**
 * 点同步指示去哪：正在注销去注销进度（TDD-18 §4.4）；有冲突去打开着的库里第一篇冲突副本（先挑
 * Lunarca 自己留的）；其余、以及副本不在这个库里时，去账户页「云同步」一节。
 */
async function openSyncState(kind: StatusBarSyncKind) {
  if (kind === "account_erasing") return goTo(DELETION_ROUTE);
  if (kind === "conflicts") {
    const result = await commands.conflictCopies();
    const copies = result.status === "ok" ? result.data : [];
    const first = copies.find((copy) => copy.kind === "lunarca") ?? copies[0];
    if (first) return goTo(`notes://${first.path}`);
  }
  goTo("settings://account/sync");
}

/**
 * 「录音中 · 计时」（B2，PRD-07-045 / PRD-04-003）。
 *
 * 录音状态的**转移**由宿主订阅（活动栏也要据此让「录音」那格在场），每秒走的那只钟只属于
 * 这颗按钮：录音中每秒推进；暂停 / 停止中冻结（纯渲染时钟，判定在 recording-indicator.ts）。
 * 点它回到录音面板，而不是录音列表——面板才是现场。
 */
export function StatusBarRecording({ indicator }: { indicator: RecordingIndicator | null }) {
  const { t } = useTranslation("workspace");
  const [clock, setClock] = useState(() => Date.now());
  useEffect(() => {
    if (indicator?.status !== "recording") return;
    setClock(Date.now());
    const timer = window.setInterval(() => setClock(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [indicator]);
  if (!indicator) {
    return null;
  }
  const label = t(
    indicator.status === "paused"
      ? "statusbar.recordingPaused"
      : indicator.status === "stopping"
        ? "statusbar.recordingStopping"
        : "statusbar.recordingElapsed",
    { time: formatClock(recordingIndicatorElapsedMs(indicator, clock)) },
  );
  return (
    <button
      type="button"
      className="luna-workspace__statusbar-recording"
      data-recording="true"
      aria-label={label}
      onClick={() => void commands.recordingShowHud(false)}
    >
      <span aria-hidden="true" className="luna-pulse-dot">
        ⏺
      </span>
      <span>{label}</span>
    </button>
  );
}

/**
 * 状态栏左侧那句话：索引扫描中报进度（PRD-06-004 ④），否则是宿主的状态文案。
 *
 * 单行、放不下就省略（整句在 title 里）：状态栏行高固定，长报错折行会溢进主区、把右侧各项
 * 挤成竖排（E2 抽样 2026-10-06，960 宽 150% 字号）。
 */
export function StatusBarMessage({ status }: { status: string }) {
  const { t } = useTranslation("workspace");
  // 增量扫描只数变了的篇；什么都没变时为 null，状态栏不闪一下。
  const indexStatus = useIndexStatus();
  const message = indexStatus
    ? t("status.indexing", { indexed: indexStatus.indexed, total: indexStatus.total })
    : status;
  return (
    <>
      <span className="luna-workspace__statusbar-message" title={message || undefined}>
        {message}
      </span>
      {/* 取消后已处理的部分有效，下次打开库接着比对（PRD-06-004 ②）。 */}
      {indexStatus ? (
        <IconButton
          label={t("status.cancelIndexing")}
          icon={<CloseIcon size={12} />}
          onClick={() => void commands.cancelVaultScan()}
        />
      ) : null}
    </>
  );
}

function sameSyncProjection(previous: StatusBarSyncProjection, next: StatusBarSyncProjection) {
  return previous.kind === next.kind && previous.count === next.count && previous.drive === next.drive;
}

/**
 * 同步只在**要用户处理**时占底栏（待确认删除、待解锁、冲突、出错、别的同步盘也在同步……），点它去能处理的地方
 * （[`openSyncState`]）；正常同步、暂停与离线都不说。
 *
 * 只订聚合出来的那一个状态：一轮同步里每库的阶段、字节数、完成时刻会变好几次，而底栏只在
 * 「该说哪一句」变了时才需要重渲染。
 */
export function StatusBarSync() {
  const { t } = useTranslation("workspace");
  const sync = useSyncOverviewSelector(projectStatusBarSync, sameSyncProjection);
  if (sync.kind === "hidden") {
    return null;
  }
  const count = sync.count;
  const label = (() => {
    switch (sync.kind) {
      case "awaiting_confirmation":
        return count > 0
          ? t("statusbar.sync.awaitingConfirmation", { count })
          : t("statusbar.sync.awaitingConfirmationEmpty");
      case "locked":
        return t("statusbar.sync.locked");
      case "unavailable":
        return t("statusbar.sync.unavailable");
      case "read_only":
        return t("statusbar.sync.readOnly");
      case "account_frozen":
        return t("statusbar.sync.accountFrozen");
      case "account_erasing":
        return t("statusbar.sync.accountErasing");
      case "error":
        return t("statusbar.sync.error");
      case "conflicts":
        return t("statusbar.sync.conflicts", { count });
      case "sync_drive":
        return t("statusbar.sync.drive", { drive: sync.drive });
    }
  })();
  return (
    <button
      type="button"
      className="luna-workspace__statusbar-sync-btn"
      title={t("statusbar.sync.title")}
      onClick={() => void openSyncState(sync.kind)}
    >
      {label}
    </button>
  );
}

/** 状态栏铃铛：未读通知数只在这里表达（PRD-07-002b），点它打开通知抽屉。 */
export function StatusBarNotifications() {
  const { t } = useTranslation("workspace");
  const unread = useNotificationUnread();
  return (
    <button
      type="button"
      className="luna-workspace__statusbar-notification-btn"
      data-unread={unread > 0}
      // 它打开的是一扇模态抽屉，读屏该在按下之前就知道（PRD-15-064）。
      // 刻意**不给** `aria-expanded`：抽屉的开合状态不在这里，硬把它拎过来会多出
      // 一份必然与宿主分叉的镜像；而"再点一次关掉"由遮罩承担，不经这颗按钮。
      aria-haspopup="dialog"
      title={t("statusbar.notifications", { count: unread })}
      onClick={() => {
        goTo("notifications://");
      }}
    >
      <BellIcon size={13} />
      {unread > 0 && <span>{unread}</span>}
    </button>
  );
}
