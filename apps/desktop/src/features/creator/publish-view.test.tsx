// @vitest-environment happy-dom
/**
 * 发布包页（ADR-162 ⑪，PRD-19-018~020）：成片候选、字幕一次出齐。
 * 写哪几份、文件名、简繁转换都在 Rust；这里只验命令的入参与结果的呈现。
 * 分步清单（ADR-165 ⑧，PRD-19-039）：步骤、完成度、前置与检查都按 Rust 给的那一份渲染。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type {
  PublishChecklistDto,
  PublishStepDto,
  PublishStepStateDto,
} from "../../ipc/bindings";
import type { ChannelDto, PublishSourceDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { PublishView } from "./PublishView";

afterEach(cleanup);
beforeEach(async () => {
  resetBindingsDouble();
  // 默认有 AI 可用；快照存在模块里，先换成这一条的再挂载。
  setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture() });
  await refreshComputeStatus();
  // 译成哪种语言的选项来自设置注册表；这里不关心有哪些，给空表即可。
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("processingQueueSnapshot", []);
  // 边改边查的默认回答：没有问题。
  setCommandReply("creatorCheckChapters", { issues: [], fixed: null });
  setCommandReply("creatorCheckPackage", { status: "ok", data: [] });
  setCommandReply("creatorPackage", { status: "ok", data: null });
  setCommandReply("creatorChapters", { status: "ok", data: null });
  setCommandReply("creatorChannels", { status: "ok", data: CATALOG });
  // 「我的渠道」：YouTube 与 B 站，都是新项目默认。
  setCommandReply("creatorChannelFavorites", { status: "ok", data: FAVORITES });
});
const FAVORITES = [
  { id: "youtube", default: true },
  { id: "bilibili", default: true },
];
const CATALOG: ChannelDto[] = [
  { id: "youtube", name: null, format: "long_video", limits: { title_max: 100, body_max: 5000, tags_max: null, tag_max: null, clip_max_secs: null }, style: null, builtin: true, ai_notice: true },
  { id: "bilibili", name: null, format: "long_video", limits: { title_max: 80, body_max: 2000, tags_max: 10, tag_max: 20, clip_max_secs: null }, style: null, builtin: true, ai_notice: true },
  { id: "douyin", name: null, format: "short_video", limits: { title_max: null, body_max: null, tags_max: null, tag_max: null, clip_max_secs: null }, style: null, builtin: true, ai_notice: true },
  { id: "podcast", name: null, format: "audio", limits: { title_max: null, body_max: null, tags_max: null, tag_max: null, clip_max_secs: null }, style: null, builtin: true, ai_notice: true },
];

/** 测试里点名一步：`package:<渠道>` 是那个渠道的包装。 */
type StepName = "final_cut" | "subtitles" | "chapters" | "check" | `package:${string}`;

function stepOf(name: StepName): PublishStepDto {
  return name.startsWith("package:")
    ? { kind: "package", channel: name.slice("package:".length) }
    : { kind: name as "final_cut" | "subtitles" | "chapters" | "check" };
}

/** 一步在界面上的名字（渠道包装带渠道名）。 */
function stepName(name: StepName): string {
  return name.startsWith("package:")
    ? t("workspace:creator.publish.step.package", {
        channel: t(`workspace:creator.channel.${name.slice("package:".length)}`),
      })
    : t(`workspace:creator.publish.step.${name}`);
}


/** 页面上的某一节（按它的标题找），同名按钮在不同节里各有一个。 */
function section(titleKey: string) {
  return within(screen.getByRole("region", { name: t(titleKey) }));
}

const CUT: PublishSourceDto = {
  path: "Creator/P/成片.md",
  title: "成片定稿",
  modified_ms: 2,
  duration_secs: 75,
  has_translation: true,
};

/** 任务面板里的一条音视频导入（只写这一页读的那几格）。 */
function importTask(id: string, label: string, folder: string | null, status: unknown) {
  return { id, kind: "import", label, note_rel: null, folder, status };
}

/** Rust 给的清单：默认 YouTube 与 B 站都发、每步都没做、不缺成片；短视频渠道没有包装一步。 */
function checklist(
  channels: string[] = ["youtube", "bilibili"],
  patch: Partial<Record<StepName, Partial<PublishStepStateDto>>> = {},
  checks: PublishChecklistDto["checks"] = [],
): PublishChecklistDto {
  const order: StepName[] = [
    "final_cut",
    "subtitles",
    "chapters",
    ...channels.filter((channel) => channel !== "douyin").map((channel) => `package:${channel}` as const),
    "check",
  ];
  const steps = order.map((name) => ({ step: stepOf(name), done: false, blocked_by: null, issues: 0, ...patch[name] }));
  return {
    channels,
    steps,
    done: steps.filter((step) => step.done).length,
    total: steps.length,
    checks,
  };
}

