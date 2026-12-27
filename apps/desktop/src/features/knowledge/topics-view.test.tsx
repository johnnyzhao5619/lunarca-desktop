// @vitest-environment happy-dom
/**
 * 知识库主题页的侧栏目录与首页（ADR-088 / PRD-07-024a）：判据是**渲染出来的东西**——
 * Rust 下发的分组、新内容与空态有没有真的显示出来，说的是不是对的那一句。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { KnowledgeWorkbench } from "./KnowledgeWorkbench";
import { TopicsView } from "./TopicsView";
import { useTopicDirectory } from "./use-topic-directory";
import { useListScope } from "../../components/ListScope";

afterEach(cleanup);
beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("topicUpgradeCandidates", { status: "ok", data: { pages: [], omitted: 0 } });
  setCommandReply("knowledgeMapEntry", { status: "ok", data: null });
  setCommandReply("knowledgeReviewInbox", {
    status: "ok",
    data: { groups: [], new_topics: [], omitted: 0 },
  });
});

function row(title: string, extra: Record<string, unknown> = {}) {
  return {
    path: `Knowledge/${title}.md`,
    title,
    summary: "",
    ownership: "ai_owned",
    candidate_source_count: { kind: "lower_bound", count: 0 },
    ready_item_count: { kind: "not_computed" },
    updated_ms: null,
    ...extra,
  };
}

type Rows = ReturnType<typeof row>[];

/** 没写分组 = 这些页都没有已确认标签，Rust 会把它们放进唯一的「其他主题」组。 */
function directory(
  rows: Rows,
  groups: { name: string | null; paths: string[] }[] = [
    { name: null, paths: rows.map((entry) => entry.path) },
  ],
  hasNotes = false,
) {
  setCommandReply("topicDirectory", {
    status: "ok",
    data: { rows, groups, empty: rows.length > 0 ? null : { kind: "teaching", has_notes: hasNotes } },
  });
}

const handlers = {
  onOpen: vi.fn(),
  onRowMenu: vi.fn(),
  onOpenHome: vi.fn(),
  onGo: vi.fn(),
  onCreateNote: vi.fn(),
  onAskNotes: vi.fn(),
};

/** 与工作区壳同一套装配：侧栏与主区共用一份目录。 */
function Space({ selectedPath, current }: { selectedPath: string | null; current: string | null }) {
  const topics = useTopicDirectory(true);
  const scope = useListScope(current);
  return createElement(
    ContextMenuHost,
    null,
    createElement("aside", null, createElement(TopicsView, { ...handlers, topics, scope, selectedPath })),
    createElement(
      "main",
      null,
      createElement(KnowledgeWorkbench, {
        topics,
        scope,
        onOpenPath: handlers.onOpen,
        onCreateNote: handlers.onCreateNote,
        onAskNotes: handlers.onAskNotes,
      }),
    ),
  );
}

function mount(selectedPath: string | null = null, current: string | null = null) {
  for (const handler of Object.values(handlers)) handler.mockReset();
  render(withI18n(createElement(Space, { selectedPath, current })));
  return { side: within(screen.getByRole("complementary")), main: within(screen.getByRole("main")) };
}

const FILTER = t("workspace:topics.filterPlaceholder");
const ASK = t("workspace:topics.ask");

