// @vitest-environment happy-dom
/**
 * 「项目里的东西」面板（ADR-162 ⑫ / ADR-165 ⑥ / ADR-167 ③，PRD-19-004 / 044）：项目首页右侧。
 * 归类与顺序都来自 Rust，这里只验分节呈现与动作；「添加来源」的状态由 `useMaterialImport` 给
 * （与页头共用），对话框由宿主（项目工作区）挂，这里的夹具照样挂上。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ProjectOverviewDto } from "../../ipc/bindings";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { failureMessage } from "../../i18n/failure";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PROJECT_FILE_DROP_EVENT } from "../../lib/project-file-drop";
import { AddSourcesDialog } from "./AddSourcesDialog";
import { PageNotice, usePageNotice } from "./CreatorPage";
import { ProjectOverview, type ProjectOverviewProps } from "./ProjectOverview";
import { useMaterialImport } from "./use-material-import";

afterEach(cleanup);
beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("processingQueueSnapshot", []);
  // 「从链接导入」没启用：没有视频链接页签（那一页的用例单独开）。
  setCommandReply("appsList", []);
  setCommandReply("listSettings", { status: "ok", data: [] });
});

const OVERVIEW: ProjectOverviewDto = {
  stage: "writing",
  items: [
    { path: "Creator/P/P-脚本.md", title: "P-脚本", modified_ms: 3, group: "scripts", kind: null, removable: false, started: false },
    { path: "Creator/P/素材/访谈.md", title: "访谈", modified_ms: 3, group: "sources", kind: "media", removable: false, started: true },
    { path: "Notes/外部.md", title: "外部", modified_ms: 2, group: "sources", kind: "text", removable: true, started: true },
    { path: "Notes/资料.md", title: "资料", modified_ms: 2, group: "research", kind: null, removable: false, started: true },
    { path: "Creator/Swipe/好开头.md", title: "好开头", modified_ms: 1, group: "swipes", kind: null, removable: false, started: true },
  ],
  exports: ["Creator/P/发布/P.zh.srt"],
};

const onItemMenu = vi.fn();
const onOpenPublish = vi.fn();

function Harness({ onOpenNote, onImportQueued }: { onOpenNote: ProjectOverviewProps["onOpenNote"]; onImportQueued: () => void }) {
  const materials = useMaterialImport("Creator/P/P.md", onImportQueued);
  const { notice, clear } = usePageNotice();
  return createElement(
    "div",
    null,
    createElement(PageNotice, { notice, onDismiss: clear }),
    createElement(ProjectOverview, { home: "Creator/P/P.md", onOpenNote, onOpenPublish, onItemMenu, materials }),
    materials.addOpen ? createElement(AddSourcesDialog, { home: "Creator/P/P.md", materials }) : null,
  );
}

function renderOverview(
  overview: ProjectOverviewDto,
  { onOpenNote = () => {}, onImportQueued = () => {} }: { onOpenNote?: (path: string) => void; onImportQueued?: () => void } = {},
) {
  setCommandReply("creatorProjectOverview", { status: "ok", data: overview });
  return render(
    withI18n(
      createElement(ConfirmHost, null, createElement(ContextMenuHost, null, createElement(Harness, { onOpenNote, onImportQueued }))),
    ),
  );
}

/** 标题旁「⋯」里的一项。 */
async function pickBriefAction(key: "writeBrief" | "fromBrief") {
  fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.actions") }));
  fireEvent.click(await screen.findByRole("menuitem", { name: t(`workspace:creator.overview.${key}`) }));
}