/** 点步骤列里的一步。 */
function goToStep(name: StepName) {
  const nav = within(screen.getByRole("navigation", { name: t("workspace:creator.publish.stepsLabel") }));
  fireEvent.click(nav.getByText(stepName(name)));
}

function renderView(
  sources: PublishSourceDto[],
  onOpenNote: (path: string) => void = () => {},
  onOpenTasks: () => void = () => {},
  list: PublishChecklistDto = checklist(),
) {
  setCommandReply("creatorPublishSources", { status: "ok", data: sources });
  setCommandReply("creatorPublishChecklist", { status: "ok", data: list });
  return render(
    withI18n(
      createElement(ConfirmHost, null, createElement(ContextMenuHost, null, createElement(PublishView, {
          home: "Creator/P/P.md",
          onOpenTasks,
          onOpenNote,
        })),
      ),
    ),
  );
}

describe("发布包页", () => {
  it("列出成片，按选定的格式、字形与 BCC 一次导出，并列出写了哪些文件", async () => {
    setCommandReply("creatorExportSubtitles", {
      status: "ok",
      data: { folder: "Creator/P/发布", files: ["Creator/P/发布/P.zh-Hant-TW.srt", "Creator/P/发布/P.en.srt"] },
    });
    renderView([CUT]);
    expect(await screen.findByText("成片定稿")).toBeTruthy();
    expect(screen.getByText("1:15")).toBeTruthy();
    goToStep("subtitles");
    fireEvent.click(screen.getByRole("radio", { name: t("transcribe:exportOptions.han_traditional_taiwan") }));
    fireEvent.click(screen.getByRole("checkbox", { name: t("workspace:creator.publish.bcc") }));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.export") }));
    await waitFor(() => expect(screen.getByText("P.en.srt")).toBeTruthy());
    expect(commandMock("creatorExportSubtitles")).toHaveBeenCalledWith(
      "Creator/P/P.md",
      "Creator/P/成片.md",
      "srt",
      true,
      "traditional_taiwan",
    );
    expect(screen.getByText("P.zh-Hant-TW.srt")).toBeTruthy();
  });

  it("没有译文：在字幕这一步说清只导出原文，「翻译」就在这里；失败也在这里说", async () => {
    setCommandReply("enqueueTranslate", { status: "error", error: "VAULT_NOT_FOUND: Creator/P/成片.md" });
    renderView([{ ...CUT, has_translation: false }]);
    await screen.findByText("成片定稿");
    goToStep("subtitles");
    const subtitles = section("workspace:creator.publish.subtitles");
    expect(subtitles.getByText(t("workspace:creator.publish.subtitlesSourceOnly"))).toBeTruthy();
    fireEvent.click(subtitles.getByRole("button", { name: t("workspace:creator.publish.translate") }));
    expect(await subtitles.findByText(/成片\.md/)).toBeTruthy();
    expect(commandMock("enqueueTranslate")).toHaveBeenCalledWith("Creator/P/成片.md", "smart");
    // 成片那一步不再摆「翻译」。
    const finalCut = within(document.getElementById("publish-step-final_cut") as HTMLElement);
    expect(finalCut.queryByRole("button", { name: t("workspace:creator.publish.translate"), hidden: true })).toBeNull();
  });

  it("正在翻译：字幕这一步看得到进度，不再摆「翻译」；失败了两样都在", async () => {
    const translating = (status: unknown) => ({ id: "1", kind: "translate", label: "翻译：成片定稿", note_rel: "Creator/P/成片.md", folder: null, status });
    setCommandReply("processingQueueSnapshot", [translating({ state: "queued" })]);
    const onOpenTasks = vi.fn();
    const first = renderView([{ ...CUT, has_translation: false }], () => {}, onOpenTasks);
    await screen.findByText("成片定稿");
    goToStep("subtitles");
    const chip = await section("workspace:creator.publish.subtitles").findByText(t("workspace:creator.page.status.queued"));
    fireEvent.click(chip.closest("button") as HTMLButtonElement);
    expect(onOpenTasks).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("button", { name: t("workspace:creator.publish.translate") })).toBeNull();
    first.unmount();
    setCommandReply("processingQueueSnapshot", [translating({ state: "failed", data: { code: "X", detail: "", retryable: true } })]);
    renderView([{ ...CUT, has_translation: false }]);
    await screen.findByText("成片定稿");
    goToStep("subtitles");
    const subtitles = section("workspace:creator.publish.subtitles");
    expect(await subtitles.findByText(t("workspace:creator.page.status.failed"))).toBeTruthy();
    expect(subtitles.getByRole("button", { name: t("workspace:creator.publish.translate") })).toBeTruthy();
  });

  it("成片齐了：这一步的主按钮带去下一个没做完的那一步", async () => {
    renderView([CUT], () => {}, () => {}, checklist(undefined, { final_cut: { done: true }, subtitles: { done: true } }));
    await screen.findByText("成片定稿");
    goToStep("final_cut");
    const next = t("workspace:creator.publish.check.goTo", { step: stepName("chapters") });
    const button = section("workspace:creator.publish.sources").getByRole("button", { name: next });
    expect(button.className).toContain("luna-btn--primary");
    fireEvent.click(button);
    expect(section("workspace:creator.publish.chapters.title")).toBeTruthy();
  });

  it("每一步最多一个主按钮：有没有成片、写没写文字都一样", async () => {
    const primaries = () => document.querySelectorAll(".luna-publish__pane:not([hidden]) .luna-btn--primary").length;
    const steps: StepName[] = ["final_cut", "subtitles", "chapters", "package:youtube", "check"];
    const empty = renderView([], () => {}, () => {}, checklist(["youtube"], {
      subtitles: { blocked_by: { kind: "final_cut" } },
      chapters: { blocked_by: { kind: "final_cut" } },
      "package:youtube": { blocked_by: { kind: "final_cut" } },
    }));
    await screen.findByText(t("workspace:creator.publish.noSources"));
    const count = () => steps.map((step) => (goToStep(step), primaries()));
    expect(count()).toEqual([1, 1, 1, 1, 0]);
    empty.unmount();
    renderView([CUT], () => {}, () => {}, checklist(["youtube"], { final_cut: { done: true } }));
    await screen.findByText("成片定稿");
    expect(count()).toEqual([1, 1, 1, 1, 0]);
    for (const name of [t("workspace:creator.publish.chapters.title"), t("workspace:creator.publish.package.titles")]) {
      fireEvent.change(screen.getByRole("textbox", { name, hidden: true }), { target: { value: "0:00 每步一个" } });
    }
    expect(count()).toEqual([1, 1, 1, 1, 0]);
    // 没存的文字按项目记在模块里：存掉，不带进下一条用例。
    setCommandReply("creatorSaveChapters", { status: "ok", data: "Creator/P/P-发布.md" });
    setCommandReply("creatorSavePackage", { status: "ok", data: "Creator/P/P-发布.md" });
    const saves = screen.getAllByRole("button", { name: t("workspace:creator.publish.common.save"), hidden: true });
    saves.forEach((button) => fireEvent.click(button));
    await waitFor(() => expect(screen.getAllByText(/P-发布/)).toHaveLength(2));
  });

  it("还没有成片：主按钮就是「导入成片…」，选好的文件交给 Rust 建进这个项目；取消就什么都不排", async () => {
    setCommandReply("pickMediaFiles", { status: "ok", data: [] });
    setCommandReply("taskEstimate", null);
    setCommandReply("creatorImportFinalCut", { status: "ok", data: 1 });
    const onOpenTasks = vi.fn();
    renderView([], () => {}, onOpenTasks);
    const button = (await screen.findByRole("button", { name: t("workspace:creator.publish.importFinalCut") })) as HTMLButtonElement;
    expect(button.className).toContain("luna-btn--primary");
    fireEvent.click(button);
    await waitFor(() => expect(commandMock("pickMediaFiles")).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(button.disabled).toBe(false));
    expect(commandMock("creatorImportFinalCut")).not.toHaveBeenCalled();
    setCommandReply("pickMediaFiles", { status: "ok", data: ["/Users/me/成片.mp4"] });
    fireEvent.click(button);
    await waitFor(() => expect(commandMock("creatorImportFinalCut")).toHaveBeenCalledWith("Creator/P/P.md", ["/Users/me/成片.mp4"]));
    // 进度就在这一页，不再弹出任务面板盖住它。
    expect(onOpenTasks).not.toHaveBeenCalled();
  });

  it("导入后这一页看得到正在转写的那一份；别的项目、素材文件夹里的不算", async () => {
    setCommandReply("processingQueueSnapshot", [
      importTask("1", "第一期-成片.mp4", "Creator/P", { state: "running", data: { step: "transcribing", done: 1, total: 4 } }),
      importTask("2", "访谈.m4a", "Creator/P/素材", { state: "queued" }),
      importTask("3", "别的.mp4", "Creator/Q", { state: "queued" }),
      importTask("4", "没指定.mp4", null, { state: "queued" }),
    ]);
    const onOpenTasks = vi.fn();
    renderView([], () => {}, onOpenTasks);
    const row = (await screen.findByText("第一期-成片.mp4")).closest("button") as HTMLButtonElement;
    expect(within(row).getByText(t("workspace:processing.phase.transcribing"))).toBeTruthy();
    for (const other of ["访谈.m4a", "别的.mp4", "没指定.mp4"]) expect(screen.queryByText(other)).toBeNull();
    // 已经在转写了，就不再说「还没有成片」；步骤列也写转写中。
    expect(screen.queryByText(t("workspace:creator.publish.noSources"))).toBeNull();
    const nav = within(screen.getByRole("navigation", { name: t("workspace:creator.publish.stepsLabel") }));
    expect(nav.getByText(t("workspace:processing.phase.transcribing"))).toBeTruthy();
    expect(screen.getByRole("button", { name: t("workspace:creator.publish.importAnother") })).toBeTruthy();
    fireEvent.click(row);
    expect(onOpenTasks).toHaveBeenCalledTimes(1);
  });

  it("转写失败的那一份留在这里，点它去任务面板看原因、重试；做完或取消的不留", async () => {
    setCommandReply("processingQueueSnapshot", [
      importTask("1", "坏的.mp4", "Creator/P", { state: "failed", data: { code: "X", detail: "x", retryable: true } }),
      importTask("2", "好的.mp4", "Creator/P", { state: "done", data: { note_rel: "Creator/P/好的.md" } }),
      importTask("3", "算了.mp4", "Creator/P", { state: "cancelled" }),
    ]);
    renderView([CUT]);
    const row = (await screen.findByText("坏的.mp4")).closest("button") as HTMLButtonElement;
    expect(within(row).getByText(t("workspace:creator.page.status.failed"))).toBeTruthy();
    expect(screen.queryByText("好的.mp4")).toBeNull();
    expect(screen.queryByText("算了.mp4")).toBeNull();
  });

  it("项目里还没有成片：说清怎么放进来，导出按钮不可用", async () => {
    renderView([]);
    expect(await screen.findByText(t("workspace:creator.publish.noSources"))).toBeTruthy();
    goToStep("subtitles");
    expect(
      (screen.getByRole("button", { name: t("workspace:creator.publish.export") }) as HTMLButtonElement).disabled,
    ).toBe(true);
  });
});

