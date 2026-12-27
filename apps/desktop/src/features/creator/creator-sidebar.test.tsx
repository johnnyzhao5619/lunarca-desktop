// @vitest-environment happy-dom
/**
 * 创作侧栏：标题行只有「新建项目」与「⋯」（看板、日历、已归档）；已归档的默认不列，勾上才接在后面，
 * 归档与否来自 Rust（`board.archived`）。每行写停在哪一步、排在哪天发，右键或「···」打开项目菜单
 * （ADR-167 ①）；末尾是「灵感」，连接了 YouTube 时多一项「我的频道」。
 */
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { CreatorBoardDto, ProjectCardDto, ProjectStageDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { formatMonthDay } from "../../lib/format-datetime";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { CreatorSidebar } from "./CreatorSidebar";
import type { CreatorBoardState } from "./use-creator-board";

function card(title: string, stage: ProjectStageDto, publishDate: string | null = null): ProjectCardDto {
  return {
    path: `Creator/${title}/${title}.md`,
    title,
    stage,
    column: stage,
    folder: `Creator/${title}`,
    modified_ms: 1,
    channels: ["youtube"],
    publish_date: publishDate,
    signals: { duration_secs: null, quotes: 0, publish_done: 0, publish_total: 0, next_action: null },
  } as unknown as ProjectCardDto;
}

const BOARD: CreatorBoardDto = {
  view: "board",
  stages: ["idea", "writing"],
  hidden_stages: ["published"],
  projects: [card("甲", "idea"), card("乙", "writing", "2026-12-29")],
  archived: [card("旧", "published")],
};

const projectNav = { onOpen: vi.fn(), onRenamed: vi.fn(), onDeleted: vi.fn(), onChanged: vi.fn() };

function show(board: CreatorBoardDto = BOARD) {
  const props = {
    onOpenProject: vi.fn(),
    onOpenBoard: vi.fn(),
    onOpenSwipes: vi.fn(),
    onOpenChannel: vi.fn(),
    onConnectYouTube: vi.fn(),
  };
  render(
    withI18n(
      createElement(
        ConfirmHost,
        null,
        createElement(
          PromptHost,
          null,
          createElement(
            ContextMenuHost,
            null,
            createElement(CreatorSidebar, {
              board: { board } as unknown as CreatorBoardState,
              activePath: null,
              swipesActive: false,
              channelActive: false,
              onCreateProject: () => {},
              projectNav,
              ...props,
            }),
          ),
        ),
      ),
    ),
  );
  return props;
}

const openViews = () => fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.sidebar.views") }));

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("youtubeStatus", null);
});
afterEach(cleanup);

