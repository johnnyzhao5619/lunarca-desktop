// @vitest-environment happy-dom
/**
 * 项目工作区（ADR-165 ⑥ / PRD-19-037）：页签、阶段步进条与「下一步」都按 Rust 给的那一份
 * （`creator_project`）渲染；编辑器由宿主给，项目里的笔记不离开创作空间。
 */
import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ProjectStageDto, ProjectWorkspaceDto } from "../../ipc/bindings";
import type { CreateActionContext } from "../capture/create-actions";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { useEditorTabSlot } from "../editor/editor-tab-slot";
import { PromptHost } from "../../components/PromptHost";
import { ProjectWorkspace, paneFor, type ProjectPane, type RecordingSlot } from "./ProjectWorkspace";

const HOME = "Creator/P/P.md";
/** 修复动作要用的入口（录制页签的开录前检查）。 */
const CREATE_ACTIONS: CreateActionContext = {
  captureText: vi.fn(async () => {}),
  captureVoice: vi.fn(async () => {}),
  createNote: vi.fn(async () => {}),
  startRecording: vi.fn(async () => {}),
  importMaterial: vi.fn(async () => {}),
  importFolder: vi.fn(async () => {}),
  importWeb: vi.fn(async () => {}),
};
const STAGES: ProjectStageDto[] = ["idea", "research", "writing", "recording", "editing", "publishing", "published"];

function project(overrides: Partial<ProjectWorkspaceDto> = {}): ProjectWorkspaceDto {
  return {
    home: HOME,
    title: "P",
    stage: "writing",
    stages: STAGES,
    research: "Creator/P/P-研究.md",
    script: "Creator/P/P-脚本.md",
    next_action: "write_script",
    channels: ["youtube", "bilibili"],
    publish_date: null,
    archived: false,
    advanced: false,
    ...overrides,
  };
}

/** 编辑器替身：只报告自己放的是哪一篇、宿主让不让改名。 */
function EditorStub({ path }: { path: string }) {
  const slot = useEditorTabSlot();
  return createElement("div", { "data-testid": "editor", "data-renamable": String(slot?.renamable) }, path);
}

interface Rendered {
  onPane: ReturnType<typeof vi.fn>;
  onActiveDocument: ReturnType<typeof vi.fn>;
  projectNav: Record<"onOpen" | "onRenamed" | "onDeleted" | "onChanged", ReturnType<typeof vi.fn>>;
  /** 宿主换到另一个页签。 */
  goTo: (pane: ProjectPane) => void;
}

function show(
  pane: ProjectPane = { tab: "overview" },
  data: ProjectWorkspaceDto = project(),
  wrapRecording?: (recording: RecordingSlot) => ReactNode,
): Rendered {
  setCommandReply("creatorProject", { status: "ok", data });
  setCommandReply("creatorProjectOverview", { status: "ok", data: { stage: data.stage, items: [], exports: [] } });
  setCommandReply("creatorProjectQuotes", { status: "ok", data: [] });
  setCommandReply("creatorSwipeLibrary", { status: "ok", data: { groups: [], total: 0, missing_to_group: 3 } });
  setCommandReply("appsList", []);
  setCommandReply("processingQueueSnapshot", []);
  const onPane = vi.fn();
  const onActiveDocument = vi.fn();
  const projectNav = { onOpen: vi.fn(), onRenamed: vi.fn(), onDeleted: vi.fn(), onChanged: vi.fn() };
  const tree = (current: ProjectPane) =>
    withI18n(
      createElement(
        ConfirmHost,
        null,
        createElement(PromptHost, null, createElement(ContextMenuHost, null, createElement(ProjectWorkspace, {
          home: HOME,
          pane: current,
          onPane,
          onBoard: () => {},
          renderEditor: (path: string): ReactNode => createElement(EditorStub, { path }),
          renderPublish: (): ReactNode => createElement("div", { "data-testid": "publish" }),
          onImportQueued: () => {},
          onOpenInNotes: () => {},
          onActiveDocument,
          scriptOutline: null,
          createActions: CREATE_ACTIONS,
          projectNav,
          onItemMenu: vi.fn(),
          wrapRecording,
        }))),
      ),
    );
  const view = render(tree(pane));
  return { onPane, onActiveDocument, projectNav, goTo: (next) => view.rerender(tree(next)) };
}

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listSettings", { status: "ok", data: [] });
});
afterEach(cleanup);