describe("侧栏目录", () => {
  it("在某个空间里的页，侧栏与首页卡片都标出空间名；不在任何空间的不标", async () => {
    directory([row("A", { space: "工作" }), row("B", { space: null })]);
    const { side, main } = mount();
    expect((await side.findByTitle("A")).textContent).toContain("工作");
    expect(side.getByTitle("B").textContent).toBe("B");
    expect(main.getByRole("button", { name: /^A/u }).textContent).toContain("工作");
  });

  it("首页的主题页卡片与侧栏列同一批：默认当前空间，换成整个库就都有", async () => {
    directory([row("A", { space: "工作" }), row("B", { space: "个人" })]);
    const { side, main } = mount(null, "工作");
    expect(await main.findByRole("button", { name: /^A/u })).toBeTruthy();
    expect(main.queryByRole("button", { name: /^B/u })).toBeNull();
    fireEvent.click(side.getByRole("button", { name: "工作" }));
    fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: t("workspace:spaces.whole") }));
    expect(await main.findByRole("button", { name: /^B/u })).toBeTruthy();
  });

  it("侧栏默认只列当前空间的主题页，计数也是；换成整个库就都列出来", async () => {
    directory([row("A", { space: "工作" }), row("B", { space: "个人" }), row("C", { space: null })]);
    const { side } = mount(null, "工作");
    await side.findByTitle("A");
    expect(side.queryByTitle("B")).toBeNull();
    expect(side.queryByTitle("C")).toBeNull();
    expect(side.getByText("1")).toBeTruthy();
    fireEvent.click(side.getByRole("button", { name: "工作" }));
    fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: t("workspace:spaces.whole") }));
    expect(side.getByTitle("B")).toBeTruthy();
    expect(side.getByText("3")).toBeTruthy();
  });

  it("当前空间一页都没有：说还有几页没列，点了就看整个库", async () => {
    directory([row("B", { space: "个人" })]);
    const { side } = mount(null, "工作");
    fireEvent.click(await side.findByRole("button", { name: t("workspace:spaces.rest", { count: 1 }) }));
    expect(side.getByTitle("B")).toBeTruthy();
  });

  it("按 Rust 下发的分组与顺序列出；一页可在多组出现，标题旁的计数按页去重", async () => {
    const [a, c, loose] = [row("A"), row("C"), row("散页")];
    directory(
      [a, c, loose],
      [
        { name: "项目", paths: [a.path, c.path] },
        { name: "阅读", paths: [c.path] },
        { name: null, paths: [loose.path] },
      ],
    );
    const { side } = mount();
    const headings = (await side.findAllByRole("heading", { level: 3 })).map((h) => h.textContent);
    expect(headings).toEqual(["项目", "阅读", t("workspace:topics.otherGroup")]);
    expect(side.getAllByText("C")).toHaveLength(2);
    expect(side.getByText("3")).toBeTruthy();
  });

  it("只有「其他主题」一组时不摆孤零零的组标题；过滤后变空的组不出现", async () => {
    const [a, b] = [row("A", { summary: "甲" }), row("B", { summary: "乙" })];
    directory([a]);
    const { side } = mount();
    await side.findByText("A");
    expect(side.queryByRole("heading", { level: 3 })).toBeNull();
    cleanup();

    directory(
      [a, b],
      [
        { name: "项目", paths: [a.path] },
        { name: "阅读", paths: [b.path] },
      ],
    );
    const next = mount();
    fireEvent.change(await next.side.findByLabelText(FILTER), { target: { value: "甲" } });
    expect(next.side.getByRole("heading", { level: 3 }).textContent).toBe("项目");
    fireEvent.change(next.side.getByLabelText(FILTER), { target: { value: "不存在的词" } });
    expect(next.side.getByText(t("workspace:topics.noMatch"))).toBeTruthy();
  });

  it("有已备好的建议或待看来源的那一页才带圆点，读屏念得出", async () => {
    directory([
      row("有建议", { ready_item_count: { kind: "exact", count: 2 } }),
      row("有来源", { candidate_source_count: { kind: "lower_bound", count: 1 } }),
      row("没有"),
    ]);
    const { side } = mount();
    await side.findByText("没有");
    const label = t("workspace:topics.hasNew");
    expect(side.getAllByLabelText(label)).toHaveLength(2);
    expect(within(side.getByText("没有").closest("li")!).queryByLabelText(label)).toBeNull();
  });

  it("标题就是回首页的路：没选中任何一页时它是当前项", async () => {
    directory([row("A")]);
    const { side } = mount();
    const home = await side.findByRole("button", { name: /1$/ });
    expect(home.getAttribute("aria-current")).toBe("true");
    fireEvent.click(home);
    expect(handlers.onOpenHome).toHaveBeenCalledTimes(1);
    cleanup();

    const next = mount("Knowledge/A.md");
    expect((await next.side.findByRole("button", { name: /1$/ })).getAttribute("aria-current")).toBeNull();
  });

  it("点一行打开那一篇；行菜单在右键与可聚焦按钮上都开得出来", async () => {
    directory([row("A")]);
    const { side } = mount();
    fireEvent.click(await side.findByText("A"));
    expect(handlers.onOpen).toHaveBeenCalledWith("Knowledge/A.md");
    fireEvent.contextMenu(side.getByText("A").closest("li")!);
    fireEvent.click(side.getByLabelText(t("workspace:topics.rowMenu", { title: "A" })));
    expect(handlers.onRowMenu).toHaveBeenCalledTimes(2);
    expect(handlers.onRowMenu.mock.calls[0][1]).toEqual(handlers.onRowMenu.mock.calls[1][1]);
  });

  it("图谱是标题旁的图标，标签与维护动作在「⋯」里；没有的事不列", async () => {
    directory([row("A")]);
    const { side } = mount();
    await side.findByText("A");
    fireEvent.click(side.getByLabelText(t("workspace:nav.section.network")));
    expect(handlers.onGo).toHaveBeenCalledWith("network");
    fireEvent.click(side.getByLabelText(t("common:action.more")));
    const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent);
    expect(items).toEqual([
      t("workspace:nav.section.tags"),
      t("workspace:topics.menuCheckup"),
      t("workspace:topics.menuDistill"),
      t("workspace:topics.menuRescan"),
    ]);
  });

  it("有旧格式页与地图文件时「⋯」多出对应几项（计数含超出一批的部分）", async () => {
    directory([row("A")]);
    setCommandReply("knowledgeMapEntry", { status: "ok", data: "Notes/知识地图.md" });
    setCommandReply("topicUpgradeCandidates", {
      status: "ok",
      data: { pages: [{ path: "Knowledge/A.md", title: "A" }], omitted: 2 },
    });
    const { side } = mount();
    await side.findByText("A");
    await vi.waitFor(() => expect(commandMock("knowledgeMapEntry")).toHaveBeenCalled());
    // 菜单是点开那一刻的快照：命令的答复要先落进状态，才轮得到开菜单。
    await act(async () => {});
    fireEvent.click(side.getByLabelText(t("common:action.more")));
    fireEvent.click(await screen.findByText(t("workspace:topics.menuOpenMap")));
    expect(commandMock("openVaultPath")).toHaveBeenCalledWith("Notes/知识地图.md");
    fireEvent.click(side.getByLabelText(t("common:action.more")));
    fireEvent.click(await screen.findByText(t("workspace:topicUpgrade.open", { count: 3 })));
    expect(await screen.findByRole("dialog")).toBeTruthy();
  });
});