describe("发布包页 · 章节", () => {
  it("生成后可直接改的文字与问题都来自 Rust；能修的给「按建议修正」；写进发布笔记后可打开", async () => {
    setCommandReply("creatorGenerateChapters", {
      status: "ok",
      data: {
        text: "0:05 开场\n0:20 正文",
        check: { issues: [{ kind: "first_not_at_zero" }, { kind: "too_few", count: 2 }], fixed: "0:00 开场\n0:20 正文" },
        duration_ms: 75000,
      },
    });
    setCommandReply("creatorCheckChapters", {
      issues: [{ kind: "too_few", count: 2 }],
      fixed: null,
    });
    setCommandReply("creatorSaveChapters", { status: "ok", data: "Creator/P/P-发布.md" });
    const onOpenNote = vi.fn();
    renderView([CUT], onOpenNote);
    await screen.findByText("成片定稿");
    goToStep("chapters");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.chapters.generate") }));
    const box = (await screen.findByDisplayValue(/0:05 开场/)) as HTMLTextAreaElement;
    expect(commandMock("creatorGenerateChapters")).toHaveBeenCalledWith("Creator/P/P.md", "Creator/P/成片.md", null);
    expect(screen.getByText(t("workspace:creator.publish.chapters.issue.firstNotAtZero"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.chapters.fix") }));
    expect(box.value).toBe("0:00 开场\n0:20 正文");
    // 改过的文字按停手后的检查结果显示问题（时长取自成片）。
    await waitFor(() => expect(commandMock("creatorCheckChapters")).toHaveBeenCalledWith("0:00 开场\n0:20 正文", 75000));
    await waitFor(() =>
      expect(screen.getByText(t("workspace:creator.publish.chapters.issue.tooFew", { count: 2 }))).toBeTruthy(),
    );
    const chapters = section("workspace:creator.publish.chapters.title");
    // 有了文字，主按钮换成「写进发布笔记」，再生成退成次要的一颗。
    expect(chapters.queryByRole("button", { name: t("workspace:creator.publish.chapters.generate") })).toBeNull();
    expect(chapters.getByRole("button", { name: t("workspace:creator.publish.common.regenerate") }).className).toContain("luna-btn--secondary");
    fireEvent.click(chapters.getByRole("button", { name: t("workspace:creator.publish.common.save") }));
    fireEvent.click(await chapters.findByRole("button", { name: t("workspace:creator.publish.common.open") }));
    expect(commandMock("creatorSaveChapters")).toHaveBeenCalledWith("Creator/P/P.md", "0:00 开场\n0:20 正文");
    expect(onOpenNote).toHaveBeenCalledWith("Creator/P/P-发布.md");
  });

  it("模型不可用：如实报错，文字框保持空", async () => {
    setCommandReply("creatorGenerateChapters", { status: "error", error: "CREATOR_CHAPTERS_PARSE: x" });
    renderView([CUT]);
    await screen.findByText("成片定稿");
    goToStep("chapters");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.chapters.generate") }));
    await waitFor(() =>
      expect((screen.getByRole("textbox", { name: t("workspace:creator.publish.chapters.title") }) as HTMLTextAreaElement).value).toBe(""),
    );
    expect(commandMock("creatorGenerateChapters")).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["没登录、也没下载模型：去登录是主按钮，也可以下载本机模型", {}, "signIn", ["settings://account", "settings://ai/models"]],
    ["登录了但选了只用本机：登录解决不了，只给下载", { location: "official_cloud" }, "model", ["settings://ai/models"]],
    ["开着严格本地：只给下载", { location: "strict_local" }, "model", ["settings://ai/models"]],
  ] as const)("缺 AI · %s", async (_name, patch, hint, routes) => {
    setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: ["chat", "translate"], ...patch }) });
    await refreshComputeStatus();
    const went: string[] = [];
    const listen = (event: Event) => {
      event.preventDefault();
      went.push((event as CustomEvent<string>).detail);
    };
    window.addEventListener(NAVIGATE_EVENT, listen);
    renderView([{ ...CUT, has_translation: false }]);
    await screen.findByText("成片定稿");
    goToStep("chapters");
    const chapters = section("workspace:creator.publish.chapters.title");
    const generate = t("workspace:creator.publish.chapters.generate");
    expect(chapters.getByText(t(`common:aiGate.${hint}`, { what: generate }))).toBeTruthy();
    expect(chapters.queryByRole("button", { name: generate })).toBeNull();
    const buttons = chapters
      .getAllByRole("button")
      .filter((button) => [t("common:failure.action.sign_in"), t("common:failure.action.download_model")].includes(button.textContent ?? ""));
    expect(buttons.map((button) => button.className.includes("luna-btn--primary"))).toEqual(routes.map((_route, index) => index === 0));
    buttons.forEach((button) => fireEvent.click(button));
    expect(went).toEqual(routes);
    // 自己写的照样能写、能存；有了文字主按钮就是「写进发布笔记」。
    fireEvent.change(chapters.getByRole("textbox", { name: t("workspace:creator.publish.chapters.title") }), { target: { value: "0:00 自己写" } });
    expect(chapters.queryByText(t(`common:aiGate.${hint}`, { what: generate }))).toBeNull();
    expect(chapters.queryByRole("button", { name: t("workspace:creator.publish.common.regenerate") })).toBeNull();
    setCommandReply("creatorSaveChapters", { status: "ok", data: "Creator/P/P-发布.md" });
    fireEvent.click(chapters.getByRole("button", { name: t("workspace:creator.publish.common.save") }));
    expect(await chapters.findByText(t("workspace:creator.publish.chapters.saved", { note: "P-发布" }))).toBeTruthy();
    // 字幕那一步：导出原文不用 AI，翻译才缺。
    goToStep("subtitles");
    const subtitles = section("workspace:creator.publish.subtitles");
    expect((subtitles.getByRole("button", { name: t("workspace:creator.publish.export") }) as HTMLButtonElement).disabled).toBe(false);
    expect(subtitles.getByText(t(`common:aiGate.${hint}`, { what: t("workspace:creator.publish.translate") }))).toBeTruthy();
    expect(subtitles.queryByRole("button", { name: t("workspace:creator.publish.translate") })).toBeNull();
    window.removeEventListener(NAVIGATE_EVENT, listen);
  });

  it("只下载了翻译模型：翻译照常能用，生成章节仍说缺什么", async () => {
    setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: ["chat"] }) });
    await refreshComputeStatus();
    renderView([{ ...CUT, has_translation: false }]);
    await screen.findByText("成片定稿");
    goToStep("subtitles");
    expect(section("workspace:creator.publish.subtitles").getByRole("button", { name: t("workspace:creator.publish.translate") })).toBeTruthy();
    goToStep("package:youtube");
    expect(section(stepName("package:youtube")).getByRole("button", { name: t("common:failure.action.sign_in") })).toBeTruthy();
  });

  it("打开时从发布笔记里「章节」一节填回；没存的草稿跟着项目走，换一篇成片也还在", async () => {
    setCommandReply("creatorCheckChapters", { issues: [], fixed: null });
    setCommandReply("creatorChapters", { status: "ok", data: "0:00 已写的开场" });
    renderView([CUT, { ...CUT, path: "Creator/P/旧版.md", title: "旧版成片" }]);
    await screen.findByText("成片定稿");
    goToStep("chapters");
    const box = (await screen.findByDisplayValue("0:00 已写的开场")) as HTMLTextAreaElement;
    expect(commandMock("creatorChapters")).toHaveBeenCalledWith("Creator/P/P.md");
    fireEvent.change(box, { target: { value: "0:00 改过的开场" } });
    goToStep("final_cut");
    fireEvent.click(screen.getByText("旧版成片"));
    goToStep("chapters");
    expect(box.value).toBe("0:00 改过的开场");
  });

  it("离开页面再回来，没写进笔记的章节文字还在", async () => {
    setCommandReply("creatorCheckChapters", { issues: [], fixed: null });
    const first = renderView([CUT]);
    await screen.findByText("成片定稿");
    goToStep("chapters");
    const box = screen.getByRole("textbox", { name: t("workspace:creator.publish.chapters.title") });
    fireEvent.change(box, { target: { value: "0:00 草稿" } });
    first.unmount();
    renderView([CUT]);
    await screen.findByText("成片定稿");
    goToStep("chapters");
    expect(await screen.findByDisplayValue("0:00 草稿")).toBeTruthy();
  });
});