describe("材料", () => {
  it("一份清单：项目自己的几篇不重复项目名，没动笔的写「还没开始」，不写内部关系；发布包总在，点它去发布页签", async () => {
    renderOverview(OVERVIEW);
    const script = (await screen.findByText("脚本")).closest("button") as HTMLElement;
    expect(within(script).getByText(t("workspace:creator.overview.notStarted"))).toBeTruthy();
    expect(screen.queryByText("P-脚本")).toBeNull();
    // 发布笔记还没建：照样列出，写明还没开始。
    const publish = screen.getByText(t("workspace:creator.overview.publishKit")).closest("button") as HTMLElement;
    expect(publish.textContent).toContain(t("workspace:creator.overview.notStarted"));
    fireEvent.click(publish);
    expect(onOpenPublish).toHaveBeenCalled();
    expect(commandMock("creatorProjectOverview")).toHaveBeenCalledWith("Creator/P/P.md");
  });

  it("点一篇交给项目工作区打开；导出文件在文件管理器中显示；不再有「打开项目主页」", async () => {
    setCommandReply("revealVaultPath", { status: "ok", data: null });
    const onOpenNote = vi.fn();
    renderOverview(OVERVIEW, { onOpenNote });
    fireEvent.click(await screen.findByText("资料"));
    expect(onOpenNote).toHaveBeenLastCalledWith("Notes/资料.md");
    fireEvent.click(screen.getByText("P.zh.srt"));
    expect(commandMock("revealVaultPath")).toHaveBeenCalledWith("Creator/P/发布/P.zh.srt");
    // 项目首页 = 主页笔记就地编辑 + 这个面板（ADR-165 ⑥）：两个首页只剩一个。
    expect(screen.queryByText("打开项目主页")).toBeNull();
  });

  it("来源写明类型与此刻的处理状态", async () => {
    setCommandReply("processingQueueSnapshot", [
      { id: "t1", note_rel: "Creator/P/素材/访谈.md", status: { state: "running" } },
    ]);
    renderOverview(OVERVIEW);
    const source = within((await screen.findByText("访谈")).closest("li") as HTMLElement);
    expect(source.getByText(t("workspace:creator.overview.kind.media"))).toBeTruthy();
    expect(await source.findByText(t("workspace:creator.page.status.running"))).toBeTruthy();
    const outside = within(screen.getByText("外部").closest("li") as HTMLElement);
    expect(outside.getByText(t("workspace:creator.overview.kind.text"))).toBeTruthy();
    expect(outside.queryByText(t("workspace:creator.page.status.running"))).toBeNull();
  });

  it("添加来源 ▸ 文件：音视频与文档一起选，交给 Rust 分流进这个项目的素材文件夹，入队后关上对话框、打开处理队列", async () => {
    setCommandReply("pickMaterialFiles", { status: "ok", data: ["/Users/me/访谈.m4a", "/Users/me/提纲.docx"] });
    setCommandReply("taskEstimate", null);
    setCommandReply("creatorImportMaterial", { status: "ok", data: 2 });
    const onImportQueued = vi.fn();
    renderOverview(OVERVIEW, { onImportQueued });
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.addSources") }));
    const dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.addSources.title") }));
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.pickFiles") }));
    await waitFor(() => expect(onImportQueued).toHaveBeenCalledTimes(1));
    expect(commandMock("creatorImportMaterial")).toHaveBeenCalledWith("Creator/P/P.md", [
      "/Users/me/访谈.m4a",
      "/Users/me/提纲.docx",
    ]);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByText(t("workspace:creator.overview.materialQueued", { count: 2 }))).toBeTruthy();
  });

  it("把文件拖进面板：同一条管线进这个项目", async () => {
    setCommandReply("taskEstimate", null);
    setCommandReply("creatorImportMaterial", { status: "ok", data: 1 });
    const onImportQueued = vi.fn();
    renderOverview(OVERVIEW, { onImportQueued });
    const panel = (await screen.findByRole("complementary", { name: t("workspace:creator.overview.title") })) as HTMLElement;
    expect(panel.getAttribute("data-project-drop")).toBe("Creator/P/P.md");
    panel.dispatchEvent(
      new CustomEvent(PROJECT_FILE_DROP_EVENT, { detail: { paths: ["/Users/me/b-roll.mov"], home: "Creator/P/P.md" } }),
    );
    await waitFor(() => expect(commandMock("creatorImportMaterial")).toHaveBeenCalledWith("Creator/P/P.md", ["/Users/me/b-roll.mov"]));
    await waitFor(() => expect(onImportQueued).toHaveBeenCalledTimes(1));
  });

  it("添加来源 ▸ 网页：只交出地址，入队后打开处理队列；剪藏关着时就地打开并继续", async () => {
    setCommandReply("creatorClipWeb", { status: "ok", data: null });
    const onImportQueued = vi.fn();
    renderOverview(OVERVIEW, { onImportQueued });
    const open = async () => {
      fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.addSources") }));
      const dialog = within(await screen.findByRole("dialog"));
      fireEvent.click(dialog.getByRole("tab", { name: t("workspace:creator.addSources.tab.web") }));
      return dialog;
    };
    let dialog = await open();
    fireEvent.change(dialog.getByLabelText(t("workspace:creator.addSources.webLabel")), {
      target: { value: "https://example.com/post/1" },
    });
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.clip") }));
    await waitFor(() => expect(onImportQueued).toHaveBeenCalledTimes(1));
    expect(commandMock("creatorClipWeb")).toHaveBeenCalledWith("Creator/P/P.md", "https://example.com/post/1");

    setCommandReply("creatorClipWeb", { status: "error", error: "WEB_CLIP_DISABLED: 网页剪藏已在设置里关闭" });
    dialog = await open();
    fireEvent.change(dialog.getByLabelText(t("workspace:creator.addSources.webLabel")), {
      target: { value: "https://example.com/post/2" },
    });
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.clip") }));
    const enable = await dialog.findByRole("button", { name: t("workspace:creator.addSources.enableClip") });
    expect(onImportQueued).toHaveBeenCalledTimes(1);
    setCommandReply("setSetting", { status: "ok", data: { kind: "bool", value: true } });
    setCommandReply("creatorClipWeb", { status: "ok", data: null });
    fireEvent.click(enable);
    await waitFor(() => expect(onImportQueued).toHaveBeenCalledTimes(2));
    expect(commandMock("setSetting")).toHaveBeenCalledWith("privacy.web_clip", { kind: "bool", value: true });
  });

  it("添加来源 ▸ 粘贴文字与库里的笔记：交给 Rust 存成来源 / 链进项目，然后面板重取", async () => {
    setCommandReply("creatorAddTextSource", { status: "ok", data: "Creator/P/素材/采访提纲.md" });
    setCommandReply("creatorLinkSources", { status: "ok", data: 1 });
    setCommandReply("search", {
      status: "ok",
      data: [
        { path: "Creator/P/P.md", title: "P", score: null, snippet: "", modified_ms: 3, duration_ms: null, cursor: null },
        { path: "Notes/选题库.md", title: "选题库", score: null, snippet: "", modified_ms: 2, duration_ms: null, cursor: null },
      ],
    });
    renderOverview(OVERVIEW);
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.addSources") }));
    let dialog = within(await screen.findByRole("dialog"));
    fireEvent.click(dialog.getByRole("tab", { name: t("workspace:creator.addSources.tab.text") }));
    fireEvent.change(dialog.getByLabelText(t("workspace:creator.addSources.textTitle")), { target: { value: "采访提纲" } });
    fireEvent.change(dialog.getByLabelText(t("workspace:creator.addSources.textBody")), { target: { value: "  一、开场\n二、经历 " } });
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.addText") }));
    await waitFor(() =>
      expect(commandMock("creatorAddTextSource")).toHaveBeenCalledWith("Creator/P/P.md", "采访提纲", "  一、开场\n二、经历 "),
    );
    await waitFor(() => expect(commandMock("creatorProjectOverview").mock.calls.length).toBeGreaterThan(1));

    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.overview.addSources") }));
    dialog = within(await screen.findByRole("dialog"));
    fireEvent.click(dialog.getByRole("tab", { name: t("workspace:creator.addSources.tab.vault") }));
    // 项目主页自己不列。
    fireEvent.click(await dialog.findByRole("checkbox", { name: /选题库/ }));
    expect(dialog.queryByRole("checkbox", { name: /^P / })).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.link", { count: 1 }) }));
    await waitFor(() => expect(commandMock("creatorLinkSources")).toHaveBeenCalledWith("Creator/P/P.md", ["Notes/选题库.md"]));
    expect(await screen.findByText(t("workspace:creator.overview.notesLinked", { count: 1 }))).toBeTruthy();
  });

  it("添加来源 ▸ 视频链接：只在「从链接导入」启用后出现；选好就入队并建进这个项目", async () => {
    setCommandReply("appsList", [
      {
        id: "link_import",
        enabled: true,
        space: null,
        note_types: [],
        permissions: [],
        contributions: [],
        components: [],
      },
    ]);
    setCommandReply("fetchToolStatus", {
      status: "ok",
      data: {
        ready: true,
        tool_path: "/x/yt-dlp",
        version: "2026.10.01",
        ffmpeg: false,
        ffmpeg_path: null,
        strict_local: false,
        probe_timed_out: false,
        managed_version: null,
        using_managed: false,
        js_runtime: null,
        js_runtime_path: null,
        using_managed_js: false,
        managed_js_version: null,
      },
    });
    setCommandReply("fetchInstallPlan", { components: [], install_dir: "/tools" });
    setCommandReply("probeMediaUrl", {
      status: "ok",
      data: {
        site: "YouTube",
        playlist_title: null,
        is_playlist: false,
        entries: [
          { id: "v1", title: "访谈完整版", url: "https://www.youtube.com/watch?v=v1", duration_ms: 60000, uploader: null, filesize: null, is_live: false },
        ],
        truncated: false,
        limit: 50,
      },
    });
    setCommandReply("enqueueMediaUrl", { status: "ok", data: 1 });
    const onImportQueued = vi.fn();
    renderOverview(OVERVIEW, { onImportQueued });
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.addSources") }));
    const dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.addSources.title") }));
    fireEvent.click(await dialog.findByRole("tab", { name: t("workspace:creator.addSources.tab.video") }));
    fireEvent.change(dialog.getByLabelText(t("workspace:creator.addSources.videoLabel")), {
      target: { value: "https://www.youtube.com/watch?v=v1" },
    });
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.videoProbe") }));
    expect(await dialog.findByText("访谈完整版")).toBeTruthy();
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.addSources.videoAdd", { count: 1 }) }));
    await waitFor(() =>
      expect(commandMock("enqueueMediaUrl")).toHaveBeenCalledWith(
        [{ url: "https://www.youtube.com/watch?v=v1", title: "访谈完整版", filesize: null }],
        expect.any(String),
        "Creator/P/P.md",
      ),
    );
    await waitFor(() => expect(onImportQueued).toHaveBeenCalledTimes(1));
    expect(screen.getByText(t("workspace:creator.overview.videoQueued", { count: 1 }))).toBeTruthy();
  });

  it("「从链接导入」没启用：没有视频链接页签", async () => {
    renderOverview(OVERVIEW);
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.addSources") }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.queryByRole("tab", { name: t("workspace:creator.addSources.tab.video") })).toBeNull();
  });

  it("每一行右键与「···」都交给宿主的笔记菜单；研究笔记链进来的项目外笔记多一项「移出项目」", async () => {
    setCommandReply("creatorUnlinkSource", { status: "ok", data: true });
    renderOverview(OVERVIEW);
    const row = (await screen.findByText("好开头")).closest("li") as HTMLElement;
    fireEvent.contextMenu(row);
    expect(onItemMenu).toHaveBeenLastCalledWith(expect.anything(), "Creator/Swipe/好开头.md", undefined);
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.overview.more", { name: "好开头" }) }));
    expect(onItemMenu).toHaveBeenCalledTimes(2);

    // 素材文件夹里的：文件就在项目里，没有「移出项目」（删除走笔记菜单），只有「来源指南」。
    const lastLeading = () =>
      onItemMenu.mock.calls[onItemMenu.mock.calls.length - 1]?.[2] as { label: string; onSelect: () => void }[];
    fireEvent.contextMenu(screen.getByText("访谈").closest("li") as HTMLElement);
    expect(lastLeading().map((entry) => entry.label)).toEqual([t("workspace:creator.overview.sourceGuide")]);
    fireEvent.contextMenu(screen.getByText("外部").closest("li") as HTMLElement);
    const leading = lastLeading();
    expect(leading.map((entry) => entry.label)).toEqual([
      t("workspace:creator.overview.sourceGuide"),
      t("workspace:creator.overview.removeFromProject"),
    ]);
    leading[1]!.onSelect();
    await waitFor(() => expect(commandMock("creatorUnlinkSource")).toHaveBeenCalledWith("Creator/P/P.md", "Notes/外部.md"));
    expect(await screen.findByText(t("workspace:creator.overview.removedNotice", { name: "外部" }))).toBeTruthy();
  });

  it("来源指南：从一行的菜单打开，取 Rust 给的摘要与要点；可重新生成", async () => {
    setCommandReply("creatorSourceGuide", {
      status: "ok",
      data: { summary: "一次访谈的转写。", points: ["要点一", "要点二"], cached: true },
    });
    renderOverview(OVERVIEW);
    fireEvent.contextMenu((await screen.findByText("访谈")).closest("li") as HTMLElement);
    const leading = onItemMenu.mock.calls[onItemMenu.mock.calls.length - 1]?.[2] as { onSelect: () => void }[];
    act(() => leading[0]!.onSelect());
    const dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.research.guideTitle", { name: "访谈" }) }));
    expect(await dialog.findByText("一次访谈的转写。")).toBeTruthy();
    expect(dialog.getByText("要点二")).toBeTruthy();
    expect(dialog.getByText(t("workspace:creator.research.cached"))).toBeTruthy();
    expect(commandMock("creatorSourceGuide")).toHaveBeenLastCalledWith("Creator/P/素材/访谈.md", false);
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.regenerate") }));
    await waitFor(() => expect(commandMock("creatorSourceGuide")).toHaveBeenLastCalledWith("Creator/P/素材/访谈.md", true));
  });

  it("写研究简报：默认勾上全部来源，按列出的顺序交给 Rust，写好就在项目里打开", async () => {
    setCommandReply("creatorResearchBrief", { status: "ok", data: "Creator/P/P-研究简报.md" });
    const onOpenNote = vi.fn();
    renderOverview(OVERVIEW, { onOpenNote });
    await pickBriefAction("writeBrief");
    const dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.research.briefTitle") }));
    // 取消一条再勾回来：顺序仍按列出的顺序。
    fireEvent.click(dialog.getByRole("checkbox", { name: "访谈" }));
    fireEvent.click(dialog.getByRole("checkbox", { name: "访谈" }));
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.write", { count: 2 }) }));
    await waitFor(() =>
      expect(commandMock("creatorResearchBrief")).toHaveBeenCalledWith("Creator/P/P.md", [
        "Creator/P/素材/访谈.md",
        "Notes/外部.md",
      ]),
    );
    await waitFor(() => expect(onOpenNote).toHaveBeenCalledWith("Creator/P/P-研究简报.md"));
  });

  it("从简报出发：提三个选题，选一个改一改写进主页；起草脚本另存时打开草稿并说明原脚本没动", async () => {
    setCommandReply("creatorBriefTopics", {
      status: "ok",
      data: {
        topics: [
          { title: "选题一", angle: "切入一" },
          { title: "选题二", angle: "切入二" },
          { title: "选题三", angle: "" },
        ],
        library: { sources: [{ path: "经验/上期复盘.md", title: "上期复盘" }], failed: false },
      },
    });
    setCommandReply("creatorSetTopic", { status: "ok", data: null });
    setCommandReply("creatorDraftScript", { status: "ok", data: {
      path: "Creator/P/P-脚本初稿.md",
      into_script: false,
      library: { sources: [{ path: "经验/上期复盘.md", title: "上期复盘" }, { path: "经验/上期复盘.md", title: "上期复盘" }], failed: false },
    } });
    const onOpenNote = vi.fn();
    renderOverview(OVERVIEW, { onOpenNote });
    await pickBriefAction("fromBrief");
    let dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.research.nextTitle") }));
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.suggest") }));
    fireEvent.click(await dialog.findByRole("radio", { name: /选题二/ }));
    const field = dialog.getByRole("textbox", { name: t("workspace:creator.research.topicText") }) as HTMLInputElement;
    expect(field.value).toBe("选题二");
    fireEvent.click(dialog.getByRole("button", { name: /参考了 1 篇笔记/ }));
    expect(dialog.getByText("上期复盘")).toBeTruthy();
    fireEvent.change(field, { target: { value: "选题二，讲给新手" } });
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.saveTopic") }));
    await waitFor(() => expect(commandMock("creatorSetTopic")).toHaveBeenCalledWith("Creator/P/P.md", "选题二，讲给新手"));
    expect(await screen.findByText(t("workspace:creator.overview.topicSaved"))).toBeTruthy();

    await pickBriefAction("fromBrief");
    dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.research.nextTitle") }));
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.draft") }));
    await waitFor(() => expect(onOpenNote).toHaveBeenCalledWith("Creator/P/P-脚本初稿.md"));
    expect(commandMock("creatorDraftScript")).toHaveBeenCalledWith("Creator/P/P.md");
    // 说明草稿另存在哪，并列出参考了哪几篇（一篇给了两段也只列一次）。
    expect(
      await screen.findByText(
        t("workspace:creator.overview.scriptLibrary", {
          drafted: t("workspace:creator.overview.scriptDraftAside"),
          titles: "上期复盘",
        }),
      ),
    ).toBeTruthy();
  });

  it("从简报出发：还没有研究简报时把 Rust 的说明显示在对话框里", async () => {
    setCommandReply("creatorBriefTopics", { status: "error", error: "CREATOR_RESEARCH_NO_BRIEF: 这个项目还没有研究简报。" });
    renderOverview(OVERVIEW);
    await pickBriefAction("fromBrief");
    const dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.research.nextTitle") }));
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.suggest") }));
    expect((await dialog.findByRole("alert")).textContent).toContain("还没有研究简报");
    expect(dialog.queryByRole("radio")).toBeNull();
  });

  it("缺 AI 时：写简报、提选题与起草都换成去登录与下载；来源指南没有缓存才给，有缓存照常看", async () => {
    setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: ["chat"] }) });
    await act(() => refreshComputeStatus());
    const signIn = t("common:failure.action.sign_in");
    const download = t("common:failure.action.download_model");
    const names = () => within(screen.getByRole("dialog")).getAllByRole("button").map((el) => el.textContent);
    const primaries = () => screen.getByRole("dialog").querySelectorAll(".luna-btn--primary").length;
    renderOverview(OVERVIEW);

    await pickBriefAction("writeBrief");
    await screen.findByRole("dialog");
    expect(names().sort()).toEqual([download, signIn, t("common:action.cancel")].sort());
    expect(primaries()).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: t("common:action.cancel") }));

    await pickBriefAction("fromBrief");
    await screen.findByRole("dialog");
    expect(names().sort()).toEqual([download, signIn, t("common:action.close")].sort());
    fireEvent.click(screen.getByRole("button", { name: t("common:action.close") }));

    setCommandReply("creatorSourceGuide", { status: "error", error: "PROVIDER_NOT_CONFIGURED" });
    const openGuide = async () => {
      fireEvent.contextMenu(screen.getByText("访谈").closest("li") as HTMLElement);
      const leading = onItemMenu.mock.calls[onItemMenu.mock.calls.length - 1]?.[2] as { onSelect: () => void }[];
      act(() => leading[0]!.onSelect());
      await screen.findByRole("dialog");
    };
    await openGuide();
    await screen.findByRole("button", { name: signIn });
    expect(names().sort()).toEqual([download, signIn, t("common:action.close")].sort());
    expect(screen.getByRole("alert").textContent).toBe(failureMessage("PROVIDER_NOT_CONFIGURED"));
    expect(primaries()).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: t("common:action.close") }));

    setCommandReply("creatorSourceGuide", { status: "ok", data: { summary: "一次访谈的转写。", points: [], cached: true } });
    await openGuide();
    await screen.findByText("一次访谈的转写。");
    expect(names()).toEqual([t("common:action.close")]);
  });
});