describe("创作侧栏", () => {
  it("每行写停在哪一步，排了期的写哪天发布", () => {
    const { onOpenProject } = show();
    const idea = screen.getByText("甲").closest("button") as HTMLElement;
    expect(within(idea).getByText(t("workspace:creator.stage.idea"))).toBeTruthy();
    const writing = screen.getByText("乙").closest("button") as HTMLElement;
    const scheduled = t("workspace:creator.sidebar.stageAndDate", {
      stage: t("workspace:creator.stage.writing"),
      date: formatMonthDay("2026-12-29", "zh-CN"),
    });
    expect(within(writing).getByText(scheduled)).toBeTruthy();
    fireEvent.click(writing);
    expect(onOpenProject).toHaveBeenCalledWith("Creator/乙/乙.md");
  });

  it("「⋯」去看板或日历；勾上「已归档」才列出归档的项目，它的菜单给「取消归档」", async () => {
    const { onOpenBoard, onOpenProject } = show();
    openViews();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.view.calendar") }));
    expect(onOpenBoard).toHaveBeenCalledWith("calendar");

    expect(screen.queryByText("旧")).toBeNull();
    openViews();
    fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: t("workspace:creator.sidebar.archived") }));
    fireEvent.click(screen.getByText("旧"));
    expect(onOpenProject).toHaveBeenCalledWith("Creator/旧/旧.md");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.sidebar.more", { name: "旧" }) }));
    expect(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.restore") })).toBeTruthy();
  });

  it("没有归档的项目时「⋯」里不列「已归档」", async () => {
    show({ ...BOARD, archived: [] });
    openViews();
    await screen.findByRole("menuitem", { name: t("workspace:creator.view.board") });
    expect(screen.queryByRole("menuitemcheckbox")).toBeNull();
  });

  it("项目菜单：「渠道…」去发布页签；「发布日期…」选一天写回，排了期的能清掉", async () => {
    setCommandReply("creatorSetPublishDate", { status: "ok", data: BOARD });
    show();
    fireEvent.contextMenu(screen.getByText("甲").closest("li") as HTMLElement);
    expect(screen.queryByRole("menuitem", { name: t("workspace:creator.projectMenu.dateClear") })).toBeNull();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.channels") }));
    expect(projectNav.onOpen).toHaveBeenCalledWith("Creator/甲/甲.md", "publish");

    fireEvent.contextMenu(screen.getByText("甲").closest("li") as HTMLElement);
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.date") }));
    const input = (await screen.findByLabelText(t("workspace:creator.projectMenu.dateLabel"))) as HTMLInputElement;
    expect(input.type).toBe("date");
    fireEvent.change(input, { target: { value: "2026-10-24" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await vi.waitFor(() => expect(commandMock("creatorSetPublishDate")).toHaveBeenCalledWith("Creator/甲/甲.md", "2026-10-24"));
    await vi.waitFor(() => expect(projectNav.onChanged).toHaveBeenCalledWith("Creator/甲/甲.md"));

    fireEvent.contextMenu(screen.getByText("乙").closest("li") as HTMLElement);
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.dateClear") }));
    await vi.waitFor(() => expect(commandMock("creatorSetPublishDate")).toHaveBeenLastCalledWith("Creator/乙/乙.md", null));
  });

  it("末尾的「灵感」打开灵感库", () => {
    const { onOpenSwipes } = show();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.swipes") }));
    expect(onOpenSwipes).toHaveBeenCalled();
  });

  describe("YouTube（PRD-19-048）", () => {
    const channelButton = () => screen.queryByRole("button", { name: t("workspace:creator.youtube.page.title") });
    const connectItem = () => screen.queryByRole("menuitem", { name: t("workspace:creator.youtube.connect.action") });
    const status = (extra: object) => ({ strict_local: false, connected: false, channel: null, due: false, ...extra });

    it("没有这项功能的构建里什么都不出现", async () => {
      setCommandReply("youtubeStatus", null);
      show();
      await act(async () => {});
      openViews();
      await screen.findByRole("menuitem", { name: t("workspace:creator.view.board") });
      expect(connectItem()).toBeNull();
      expect(channelButton()).toBeNull();
    });

    it("没连接：「⋯」里能连，底部没有「我的频道」", async () => {
      setCommandReply("youtubeStatus", status({}));
      const { onConnectYouTube } = show();
      await act(async () => {});
      openViews();
      fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.youtube.connect.action") }));
      expect(onConnectYouTube).toHaveBeenCalled();
      expect(channelButton()).toBeNull();
    });

    it("严格本地时「连接 YouTube…」置灰", async () => {
      setCommandReply("youtubeStatus", status({ strict_local: true }));
      const { onConnectYouTube } = show();
      await act(async () => {});
      openViews();
      fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.youtube.connect.action") }));
      expect(onConnectYouTube).not.toHaveBeenCalled();
    });

    it("连接了：底部有「我的频道」，「⋯」里不再列连接", async () => {
      setCommandReply("youtubeStatus", status({ connected: true }));
      const { onOpenChannel } = show();
      fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.youtube.page.title") }));
      expect(onOpenChannel).toHaveBeenCalled();
      openViews();
      await screen.findByRole("menuitem", { name: t("workspace:creator.view.board") });
      expect(connectItem()).toBeNull();
    });
  });
});