describe("项目工作区", () => {
  it("概览就是项目首页：主页笔记在这里编辑，旁边是项目里的东西；向宿主报告正在编辑哪一篇", async () => {
    const { onActiveDocument } = show();
    expect(await screen.findByRole("heading", { name: "P" })).toBeTruthy();
    expect(screen.getByTestId("editor").textContent).toBe(HOME);
    expect(screen.getByRole("heading", { name: t("workspace:creator.overview.title") })).toBeTruthy();
    expect(onActiveDocument).toHaveBeenCalledWith(HOME);
  });

  it("页签只列存在的那几篇：没有研究笔记就没有研究页签，没有脚本就没有脚本与录制", async () => {
    show({ tab: "overview" }, project({ research: null }));
    await screen.findByRole("tab", { name: t("workspace:creator.project.tab.script") });
    expect(screen.queryByRole("tab", { name: t("workspace:creator.project.tab.research") })).toBeNull();
    expect(screen.getByRole("tab", { name: t("workspace:creator.project.tab.recording") })).toBeTruthy();
    expect(screen.getByRole("tab", { name: t("workspace:creator.project.tab.publish") })).toBeTruthy();
    cleanup();
    show({ tab: "overview" }, project({ script: null }));
    await screen.findByRole("tab", { name: t("workspace:creator.project.tab.publish") });
    expect(screen.queryByRole("tab", { name: t("workspace:creator.project.tab.recording") })).toBeNull();
  });

  it("录制页签：缺什么写明并给去处；都就绪才能开始跟读；点重来标记回到脚本那一行", async () => {
    setCommandReply("creatorRecordingCheck", {
      microphone: { kind: "needs_attention", reason: "microphone_permission_required", repair: { kind: "request_microphone_permission" } },
      transcriber: { kind: "available" },
    });
    setCommandReply("creatorScriptRetakes", {
      status: "ok",
      data: [{ line: 6, text: "大家好。", note: "重来 ×2 · 20:41、20:43" }],
    });
    setCommandReply("teleprompterOpen", { status: "ok", data: null });
    setCommandReply("requestPermission", null);
    setCommandReply("listSettings", { status: "ok", data: [] });
    const reveals: unknown[] = [];
    const onReveal = (event: Event) => reveals.push((event as CustomEvent).detail);
    window.addEventListener("luna:editor-reveal", onReveal);
    const { onPane } = show({ tab: "recording" });
    expect(await screen.findByText(t("workspace:create.reason.micPermissionRequired"))).toBeTruthy();
    // 缺一项时主按钮就是去补它的那一步，不摆一颗点不动的「开始跟读」。
    expect(screen.queryByRole("button", { name: t("workspace:creator.recording.enableFollow") })).toBeNull();
    const repair = screen.getByRole("button", { name: t("onboarding:permission_recovery.request_microphone") });
    expect(repair.className).toContain("luna-btn--primary");
    fireEvent.click(repair);
    expect(commandMock("requestPermission")).toHaveBeenCalledWith("microphone");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.recording.openOnly") }));
    expect(commandMock("teleprompterOpen")).toHaveBeenCalledWith("Creator/P/P-脚本.md", false);

    fireEvent.click(await screen.findByText("大家好。"));
    expect(onPane).toHaveBeenCalledWith({ tab: "script" });
    expect(reveals).toEqual([{ path: "Creator/P/P-脚本.md", line: 6, headingIndex: null, focusEditor: true }]);
    window.removeEventListener("luna:editor-reveal", onReveal);
  });

  it("录制页签的包裹口：没给就是录制面板本身，一点不多；给了由它决定显示什么，拿得到脚本、回到某行与「项目变了」", async () => {
    setCommandReply("creatorRecordingCheck", { microphone: { kind: "available" }, transcriber: { kind: "available" } });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    const bare = show({ tab: "recording" });
    const openOnly = t("workspace:creator.recording.openOnly");
    await screen.findByRole("button", { name: openOnly });
    const panel = screen.getByRole("tabpanel");
    expect([...panel.children].map((child) => child.className)).toEqual(["luna-recording"]);
    expect(bare.projectNav.onChanged).not.toHaveBeenCalled();
    cleanup();

    let slot: RecordingSlot | null = null;
    const { onPane, projectNav, goTo } = show({ tab: "recording" }, project(), (recording) => {
      slot = recording;
      return createElement("div", { "data-testid": "wrapped" }, recording.panel);
    });
    expect(within(await screen.findByTestId("wrapped")).getByRole("button", { name: openOnly })).toBeTruthy();
    expect(slot).toMatchObject({ home: HOME, script: "Creator/P/P-脚本.md" });
    act(() => slot?.onOpenScriptAt(6));
    expect(onPane).toHaveBeenCalledWith({ tab: "script" });
    const read = commandMock("creatorProject").mock.calls.length;
    act(() => slot?.onProjectChanged());
    expect(projectNav.onChanged).toHaveBeenCalledWith(HOME);
    await waitFor(() => expect(commandMock("creatorProject").mock.calls.length).toBe(read + 1));
    goTo({ tab: "publish" });
    await waitFor(() => expect(screen.queryByTestId("wrapped")).toBeNull());
  });

  it("录制页签：麦克风被拒绝过，主按钮直接打开系统的麦克风设置", async () => {
    setCommandReply("creatorRecordingCheck", {
      microphone: { kind: "needs_attention", reason: "microphone_permission_denied", repair: { kind: "open_microphone_settings" } },
      transcriber: { kind: "available" },
    });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    setCommandReply("openPermissionSettings", null);
    show({ tab: "recording" });
    fireEvent.click(await screen.findByRole("button", { name: t("onboarding:permission_recovery.microphone.settings") }));
    expect(commandMock("openPermissionSettings")).toHaveBeenCalledWith("microphone");
  });

  it("录制页签：缺的那一项应用补不了（麦克风被占着），主按钮仍是跟读、点不动", async () => {
    setCommandReply("creatorRecordingCheck", {
      microphone: { kind: "unavailable", reason: "audio_busy" },
      transcriber: { kind: "available" },
    });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    show({ tab: "recording" });
    expect(await screen.findByText(t("workspace:create.reason.audioBusy"))).toBeTruthy();
    const start = screen.getByRole("button", { name: t("workspace:creator.recording.enableFollow") }) as HTMLButtonElement;
    expect(start.disabled).toBe(true);
  });

  it("页头「导入成片…」直接选文件，排进任务后去发布页签；取消就留在原地", async () => {
    setCommandReply("creatorRecordingCheck", { microphone: { kind: "available" }, transcriber: { kind: "available" } });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    setCommandReply("pickMediaFiles", { status: "ok", data: [] });
    setCommandReply("taskEstimate", null);
    setCommandReply("creatorImportFinalCut", { status: "ok", data: 1 });
    const { onPane } = show({ tab: "recording" }, project({ stage: "editing", next_action: "import_final_cut" }));
    const button = (await screen.findByRole("button", { name: t("workspace:creator.nextAction.import_final_cut") })) as HTMLButtonElement;
    fireEvent.click(button);
    await waitFor(() => expect(commandMock("pickMediaFiles")).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(button.disabled).toBe(false));
    expect(onPane).not.toHaveBeenCalled();
    setCommandReply("pickMediaFiles", { status: "ok", data: ["/Users/me/成片.mp4"] });
    fireEvent.click(button);
    await waitFor(() => expect(onPane).toHaveBeenCalledWith({ tab: "publish" }));
    expect(commandMock("creatorImportFinalCut")).toHaveBeenCalledWith(HOME, ["/Users/me/成片.mp4"]);
  });

  it("页头导入成片失败：在页头下面说清，不换页", async () => {
    setCommandReply("creatorRecordingCheck", { microphone: { kind: "available" }, transcriber: { kind: "available" } });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    setCommandReply("pickMediaFiles", { status: "ok", data: ["/Users/me/成片.mp4"] });
    setCommandReply("taskEstimate", null);
    setCommandReply("creatorImportFinalCut", { status: "error", error: "CREATOR_NOT_A_PROJECT: 这不是视频项目" });
    const { onPane } = show({ tab: "recording" }, project({ stage: "editing", next_action: "import_final_cut" }));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.nextAction.import_final_cut") }));
    expect(await screen.findByText(/这不是视频项目/)).toBeTruthy();
    expect(onPane).not.toHaveBeenCalled();
  });

  it("录制页签：麦克风与转写都就绪时「开始跟读」打开提词器并直接开跟读", async () => {
    setCommandReply("creatorRecordingCheck", { microphone: { kind: "available" }, transcriber: { kind: "available" } });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    setCommandReply("teleprompterOpen", { status: "ok", data: null });
    setCommandReply("listSettings", {
      status: "ok",
      data: [{ key: "teleprompter.follow_enabled", current_value: { kind: "bool", value: true }, control: { kind: "toggle" } }],
    });
    show({ tab: "recording" });
    const start = (await screen.findByRole("button", { name: t("workspace:creator.recording.startFollow") })) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    // 都就绪、也没有重来标记：不列「就绪」，也不摆空的一节。
    expect(screen.queryByRole("list", { name: t("workspace:creator.recording.check") })).toBeNull();
    expect(screen.queryByText(t("workspace:creator.recording.retakes"))).toBeNull();
    fireEvent.click(start);
    await waitFor(() => expect(commandMock("teleprompterOpen")).toHaveBeenCalledWith("Creator/P/P-脚本.md", true));
    expect(commandMock("setSetting")).not.toHaveBeenCalled();
  });

  it("录制页签：跟读关着（默认）时一键「开启跟读并开始」——先写开关再开跟读", async () => {
    setCommandReply("creatorRecordingCheck", { microphone: { kind: "available" }, transcriber: { kind: "available" } });
    setCommandReply("creatorScriptRetakes", { status: "ok", data: [] });
    setCommandReply("teleprompterOpen", { status: "ok", data: null });
    setCommandReply("listSettings", { status: "ok", data: [] });
    setCommandReply("setSetting", { status: "ok", data: null });
    show({ tab: "recording" });
    const start = (await screen.findByRole("button", { name: t("workspace:creator.recording.enableFollow") })) as HTMLButtonElement;
    await waitFor(() => expect(start.disabled).toBe(false));
    fireEvent.click(start);
    await waitFor(() => expect(commandMock("teleprompterOpen")).toHaveBeenCalledWith("Creator/P/P-脚本.md", true));
    expect(commandMock("setSetting")).toHaveBeenCalledWith("teleprompter.follow_enabled", { kind: "bool", value: true });
  });

  it("脚本页签放脚本的编辑器；发布页签放发布包、没有编辑器", async () => {
    show({ tab: "script" });
    await waitFor(() => expect(screen.getByTestId("editor").textContent).toBe("Creator/P/P-脚本.md"));
    cleanup();
    const { onActiveDocument } = show({ tab: "publish" });
    expect(await screen.findByTestId("publish")).toBeTruthy();
    expect(screen.queryByTestId("editor")).toBeNull();
    expect(onActiveDocument).toHaveBeenLastCalledWith(null);
  });

  it("页签兼做进度：前面的打勾、正在做的一个点、后面的不标", async () => {
    show();
    const tab = async (key: string) => screen.findByRole("tab", { name: t(`workspace:creator.project.tab.${key}`) });
    await waitFor(async () => expect((await tab("script")).title).toBe(t("workspace:creator.project.progress.current")));
    expect((await tab("overview")).title).toBe("");
    expect((await tab("research")).title).toBe(t("workspace:creator.project.progress.done"));
    expect((await tab("publish")).title).toBe("");
  });

  it("换页签时重取；阶段往前推了一步就让侧栏与看板跟着换", async () => {
    const { goTo, projectNav } = show({ tab: "script" });
    await waitFor(() => expect(commandMock("creatorProject")).toHaveBeenCalledTimes(1));
    setCommandReply("creatorProject", { status: "ok", data: project({ stage: "recording", next_action: "start_follow", advanced: true }) });
    act(() => goTo({ tab: "overview" }));
    await waitFor(() => expect(projectNav.onChanged).toHaveBeenCalledWith(HOME));
    expect(await screen.findByRole("button", { name: t("workspace:creator.nextAction.start_follow") })).toBeTruthy();
  });

  it("「下一步」带去该做的页签；已经站在那里就不放第二颗实色按钮", async () => {
    const cases = [
      ["writing", "write_script", "script"],
      ["recording", "start_follow", "recording"],
      ["publishing", "open_publish", "publish"],
      ["published", "distribute", "distribute"],
    ] as const;
    for (const [stage, action, tab] of cases) {
      const name = t(`workspace:creator.nextAction.${action}`);
      const { onPane, goTo } = show({ tab: "overview" }, project({ stage, next_action: action }));
      fireEvent.click(await screen.findByRole("button", { name }));
      expect(onPane).toHaveBeenCalledWith({ tab });
      act(() => goTo({ tab }));
      expect(screen.queryByRole("button", { name })).toBeNull();
      cleanup();
    }
  });

  it("研究阶段：概览里已有「添加来源」，页头不再放；别的页签上点了打开同一个对话框", async () => {
    const data = project({ stage: "research", next_action: "import_material" });
    const name = t("workspace:creator.nextAction.import_material");
    const { goTo } = show({ tab: "overview" }, data);
    // 只有「材料」标题旁的那一颗。
    await waitFor(() => expect(screen.getAllByRole("button", { name: t("workspace:creator.overview.addSources") })).toHaveLength(1));
    act(() => goTo({ tab: "research" }));
    fireEvent.click(await screen.findByRole("button", { name }));
    expect(await screen.findByRole("dialog", { name: t("workspace:creator.addSources.title") })).toBeTruthy();
  });

  it("发布清单齐了：「标记为已发布」才改阶段——应用不替用户判断发没发", async () => {
    setCommandReply("creatorSetProjectStage", {
      status: "ok",
      data: { view: "board", stages: [], hidden_stages: [], projects: [], archived: [] },
    });
    const { projectNav } = show({ tab: "publish" }, project({ stage: "publishing", next_action: "mark_published" }));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.nextAction.mark_published") }));
    await waitFor(() => expect(commandMock("creatorSetProjectStage")).toHaveBeenCalledWith(HOME, "published"));
    await waitFor(() => expect(projectNav.onChanged).toHaveBeenCalledWith(HOME));
  });

  it("主页、研究、脚本跟着项目改名，编辑器里不单独给；临时打开的一篇可以", async () => {
    const { goTo } = show({ tab: "script" });
    await waitFor(() => expect(screen.getByTestId("editor").dataset.renamable).toBe("false"));
    act(() => goTo({ tab: "doc", path: "Creator/P/素材/访谈.md" }));
    expect(screen.getByTestId("editor").dataset.renamable).toBe("true");
  });

  it("从项目里点开的其它笔记是一张可关的卡片，关掉回概览", async () => {
    const { onPane } = show({ tab: "doc", path: "Creator/P/素材/访谈.md" });
    await waitFor(() => expect(screen.getByTestId("editor").textContent).toBe("Creator/P/素材/访谈.md"));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.project.closeDoc") }));
    expect(onPane).toHaveBeenCalledWith({ tab: "overview" });
  });

  it("一篇笔记落在哪个页签：主页、研究、脚本各回自己的页签，其余作为临时页签", () => {
    const data = project();
    expect(paneFor(HOME, HOME, data)).toEqual({ tab: "overview" });
    expect(paneFor("Creator/P/P-研究.md", HOME, data)).toEqual({ tab: "research" });
    expect(paneFor("Creator/P/P-脚本.md", HOME, data)).toEqual({ tab: "script" });
    expect(paneFor("Notes/别处.md", HOME, data)).toEqual({ tab: "doc", path: "Notes/别处.md" });
  });

  it("更多 = 项目菜单：重命名交给宿主跟到新主页", async () => {
    setCommandReply("creatorRenameProject", { status: "ok", data: "Creator/新名/新名.md" });
    const { projectNav } = show({ tab: "script" });
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.project.more.label") }));
    const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent);
    // 已经在项目里：不列「打开项目」，换成「在笔记中打开」。
    expect(items).toEqual([
      t("workspace:creator.page.openInNotes"),
      t("workspace:creator.projectMenu.moveTo"),
      t("workspace:creator.projectMenu.date"),
      t("workspace:creator.projectMenu.channels"),
      t("workspace:creator.projectMenu.rename"),
      t("common:menu.revealInFileManager"),
      t("workspace:creator.projectMenu.archive"),
      t("workspace:creator.projectMenu.delete"),
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: t("workspace:creator.projectMenu.rename") }));
    const dialog = within(await screen.findByRole("dialog"));
    fireEvent.change(dialog.getByRole("textbox"), { target: { value: "新名" } });
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.projectMenu.renameConfirm") }));
    await waitFor(() => expect(commandMock("creatorRenameProject")).toHaveBeenCalledWith(HOME, "新名"));
    await waitFor(() => expect(projectNav.onRenamed).toHaveBeenCalledWith(HOME, "Creator/新名/新名.md"));
  });

  it("更多 = 项目菜单：归档后页头写明「已归档」，菜单里换成「取消归档」", async () => {
    setCommandReply("creatorSetArchived", {
      status: "ok",
      data: { view: "board", stages: [], hidden_stages: [], projects: [], archived: [] },
    });
    const { projectNav } = show();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.project.more.label") }));
    setCommandReply("creatorProject", { status: "ok", data: project({ archived: true }) });
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.archive") }));
    await waitFor(() => expect(commandMock("creatorSetArchived")).toHaveBeenCalledWith(HOME, true));
    // 归档只写主页标记、库版本不变：要宿主重读看板，侧栏才跟得上（真机发现）。
    await waitFor(() => expect(projectNav.onChanged).toHaveBeenCalledWith(HOME));
    expect(await screen.findByText(t("workspace:creator.project.more.archivedStatus"))).toBeTruthy();
    expect(await screen.findByText(t("workspace:creator.projectMenu.archivedNotice"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.project.more.label") }));
    expect(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.restore") })).toBeTruthy();
  });

  it("删除项目：不先问，交给笔记删除同一条通道，宿主回看板", async () => {
    setCommandReply("creatorProjectDeletion", { status: "ok", data: ["Creator/P"] });
    setCommandReply("vaultDelete", {
      status: "ok",
      data: { deleted: ["Creator/P"], failed: [], undo: { trash_ids: ["1"], research_links: [] } },
    });
    const { projectNav } = show();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.project.more.label") }));
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.projectMenu.delete") }));
    await waitFor(() => expect(commandMock("vaultDelete")).toHaveBeenCalledWith(["Creator/P"]));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    await waitFor(() => expect(projectNav.onDeleted).toHaveBeenCalledWith(HOME, ["Creator/P"]));
  });

  it("起草脚本会切到脚本页：写到哪、参考了哪几篇在新页签上照样看得到", async () => {
    setCommandReply("creatorDraftScript", {
      status: "ok",
      data: {
        path: "Creator/P/P-脚本.md",
        into_script: true,
        library: { sources: [{ path: "经验/上期复盘.md", title: "上期复盘" }], failed: false },
      },
    });
    setCommandReply("processingQueueSnapshot", []);
    const { onPane, goTo } = show({ tab: "publish" });
    onPane.mockImplementation(goTo);
    const source = { path: "Creator/P/素材/访谈.md", title: "访谈", modified_ms: 3, group: "sources", kind: "text", removable: false, started: true };
    setCommandReply("creatorProjectOverview", { status: "ok", data: { stage: "writing", items: [source], exports: [] } });
    act(() => goTo({ tab: "overview" }));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.overview.actions") }));
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.overview.fromBrief") }));
    const dialog = within(await screen.findByRole("dialog", { name: t("workspace:creator.research.nextTitle") }));
    fireEvent.click(dialog.getByRole("button", { name: t("workspace:creator.research.draft") }));
    await waitFor(() => expect(onPane).toHaveBeenCalledWith({ tab: "script" }));
    expect(
      await screen.findByText(
        t("workspace:creator.overview.scriptLibrary", {
          drafted: t("workspace:creator.overview.scriptDrafted"),
          titles: "上期复盘",
        }),
      ),
    ).toBeTruthy();
  });
});
