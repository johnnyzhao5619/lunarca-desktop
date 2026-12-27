// @vitest-environment happy-dom
/**
 * YouTube 频道的界面（PRD-19-048、PRD-19-027）：连接对话框的每一步、「我的频道」照给的显示（没给的写「—」）、
 * 没刷新成时留着旧数字并说明、断开送不到时由用户决定、卸载前先断开。
 */

import { createElement, type ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ProjectCardDto, YouTubeChannel, YouTubeProblem, YouTubeStatus, YouTubeVideo } from "../../ipc/bindings";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { YouTubeChannelPage } from "./YouTubeChannelPage";
import { YouTubeConnectDialog } from "./YouTubeConnectDialog";
import { settleYouTube, useAfterYouTube } from "../../hooks/use-youtube";
import workspaceSource from "../../app/WorkspaceApp.tsx?raw";
import { formatDayTime } from "../../lib/format-datetime";

const y = (key: string, args?: Record<string, unknown>) => t(`workspace:creator.youtube.${key}`, args);

const video = (id: string, title: string, extra: Partial<YouTubeVideo> = {}): YouTubeVideo => ({
  id,
  url: `https://www.youtube.com/watch?v=${id}`,
  title,
  visibility: "public",
  published_ms: Date.UTC(2026, 11, 18, 12),
  views: 8412,
  likes: 623,
  comments: 57,
  avg_view_seconds: 192,
  avg_view_percent: 61.2,
  ...extra,
});

const CHANNEL: YouTubeChannel = {
  fetched_ms: Date.now(),
  id: "UC1",
  url: "https://www.youtube.com/channel/UC1",
  title: "周五剪片",
  subscribers: 12800,
  views: 1284306,
  video_count: 46,
  watch_time: true,
  videos: [
    video("a", "八秒看完的周报怎么写"),
    video("b", "没拍好的那条", { visibility: "private", views: 2, comments: null, avg_view_seconds: null, avg_view_percent: null }),
  ],
};

const connected = (extra: Partial<YouTubeStatus> = {}): YouTubeStatus => ({
  strict_local: false,
  connected: true,
  channel: CHANNEL,
  due: false,
  ...extra,
});
const DISCONNECTED: YouTubeStatus = { strict_local: false, connected: false, channel: null, due: false };

const wrap = (child: ReactElement) =>
  render(withI18n(createElement(ConfirmHost, null, createElement(ContextMenuHost, null, child))));

const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

beforeEach(async () => {
  resetBindingsDouble();
  setCommandReply("youtubeStatus", DISCONNECTED);
  setCommandReply("youtubeCancelConnect", null);
  await settleYouTube();
});
afterEach(cleanup);