describe("发布包页 · 渠道包装", () => {
  const PACKAGE = {
    titles: "标题一\n标题二\n标题三",
    description: "这期讲怎么写脚本。\n\n章节\n0:00 开场",
    cover: "三分钟\n看懂脚本\n第三行",
    category: "知识 › 科学科普",
    tags: "科普\n脚本",
  };

  it("每个发布渠道一步：按那个渠道的上限生成、边改边查、写进发布笔记那个渠道的一节", async () => {
    setCommandReply("creatorGeneratePackage", {
      status: "ok",
      data: { package: PACKAGE, issues: [{ kind: "too_many_cover_lines", count: 3 }] },
    });
    setCommandReply("creatorSavePackage", { status: "ok", data: "Creator/P/P-发布.md" });
    renderView([CUT]);
    await screen.findByText("成片定稿");
    goToStep("package:bilibili");
    const area = section(stepName("package:bilibili"));
    // 上限一条一句，只写这个渠道有的。
    const limits = ["title", "description", "tags", "tag"].map((key, index) =>
      t(`workspace:creator.publish.package.limit.${key}`, { count: [80, 2000, 10, 20][index] }),
    );
    expect(
      area.getByText(
        t("workspace:creator.publish.package.limits", {
          list: limits.join(t("workspace:creator.publish.package.limitSeparator")),
        }),
      ),
    ).toBeTruthy();
    fireEvent.change(area.getByRole("textbox", { name: t("workspace:creator.extra.label") }), {
      target: { value: "标题别用问句" },
    });
    fireEvent.click(area.getByRole("button", { name: t("workspace:creator.publish.package.generate") }));
    expect(await area.findByDisplayValue("知识 › 科学科普")).toBeTruthy();
    expect(commandMock("creatorGeneratePackage")).toHaveBeenCalledWith(
      "Creator/P/P.md",
      "Creator/P/成片.md",
      "bilibili",
      "标题别用问句",
    );
    expect(area.getByText(t("workspace:creator.publish.package.issue.tooManyCoverLines", { count: 3 }))).toBeTruthy();

    setCommandReply("creatorCheckPackage", { status: "ok", data: [{ kind: "tag_too_long", tag: 2, over: 4, max: 20 }] });
    const tags = "科普\n一个特别特别特别长的标签名字超出上限了吧真的";
    fireEvent.change(area.getByRole("textbox", { name: t("workspace:creator.publish.package.tags") }), {
      target: { value: tags },
    });
    await waitFor(() => expect(commandMock("creatorCheckPackage")).toHaveBeenCalledWith("bilibili", { ...PACKAGE, tags }));
    await waitFor(() =>
      expect(
        area.getByText(t("workspace:creator.publish.package.issue.tagTooLong", { tag: 2, over: 4, max: 20 })),
      ).toBeTruthy(),
    );
    fireEvent.click(area.getByRole("button", { name: t("workspace:creator.publish.common.save") }));
    await waitFor(() =>
      expect(commandMock("creatorSavePackage")).toHaveBeenCalledWith("Creator/P/P.md", "bilibili", { ...PACKAGE, tags }),
    );
    expect(
      await area.findByText(
        t("workspace:creator.publish.package.saved", { note: "P-发布", section: stepName("package:bilibili") }),
      ),
    ).toBeTruthy();
  });

  it("打开时从发布笔记里那个渠道的一节填回；两个渠道的草稿互不串", async () => {
    setCommandReply("creatorPackage", { status: "ok", data: { ...PACKAGE, titles: "已写的标题" } });
    renderView([CUT]);
    await screen.findByText("成片定稿");
    goToStep("package:youtube");
    const youtube = section(stepName("package:youtube"));
    expect(await youtube.findByDisplayValue("已写的标题")).toBeTruthy();
    expect(commandMock("creatorPackage")).toHaveBeenCalledWith("Creator/P/P.md", "youtube");
    expect(commandMock("creatorPackage")).toHaveBeenCalledWith("Creator/P/P.md", "bilibili");
    fireEvent.change(youtube.getByRole("textbox", { name: t("workspace:creator.publish.package.titles") }), {
      target: { value: "只改 YouTube" },
    });
    goToStep("package:bilibili");
    const bilibili = section(stepName("package:bilibili"));
    expect(
      (bilibili.getByRole("textbox", { name: t("workspace:creator.publish.package.titles") }) as HTMLTextAreaElement).value,
    ).toBe("已写的标题");
  });

  it("没有确定上限的渠道写明这里不核对长度；短视频渠道不在发布清单里", async () => {
    renderView([CUT], () => {}, () => {}, checklist(["podcast", "douyin"]));
    await screen.findByText("成片定稿");
    const nav = within(screen.getByRole("navigation", { name: t("workspace:creator.publish.stepsLabel") }));
    expect(nav.queryByText(stepName("package:douyin"))).toBeNull();
    goToStep("package:podcast");
    expect(
      section(stepName("package:podcast")).getByText(t("workspace:creator.publish.package.noLimits")),
    ).toBeTruthy();
  });
});

