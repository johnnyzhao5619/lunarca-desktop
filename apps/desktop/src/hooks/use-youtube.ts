/**
 * YouTube 频道的连接状态（ADR-196、PRD-19-048）：每个窗口一份模块级快照，侧栏与「我的频道」共用。
 *
 * 该不该刷新、能不能联网、数字留多久都由 Rust 定（`youtube_status` / `youtube_refresh`），这里只记下
 * 回来的结果。没有 Google 客户端标识的构建里 `status` 一直是 `null`，入口不出现。
 */

import { createElement, useCallback, useSyncExternalStore, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { commands, events, type YouTubeProblem, type YouTubeStatus } from "../ipc/bindings";
import { useConfirm } from "../components/ConfirmHost";
import { ExternalLink } from "../components/ui/ExternalLink";

/** 卸载「创作」、重置应用时 Rust 说「还连着」的稳定错误码。 */
const STILL_CONNECTED = "YOUTUBE_STILL_CONNECTED";
/** YouTube 开发者政策指定的那一页：在这里撤销应用的授权。 */
const GOOGLE_SECURITY_URL = "https://security.google.com/settings/security/permissions";

export interface YouTubeState {
  status: YouTubeStatus | null;
  /** 上一次刷新没成的原因。 */
  problem: YouTubeProblem | null;
  refreshing: boolean;
}

let state: YouTubeState = { status: null, problem: null, refreshing: false };
const listeners = new Set<() => void>();
let unlisten: Promise<() => void> | null = null;

function publish(next: Partial<YouTubeState>) {
  state = { ...state, ...next };
  for (const listener of listeners) listener();
}

export async function reloadYouTube(): Promise<YouTubeStatus | null> {
  const status = await commands.youtubeStatus();
  publish({ status });
  return status;
}

/** 取一次最新的数字；已经在取就不再取。状态与原因一起换，界面不会看到「断开了却没说为什么」那一拍。 */
export async function refreshYouTube(): Promise<YouTubeProblem | null> {
  if (state.refreshing) return null;
  publish({ refreshing: true });
  const reply = await commands.youtubeRefresh();
  const status = await commands.youtubeStatus();
  const problem: YouTubeProblem | null = reply.status === "ok" ? reply.data.problem : { kind: "failed" };
  publish({ status, refreshing: false, problem });
  return problem;
}

/** 连上或断开之后：上一次的问题不再成立。 */
export async function settleYouTube(): Promise<void> {
  publish({ status: await commands.youtubeStatus(), problem: null });
}

function subscribe(onChange: () => void): () => void {
  listeners.add(onChange);
  if (unlisten === null) {
    void reloadYouTube();
    unlisten = events.settingsChanged.listen((event) => {
      if (event.payload.key === "privacy.strict_local") void reloadYouTube();
    });
  }
  return () => {
    listeners.delete(onChange);
    if (listeners.size === 0 && unlisten !== null) {
      void unlisten.then((dispose) => dispose());
      unlisten = null;
    }
  };
}

export function useYouTube(): YouTubeState {
  return useSyncExternalStore(subscribe, () => state);
}

/** `later` = 撤销送不到，用户选了以后再断开：什么都没变。 */
export type YouTubeLeave = "done" | "later" | "failed";

/** 断开：先撤销授权再删本机的；送不到时由用户决定。 */
export function useDisconnectYouTube(): () => Promise<YouTubeLeave> {
  const { t } = useTranslation("workspace");
  const confirm = useConfirm();
  return useCallback(async () => {
    let result = await commands.youtubeDisconnect(false);
    if (result === "unreachable") {
      const now = await confirm({
        title: t("creator.youtube.unreachable.title"),
        description: t("creator.youtube.unreachable.description"),
        content: createElement(
          "p",
          null,
          createElement(ExternalLink, { href: GOOGLE_SECURITY_URL, label: t("creator.youtube.unreachable.page") }),
        ),
        confirmLabel: t("creator.youtube.unreachable.now"),
        cancelLabel: t("creator.youtube.unreachable.later"),
      });
      if (!now) return "later";
      result = await commands.youtubeDisconnect(true);
    }
    await settleYouTube();
    return result === "done" ? "done" : "failed";
  }, [confirm, t]);
}

/** 卸载「创作」、重置应用的确认框里多说的一句；没连着就没有。 */
export function useYouTubeLeaveNote(): ReactNode {
  const { t } = useTranslation("workspace");
  const { status } = useYouTube();
  return status?.connected ? createElement("p", null, t("creator.youtube.leave.first")) : undefined;
}

type Outcome = { status: "ok"; data: unknown } | { status: "error"; error: string };

/**
 * 做一件要先断开 YouTube 才能做的事（卸载「创作」、重置应用）：Rust 说还连着，就断开后再做一次。
 * `cancelled` = 用户选了以后再断开，那件事也就不做了。
 */
export function useAfterYouTube(): (work: () => Promise<Outcome>) => Promise<Outcome | "cancelled"> {
  const { t } = useTranslation("workspace");
  const disconnect = useDisconnectYouTube();
  return useCallback(
    async (work) => {
      const first = await work();
      if (first.status === "ok" || first.error !== STILL_CONNECTED) return first;
      const left = await disconnect();
      if (left === "later") return "cancelled";
      return left === "done" ? work() : { status: "error", error: t("creator.youtube.leave.failed") };
    },
    [disconnect, t],
  );
}