describe("连接对话框", () => {
  function open(channels?: { id: string; title: string }[]) {
    const props = { onConnected: vi.fn(), onClose: vi.fn() };
    wrap(createElement(YouTubeConnectDialog, { channels, ...props }));
    return props;
  }

  it("先说清读什么、不做什么；同意后连上", async () => {
    setCommandReply("youtubeConnect", { status: "ok", data: { kind: "connected" } });
    const props = open();
    for (const line of ["reads", "untouched", "stays", "consent"]) {
      expect(screen.getByText(y(`connect.${line}`))).toBeTruthy();
    }
    expect(commandMock("youtubeConnect")).not.toHaveBeenCalled();
    click(y("connect.continue"));
    await waitFor(() => expect(props.onConnected).toHaveBeenCalled());
  });

  it("等待时可以重新打开浏览器；取消后迟来的结果不再理会", async () => {
    let finish: (value: unknown) => void = () => {};
    setCommandReply("youtubeConnect", () => new Promise((resolve) => (finish = resolve)));
    const props = open();
    click(y("connect.continue"));
    expect(screen.getByText(y("connect.waitingHint"))).toBeTruthy();
    click(y("connect.reopen"));
    expect(commandMock("youtubeReopenBrowser")).toHaveBeenCalled();
    click(t("common:action.cancel"));
    expect(commandMock("youtubeCancelConnect")).toHaveBeenCalled();
    expect(props.onClose).toHaveBeenCalledTimes(1);
    cleanup();
    await act(async () => finish({ status: "ok", data: { kind: "connected" } }));
    expect(props.onConnected).not.toHaveBeenCalled();
  });

  it("在 Google 那边拒绝了就当没连过，对话框关掉", async () => {
    setCommandReply("youtubeConnect", { status: "ok", data: { kind: "cancelled" } });
    const props = open();
    click(y("connect.continue"));
    await waitFor(() => expect(props.onClose).toHaveBeenCalled());
  });

  it("没连上：回到第一步并说一句", async () => {
    setCommandReply("youtubeConnect", { status: "ok", data: { kind: "failed", problem: { kind: "failed" } } });
    open();
    click(y("connect.continue"));
    expect(await screen.findByText(y("connect.failed"))).toBeTruthy();
    expect(screen.getByRole("button", { name: y("connect.continue") })).toBeTruthy();
  });

  it("今天的额度用完了：说什么时候恢复，不叫人白试一次", async () => {
    const resumes_ms = Date.now();
    setCommandReply("youtubeConnect", {
      status: "ok",
      data: { kind: "failed", problem: { kind: "quota", resumes_ms } },
    });
    open();
    click(y("connect.continue"));
    const when = formatDayTime(resumes_ms, Date.now(), "zh-CN");
    expect(await screen.findByText(y("problem.quota", { when }))).toBeTruthy();
    expect(screen.queryByText(y("connect.failed"))).toBeNull();
  });

  it("重新认频道没成：关掉，让页面上那句「选频道…」留着，不回到授权第一步", async () => {
    setCommandReply("youtubeChooseChannel", { status: "ok", data: { kind: "failed", problem: { kind: "failed" } } });
    const onClose = vi.fn();
    wrap(createElement(YouTubeConnectDialog, { channels: [{ id: "UC1", title: "周五剪片" }], onConnected: vi.fn(), onClose }));
    click(y("connect.pick"));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it("换到别的空间对话框也还在：不会丢下还在等的授权", () => {
    expect(workspaceSource).toMatch(/\{youtubeDialog !== null \?/u);
  });

  it("有几个频道时问一句，连选中的那个", async () => {
    setCommandReply("youtubeConnect", {
      status: "ok",
      data: { kind: "choose", channels: [{ id: "UC1", title: "周五剪片" }, { id: "UC2", title: "花絮" }] },
    });
    setCommandReply("youtubeChooseChannel", { status: "ok", data: { kind: "connected" } });
    const props = open();
    click(y("connect.continue"));
    fireEvent.click(await screen.findByRole("radio", { name: "花絮" }));
    click(y("connect.pick"));
    await waitFor(() => expect(props.onConnected).toHaveBeenCalled());
    expect(commandMock("youtubeChooseChannel")).toHaveBeenCalledWith("UC2");
  });

  it("每换一步焦点都落进新的那一步，键盘和读屏不会停在外面", async () => {
    setCommandReply("youtubeConnect", {
      status: "ok",
      data: { kind: "choose", channels: [{ id: "UC1", title: "周五剪片" }, { id: "UC2", title: "花絮" }] },
    });
    open();
    expect(document.activeElement).toBe(screen.getByRole("button", { name: y("connect.continue") }));
    click(y("connect.continue"));
    const first = await screen.findByRole("radio", { name: "周五剪片" });
    expect(document.activeElement).toBe(first);
  });

  it("账号没有频道：可以换个账号再来", async () => {
    setCommandReply("youtubeConnect", { status: "ok", data: { kind: "no_channel" } });
    open();
    click(y("connect.continue"));
    expect(await screen.findByText(y("connect.noChannel"))).toBeTruthy();
    click(y("connect.otherAccount"));
    expect(commandMock("youtubeConnect")).toHaveBeenCalledTimes(2);
  });
});

describe("我的频道", () => {
  const project = { path: "Creator/周报/周报.md", title: "周报" } as ProjectCardDto;

  async function show(status: YouTubeStatus, problem?: YouTubeProblem) {
    setCommandReply("youtubeStatus", status);
    if (problem) setCommandReply("youtubeRefresh", { status: "ok", data: { channel: status.channel, problem } });
    await settleYouTube();
    const props = { onBack: vi.fn(), onConnect: vi.fn(), onOpenReview: vi.fn() };
    wrap(createElement(YouTubeChannelPage, { projects: [project], ...props }));
    await act(async () => {});
    return props;
  }

  const cells = (title: string) =>
    within(screen.getByRole("row", { name: new RegExp(title) }))
      .getAllByRole("cell")
      .map((cell) => cell.textContent);

  it("照 YouTube 给的显示；没给的写「—」，不写 0；数字新鲜时不联网", async () => {
    await show(connected());
    expect(screen.getByText("12,800")).toBeTruthy();
    expect(cells("八秒看完的周报怎么写")).toEqual(expect.arrayContaining(["8,412", "623", "57", "3:12", "61%"]));
    const failed = cells("没拍好的那条");
    expect(failed[0]).toBe(y("visibility.private"));
    expect(failed.filter((text) => text === "—")).toHaveLength(3);
    expect(commandMock("youtubeRefresh")).not.toHaveBeenCalled();
  });

  it("没给观看时长的权限：不显示那两列，页脚也不提", async () => {
    await show(connected({ channel: { ...CHANNEL, watch_time: false } }));
    expect(screen.queryByRole("columnheader", { name: y("column.avgDuration") })).toBeNull();
    expect(screen.getByText(y("page.source"))).toBeTruthy();
  });

  it("数字旧了打开时刷新一次；没刷新成就留着旧的并给重试", async () => {
    await show(connected({ due: true }), { kind: "failed" });
    expect(commandMock("youtubeRefresh")).toHaveBeenCalledTimes(1);
    expect(screen.getByText("12,800")).toBeTruthy();
    click(t("common:action.retry"));
    await waitFor(() => expect(commandMock("youtubeRefresh")).toHaveBeenCalledTimes(2));
  });

  it("授权失效：说明数字也删了，给重新连接，不退回看板", async () => {
    const props = await show(connected());
    setCommandReply("youtubeRefresh", { status: "ok", data: { channel: null, problem: { kind: "revoked" } } });
    setCommandReply("youtubeStatus", DISCONNECTED);
    click(y("page.refresh"));
    expect(await screen.findByText(y("problem.revoked"))).toBeTruthy();
    click(y("problem.reconnect"));
    expect(props.onConnect).toHaveBeenCalledWith();
    expect(props.onBack).not.toHaveBeenCalled();
  });

  it("到期删掉之后认不出是哪个频道：点「选频道…」时重新取清单，上次取消过也选得了", async () => {
    const channels = [{ id: "UC1", title: "周五剪片" }, { id: "UC2", title: "花絮" }];
    const props = await show(connected({ channel: null, due: true }), { kind: "choose", channels });
    const latest = [...channels, { id: "UC3", title: "新开的" }];
    setCommandReply("youtubeRefresh", { status: "ok", data: { channel: null, problem: { kind: "choose", channels: latest } } });
    click(y("problem.pick"));
    await waitFor(() => expect(props.onConnect).toHaveBeenCalledWith(latest));
  });

  it("严格本地：说明是上次的数字，刷新按不动", async () => {
    await show(connected({ strict_local: true }));
    expect(screen.getByText(y("problem.strictLocal"))).toBeTruthy();
    expect(screen.getByRole("button", { name: y("page.refresh") })).toHaveProperty("disabled", true);
  });

  async function disconnect() {
    click(t("common:action.more"));
    fireEvent.click(await screen.findByRole("menuitem", { name: y("page.disconnect") }));
    fireEvent.click(await screen.findByRole("button", { name: y("leave.confirm") }));
  }

  it("断开：确认后撤销，等 Google 回应时菜单转圈置灰，完了回到看板", async () => {
    let finish: (value: unknown) => void = () => {};
    setCommandReply("youtubeDisconnect", () => new Promise((resolve) => (finish = resolve)));
    const props = await show(connected());
    setCommandReply("youtubeStatus", DISCONNECTED);
    await disconnect();
    await waitFor(() => expect(screen.getByRole("button", { name: t("common:action.more") })).toHaveProperty("disabled", true));
    await act(async () => finish("done"));
    await waitFor(() => expect(props.onBack).toHaveBeenCalled());
    expect(commandMock("youtubeDisconnect").mock.calls).toEqual([[false]]);
  });

  it("撤销送不到：默认什么都不删；选了现在就删才只删本机的", async () => {
    setCommandReply("youtubeDisconnect", (localOnly: unknown) => (localOnly ? "done" : "unreachable"));
    const props = await show(connected());
    await disconnect();
    fireEvent.click(await screen.findByRole("button", { name: y("unreachable.later") }));
    await act(async () => {});
    expect(commandMock("youtubeDisconnect").mock.calls).toEqual([[false]]);
    expect(props.onBack).not.toHaveBeenCalled();

    setCommandReply("youtubeStatus", DISCONNECTED);
    await disconnect();
    fireEvent.click(await screen.findByRole("button", { name: y("unreachable.now") }));
    await waitFor(() => expect(props.onBack).toHaveBeenCalled());
    expect(commandMock("youtubeDisconnect")).toHaveBeenLastCalledWith(true);
  });

  it("右键一条视频写复盘笔记：先选项目，写好后在那个项目里打开", async () => {
    setCommandReply("youtubeReviewNote", { status: "ok", data: "Creator/周报/周报-复盘.md" });
    const props = await show(connected());
    fireEvent.contextMenu(screen.getByRole("row", { name: /八秒看完的周报怎么写/ }));
    fireEvent.click(await screen.findByRole("menuitem", { name: y("page.review") }));
    fireEvent.click(await screen.findByRole("button", { name: "周报" }));
    await waitFor(() => expect(props.onOpenReview).toHaveBeenCalledWith(project.path, "Creator/周报/周报-复盘.md"));
    expect(commandMock("youtubeReviewNote")).toHaveBeenCalledWith(project.path, "a");
  });
});

describe("卸载「创作」与重置之前先断开", () => {
  const still = { status: "error" as const, error: "YOUTUBE_STILL_CONNECTED" };
  const ok = { status: "ok" as const, data: null };

  function run(work: Parameters<ReturnType<typeof useAfterYouTube>>[0]) {
    const seen = vi.fn();
    function Probe() {
      const after = useAfterYouTube();
      return createElement("button", { onClick: () => void after(work).then(seen) }, "go");
    }
    wrap(createElement(Probe));
    fireEvent.click(screen.getByText("go"));
    return seen;
  }

  it("还连着：断开后再做一次", async () => {
    setCommandReply("youtubeDisconnect", "done");
    const work = vi.fn().mockResolvedValueOnce(still).mockResolvedValueOnce(ok);
    const seen = run(work);
    await waitFor(() => expect(seen).toHaveBeenCalledWith(ok));
    expect(work).toHaveBeenCalledTimes(2);
  });

  it("送不到又选了以后再断开：那件事也不做", async () => {
    setCommandReply("youtubeDisconnect", "unreachable");
    const work = vi.fn().mockResolvedValue(still);
    const seen = run(work);
    fireEvent.click(await screen.findByRole("button", { name: y("unreachable.later") }));
    await waitFor(() => expect(seen).toHaveBeenCalledWith("cancelled"));
    expect(work).toHaveBeenCalledTimes(1);
  });

  it("断开失败：说人话，不把内部代号带出去，那件事不做", async () => {
    setCommandReply("youtubeDisconnect", "failed");
    const work = vi.fn().mockResolvedValue(still);
    const seen = run(work);
    await waitFor(() => expect(seen).toHaveBeenCalledWith({ status: "error", error: y("leave.failed") }));
    expect(work).toHaveBeenCalledTimes(1);
  });

  it("别的原因没做成：原样交回，不去断开 YouTube", async () => {
    const other = { status: "error" as const, error: "restart_recording" };
    const seen = run(vi.fn().mockResolvedValue(other));
    await waitFor(() => expect(seen).toHaveBeenCalledWith(other));
    expect(commandMock("youtubeDisconnect")).not.toHaveBeenCalled();
  });

  it("没连着：照常做，不碰 YouTube", async () => {
    const seen = run(vi.fn().mockResolvedValue(ok));
    await waitFor(() => expect(seen).toHaveBeenCalledWith(ok));
    expect(commandMock("youtubeDisconnect")).not.toHaveBeenCalled();
  });
});