describe("首页", () => {
  it("卡片按最近整理过排，写着页名与一句摘要，点开就是那一页", async () => {
    directory([
      row("旧", { updated_ms: 1 }),
      row("新", { updated_ms: 2, summary: "双周发布，周四冻结。" }),
    ]);
    const { main } = mount();
    await main.findByText("双周发布，周四冻结。");
    expect(main.getAllByRole("button").map((node) => node.textContent)).toEqual([
      "新双周发布，周四冻结。",
      "旧",
    ]);
    fireEvent.click(main.getByText("旧"));
    expect(handlers.onOpen).toHaveBeenCalledWith("Knowledge/旧.md");
  });

  it("一页都没有：整屏只有一个空态，侧栏不重复，也不摆筛选框", async () => {
    directory([]);
    const { side, main } = mount();
    expect(await main.findByText(t("workspace:topics.emptyHint"))).toBeTruthy();
    fireEvent.click(main.getByText(t("workspace:create.newNote")));
    expect(handlers.onCreateNote).toHaveBeenCalledTimes(1);
    expect(main.queryByRole("button", { name: ASK })).toBeNull();
    expect(screen.getAllByText(t("workspace:topics.emptyTitle"))).toHaveLength(1);
    expect(side.queryByLabelText(FILTER)).toBeNull();
  });

  it("有笔记、还不够一页主题：先请他问问自己的笔记，新建在旁边", async () => {
    directory([], [], true);
    const { main } = mount();
    const ask = await main.findByRole("button", { name: ASK });
    expect(ask.className).toContain("luna-btn--primary");
    expect(main.getByRole("button", { name: t("workspace:create.newNote") }).className).toContain("luna-btn--secondary");
    fireEvent.click(ask);
    expect(handlers.onAskNotes).toHaveBeenCalledTimes(1);
  });

  it("有笔记却没标签：直说这件事，按钮换成补标签，也能先问", async () => {
    setCommandReply("topicDirectory", {
      status: "ok",
      data: { rows: [], groups: [], empty: { kind: "untagged", count: 12 } },
    });
    const { main } = mount();
    expect(await main.findByText(t("workspace:topics.emptyUntagged", { count: 12 }))).toBeTruthy();
    expect(main.getByText(t("workspace:topics.menuRescan"))).toBeTruthy();
    expect(main.getByRole("button", { name: ASK }).className).toContain("luna-btn--secondary");
    expect(main.queryByText(t("workspace:create.newNote"))).toBeNull();
  });

  it("缺标签又缺 AI：补标签也跑不了，按钮换成去登录与下载", async () => {
    setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: ["chat"] }) });
    await act(() => refreshComputeStatus());
    setCommandReply("topicDirectory", {
      status: "ok",
      data: { rows: [], groups: [], empty: { kind: "untagged", count: 12 } },
    });
    const { main } = mount();
    expect(await main.findByText(t("workspace:topics.emptyUntagged", { count: 12 }))).toBeTruthy();
    expect(main.getAllByRole("button").map((el) => el.textContent)).toEqual([
      t("common:failure.action.sign_in"),
      t("common:failure.action.download_model"),
    ]);
  });

  it("目录没取到给重试，不是一片空白", async () => {
    setCommandReply("topicDirectory", { status: "error", error: "boom" });
    const { main } = mount();
    expect(await main.findByText(t("workspace:topics.loadError"))).toBeTruthy();
    directory([row("A")]);
    fireEvent.click(main.getByText(t("common:action.retry")));
    expect(await main.findByText("A")).toBeTruthy();
  });
});

it("写盘之后目录自己重取一次，连发的几十篇合成一次", async () => {
  directory([row("A")]);
  mount();
  await vi.waitFor(() => expect(commandMock("topicDirectory")).toHaveBeenCalledTimes(1));
  for (let i = 0; i < 5; i += 1) {
    emitEvent("vaultChanged", { path: `Notes/第${i}篇.md` });
  }
  expect(commandMock("topicDirectory")).toHaveBeenCalledTimes(1);
  await vi.waitFor(() => expect(commandMock("topicDirectory")).toHaveBeenCalledTimes(2), {
    timeout: 2000,
  });
});