describe("发布包页 · 分步清单", () => {
  it("步骤列按 Rust 的清单渲染：页头写完成几步，停在第一个没做完的那一步", async () => {
    renderView(
      [CUT],
      () => {},
      () => {},
      checklist(["youtube", "bilibili"], { final_cut: { done: true }, chapters: { done: true, issues: 2 } }),
    );
    expect(await screen.findByText(t("workspace:creator.publish.check.progress", { done: 2, total: 6 }))).toBeTruthy();
    const nav = within(screen.getByRole("navigation", { name: t("workspace:creator.publish.stepsLabel") }));
    const current = nav.getByText(t("workspace:creator.publish.step.subtitles")).closest("button");
    expect(current?.getAttribute("aria-current")).toBe("step");
    expect(nav.getByText(t("workspace:creator.publish.check.issues", { count: 2 }))).toBeTruthy();
  });

  it("渠道胶囊：去掉一个写回项目主页并重判；只剩一个时去不掉", async () => {
    setCommandReply("creatorSetChannels", { status: "ok", data: null });
    renderView([CUT]);
    const bilibili = t("workspace:creator.channel.bilibili");
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.channels.remove", { name: bilibili }) }));
    await waitFor(() => expect(commandMock("creatorSetChannels")).toHaveBeenCalledWith("Creator/P/P.md", ["youtube"]));
    await waitFor(() => expect(commandMock("creatorPublishChecklist").mock.calls.length).toBeGreaterThan(1));
    cleanup();
    renderView([CUT], () => {}, () => {}, checklist(["youtube"]));
    const youtube = t("workspace:creator.channel.youtube");
    const remove = (await screen.findByRole("button", {
      name: t("workspace:creator.channels.remove", { name: youtube }),
    })) as HTMLButtonElement;
    expect(remove.disabled).toBe(true);
  });

  it("添加渠道先列「我的渠道」里还没加的，其余收进「其他渠道」，最后是「管理渠道…」", async () => {
    setCommandReply("creatorSetChannels", { status: "ok", data: null });
    renderView([CUT], () => {}, () => {}, checklist(["youtube"]));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.channels.add") }));
    const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent);
    expect(items).toEqual([
      t("workspace:creator.channel.bilibili"),
      t("workspace:creator.channels.others"),
      t("workspace:creator.channels.manage"),
    ]);
    fireEvent.click(screen.getByRole("menuitem", { name: t("workspace:creator.channel.bilibili") }));
    await waitFor(() => expect(commandMock("creatorSetChannels")).toHaveBeenCalledWith("Creator/P/P.md", ["youtube", "bilibili"]));
  });

  it("常用的渠道都加过了：直接列出各分类，不多隔一层「其他渠道」", async () => {
    renderView([CUT], () => {}, () => {}, checklist(["youtube", "bilibili"]));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.channels.add") }));
    const items = (await screen.findAllByRole("menuitem")).map((item) => item.textContent);
    expect(items).toEqual([
      t("workspace:creator.channelFormat.short_video"),
      t("workspace:creator.channelFormat.audio"),
      t("workspace:creator.channels.manage"),
    ]);
  });

  it("管理渠道：勾常用、勾新项目默认都存进「我的渠道」；新建的自定义渠道存好回到管理框", async () => {
    setCommandReply("creatorSetChannelFavorites", { status: "ok", data: FAVORITES });
    setCommandReply("creatorSaveChannel", {
      status: "ok",
      data: {
        id: "custom-1a2b3c4d",
        name: "我的博客",
        format: "article",
        limits: { title_max: 30, body_max: null, tags_max: null, tag_max: null, clip_max_secs: null },
        style: "",
        builtin: false,
        ai_notice: false,
      },
    });
    renderView([CUT]);
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:creator.channels.add") }));
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:creator.channels.manage") }));
    const manager = within(await screen.findByRole("dialog", { name: t("workspace:creator.channels.managerTitle") }));
    const douyin = t("workspace:creator.channel.douyin");
    expect(
      (manager.getByRole("checkbox", { name: t("workspace:creator.channels.defaultFor", { name: douyin }) }) as HTMLInputElement).disabled,
      "不常用的渠道谈不上新项目默认",
    ).toBe(true);
    fireEvent.click(manager.getByRole("checkbox", { name: douyin }));
    await waitFor(() =>
      expect(commandMock("creatorSetChannelFavorites")).toHaveBeenLastCalledWith([...FAVORITES, { id: "douyin", default: false }]),
    );
    const bilibili = t("workspace:creator.channel.bilibili");
    fireEvent.click(manager.getByRole("checkbox", { name: t("workspace:creator.channels.defaultFor", { name: bilibili }) }));
    await waitFor(() =>
      expect(commandMock("creatorSetChannelFavorites")).toHaveBeenLastCalledWith([
        { id: "youtube", default: true },
        { id: "bilibili", default: false },
      ]),
    );

    fireEvent.click(manager.getByRole("button", { name: t("workspace:creator.channels.new") }));
    const editor = within(await screen.findByRole("dialog", { name: t("workspace:creator.channels.newTitle") }));
    fireEvent.change(editor.getByRole("textbox", { name: t("workspace:creator.channels.name") }), {
      target: { value: "我的博客" },
    });
    fireEvent.change(editor.getByRole("combobox", { name: t("workspace:creator.channels.format") }), {
      target: { value: "article" },
    });
    fireEvent.change(editor.getByRole("textbox", { name: t("workspace:creator.channels.limit.title_max") }), {
      target: { value: "30" },
    });
    fireEvent.click(editor.getByRole("button", { name: t("workspace:creator.channels.save") }));
    await waitFor(() =>
      expect(commandMock("creatorSaveChannel")).toHaveBeenCalledWith({
        id: null,
        name: "我的博客",
        format: "article",
        limits: { title_max: 30, body_max: null, tags_max: null, tag_max: null, clip_max_secs: null },
        style: "",
      }),
    );
    expect(await screen.findByRole("dialog", { name: t("workspace:creator.channels.managerTitle") })).toBeTruthy();
  });

  it("清单按选中的那一篇成片判定，换一篇就重判", async () => {
    renderView([CUT, { ...CUT, path: "Creator/P/旧版.md", title: "旧版成片" }]);
    await screen.findByText("成片定稿");
    goToStep("final_cut");
    await waitFor(() => expect(commandMock("creatorPublishChecklist")).toHaveBeenLastCalledWith("Creator/P/P.md", "Creator/P/成片.md"));
    fireEvent.click(screen.getByText("旧版成片"));
    await waitFor(() => expect(commandMock("creatorPublishChecklist")).toHaveBeenLastCalledWith("Creator/P/P.md", "Creator/P/旧版.md"));
  });

  it("前置不满足的步骤写明缺什么，点按钮回到成片", async () => {
    renderView(
      [],
      () => {},
      () => {},
      checklist(["youtube"], { chapters: { blocked_by: { kind: "final_cut" } } }),
    );
    await screen.findByText(t("workspace:creator.publish.noSources"));
    goToStep("chapters");
    const stepLabel = t("workspace:creator.publish.step.final_cut");
    expect(screen.getByText(t("workspace:creator.publish.check.blocked", { step: stepLabel }))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.check.goTo", { step: stepLabel }) }));
    expect(screen.getByText(t("workspace:creator.publish.noSources"))).toBeTruthy();
  });

  it("检查汇总每一条，点一条回到它所属的那一步", async () => {
    renderView(
      [CUT],
      () => {},
      () => {},
      checklist(["youtube"], {}, [
        { kind: "missing", step: { kind: "subtitles" } },
        { kind: "chapters", issue: { kind: "first_not_at_zero" } },
        { kind: "package", channel: "youtube", issue: { kind: "title_count", count: 2 } },
      ]),
    );
    await screen.findByText("成片定稿");
    goToStep("check");
    const chapters = t("workspace:creator.publish.step.chapters");
    expect(
      screen.getByText(
        t("workspace:creator.publish.check.issue", {
          step: chapters,
          text: t("workspace:creator.publish.chapters.issue.firstNotAtZero"),
        }),
      ),
    ).toBeTruthy();
    const youtube = stepName("package:youtube");
    expect(
      screen.getByText(
        t("workspace:creator.publish.check.issue", {
          step: youtube,
          text: t("workspace:creator.publish.package.issue.titleCount", { count: 2 }),
        }),
      ),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.check.goTo", { step: youtube }) }));
    expect(screen.getByRole("navigation", { name: t("workspace:creator.publish.stepsLabel") }).querySelector('[aria-current="step"]')?.textContent).toContain(youtube);
    goToStep("check");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.publish.check.goTo", { step: chapters }) }));
    expect(section("workspace:creator.publish.chapters.title")).toBeTruthy();
  });
});
