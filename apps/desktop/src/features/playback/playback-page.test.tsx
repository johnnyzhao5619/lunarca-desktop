// @vitest-environment happy-dom
/** 回放页（PRD-07-065）：能做的才摆出来——没有译文不给切换、没有媒体不给走带键；整篇的动作在「⋯」。 */
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { i18n } from "../../i18n/i18n";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { formatBytes } from "@lunarca/editor-core/format-bytes";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { PlaybackProvider } from "./playback-host";
import { SyncPlaybackView } from "./SyncPlaybackView";

const NOTE = "录音/a.md";
const LINE = "大家好";

const line = (over: Record<string, unknown> = {}) => ({
  start_ms: 0,
  end_ms: 900,
  text: LINE,
  translation: null,
  speaker: null,
  issues: [],
  cps: null,
  first_segment: 0,
  last_segment: 0,
  ...over,
});

const page = (view: ReactNode) =>
  withI18n(
    <ConfirmHost>
      <ContextMenuHost>
        <PlaybackProvider>{view}</PlaybackProvider>
      </ContextMenuHost>
    </ConfirmHost>,
  );

async function show(cues: unknown[], over: Record<string, unknown> = {}) {
  setCommandReply("loadSyncPlayback", {
    status: "ok",
    data: {
      parts: [{ media_rel: "录音/a.wav", start_ms: 0, end_ms: 2000 }],
      transcript: cues.length > 0 ? "ready" : "missing",
      cues,
      segments: cues,
      bookmarks: [],
      composite_id: null,
      fallback_media_rel: null,
      media_kind: "audio",
      total_duration_ms: 2000,
      speaker_names: {},
      speakers: [],
      next_speaker_id: "speaker:1",
      source_url: null,
      ...over,
    },
  });
  const view = render(page(<SyncPlaybackView noteRel={NOTE} />));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: t("common:action.more") }).hasAttribute("disabled")).toBe(false),
  );
  return view;
}

const openMenu = () => fireEvent.click(screen.getByRole("button", { name: t("common:action.more") }));
const play = () => screen.queryByRole("button", { name: t("playback:action.play") });

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("appsList", []);
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("processingQueueSnapshot", []);
  setCommandReply("transcriptKnowledgeNotice", { status: "ok", data: { status: "none" } });
});
afterEach(cleanup);

it("只点开看看、没放过的，离开后不留「正在播放」条；放过才留（PRD-04-064）", async () => {
  const bar = () => screen.queryByRole("region", { name: t("playback:nowPlaying.label", { title: "a" }) });
  const view = await show([line()]);
  view.rerender(page(null));
  expect(bar()).toBeNull();
  view.rerender(page(<SyncPlaybackView noteRel={NOTE} />));
  fireEvent.play(view.container.querySelector("video")!);
  view.rerender(page(null));
  expect(bar()).not.toBeNull();
});

it("没有译文时不给显示模式，底部没有常驻动作条；有译文才能切", async () => {
  const view = await show([line()]);
  expect(screen.queryByRole("radiogroup")).toBeNull();
  expect(view.container.querySelector(".luna-playback__footer")).toBeNull();
  cleanup();
  await show([line({ translation: "Hello" })]);
  expect(screen.getByRole("radiogroup", { name: t("playback:bilingual.label") })).toBeTruthy();
});

it("「⋯」里翻译入队；没有质检问题就不列质检", async () => {
  await show([line()]);
  openMenu();
  fireEvent.click(await screen.findByRole("menuitem", { name: t("playback:translate.run") }));
  fireEvent.click(await screen.findByRole("menuitem", { name: t("playback:translate.smart") }));
  await waitFor(() => expect(commandMock("enqueueTranslate")).toHaveBeenCalledWith(NOTE, "smart"));
  expect(screen.queryByRole("menuitemcheckbox")).toBeNull();
});

it("质检默认不挂在行上，在「⋯」里勾上才显示", async () => {
  const view = await show([line({ issues: ["too-long"] })]);
  expect(view.container.querySelector(".luna-playback__cue-quality")).toBeNull();
  openMenu();
  fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: t("playback:quality.show", { count: 1 }) }));
  expect(view.container.querySelector(".luna-playback__cue-quality")).not.toBeNull();
});

it("只留了链接的文稿：没有走带键和进度条，也不给要读媒体的动作", async () => {
  await show([line()], { parts: [], source_url: "https://example.com/v" });
  expect(play()).toBeNull();
  expect(screen.queryByRole("slider")).toBeNull();
  expect(screen.getByRole("button", { name: t("transcribe:linkOnly.fetchAudio") })).toBeTruthy();
  openMenu();
  await screen.findByRole("menuitem", { name: t("playback:translate.run") });
  expect(screen.queryByRole("menuitem", { name: t("playback:secondPass.run") })).toBeNull();
  expect(screen.queryByRole("menuitem", { name: t("playback:diarize.run") })).toBeNull();
});

it("空文稿给一个「转写」、不给「生成知识笔记」；校对时「完成」是唯一的主按钮", async () => {
  setCommandReply("distillStatus", { status: "ok", data: null });
  const empty = await show([]);
  expect(commandMock("distillStatus")).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: t("playback:status.transcribe") }));
  await waitFor(() => expect(commandMock("enqueueRetranscribe")).toHaveBeenCalledWith(NOTE));
  expect(empty.container.querySelectorAll(".luna-btn--primary")).toHaveLength(1);
  cleanup();

  const view = await show([line()]);
  fireEvent.click(screen.getByRole("button", { name: t("playback:edit.modeToggle") }));
  const primary = Array.from(view.container.querySelectorAll(".luna-btn--primary")).map((b) => b.textContent);
  expect(primary).toEqual([t("playback:fullEdit.done")]);
  expect(play()?.className).toContain("luna-btn--secondary");
});

it("空文稿只有一处转写：「⋯」里也写「转写」，不另挂「重新转写」的提示；有实时稿才提示", async () => {
  setCommandReply("transcriptKnowledgeNotice", { status: "ok", data: { status: "preview_only" } });
  await show([]);
  expect(screen.queryByText(t("playback:knowledge.previewOnly"))).toBeNull();
  openMenu();
  await screen.findByRole("menuitem", { name: t("playback:status.transcribe") });
  cleanup();
  await show([line()]);
  await screen.findByText(t("playback:knowledge.previewOnly"));
});

it("转写过却没有听到说话声：照实说，仍给「重新转写」", async () => {
  await show([], { transcript: "no_speech" });
  expect(screen.getByText(t("workspace:archive.status.no_speech"))).toBeTruthy();
  expect(screen.queryByText(t("playback:status.noCues"))).toBeNull();
  openMenu();
  await screen.findByRole("menuitem", { name: t("playback:secondPass.run") });
  fireEvent.click(screen.getByRole("button", { name: t("playback:secondPass.run") }));
  await waitFor(() => expect(commandMock("enqueueRetranscribe")).toHaveBeenCalledWith(NOTE));
});

it("查找点开才有，命中后跳过去一次、不反复拉回；Esc 收起", async () => {
  const scrollIntoView = vi.spyOn(Element.prototype, "scrollIntoView");
  await show([line()]);
  expect(screen.queryByRole("search")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: t("playback:find.label") }));
  const box = screen.getByRole("textbox", { name: t("playback:find.label") });
  scrollIntoView.mockClear();
  fireEvent.change(box, { target: { value: LINE } });
  await act(async () => {});
  expect(scrollIntoView).toHaveBeenCalledTimes(1);
  fireEvent.keyDown(box, { key: "Escape" });
  expect(screen.queryByRole("search")).toBeNull();
});

describe("上次处理没成：与对话、翻译窗同一张失败卡（PRD-07-013）", () => {
  const failWith = (code: string, extra: Record<string, unknown> = {}) =>
    setCommandReply("processingQueueSnapshot", [
      {
        id: "1",
        kind: "translate",
        label: "a",
        note_rel: NOTE,
        folder: null,
        status: { state: "failed", data: { code, retryable: true, retry_charges_again: false, ...extra } },
        executed_by: null,
        queue: null,
        held: null,
        restored: false,
        asr_model_fallback: false,
        folder_import: null,
      },
    ]);

  it("缺 AI：给去登录与下载，也能重试", async () => {
    setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: ["translate"] }) });
    await act(() => refreshComputeStatus());
    failWith("TRANSLATE_JOB: MODEL_MISSING");
    await show([line()]);
    const card = await screen.findByRole("alert");
    expect(within(card).getAllByRole("button").map((el) => el.textContent)).toEqual([
      t("common:failure.action.sign_in"),
      t("common:failure.action.download_model"),
      t("workspace:processing.retry"),
    ]);
  });

  it("额度用完：说清成因，给去处；「重试」原样再排一次", async () => {
    failWith("TRANSLATE_JOB: QUOTA_EXHAUSTED");
    await show([line()]);
    const card = await screen.findByRole("alert");
    expect(card.textContent).toContain(t("common:failure.QUOTA_EXHAUSTED"));
    expect(within(card).getByRole("button", { name: t("common:failure.action.open_account") })).toBeTruthy();
    fireEvent.click(within(card).getByRole("button", { name: t("workspace:processing.retry") }));
    expect(commandMock("processingQueueRetry")).toHaveBeenCalledWith("1");
  });

  it("原样再来也不会成的不给重试", async () => {
    failWith("TRANSLATE_NO_TRANSCRIPT", { retryable: false });
    await show([line()]);
    expect(within(await screen.findByRole("alert")).queryByRole("button")).toBeNull();
  });
});

it("区分说话人缺模型：问一次、写明多大，点「下载并区分」就连下载一起排进去；取消则什么都不做", async () => {
  setCommandReply("enqueueDiarize", { status: "ok", data: 35 * 1024 * 1024 });
  await show([line({ speaker: "speaker:1" })], {
    speakers: [{ id: "speaker:1", segment_count: 1, duration_ms: 900 }],
  });
  const pick = async () => {
    openMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("playback:diarize.run") }));
    fireEvent.click(await screen.findByRole("menuitem", { name: t("playback:diarize.fewer_speakers") }));
    return screen.findByRole("alertdialog", { name: i18n.t("playback:diarize.downloadTitle") });
  };
  expect((await pick()).textContent).toContain(formatBytes(35 * 1024 * 1024, i18n.language));
  fireEvent.click(screen.getByRole("button", { name: t("common:action.cancel") }));
  await act(async () => {});
  expect(commandMock("enqueueDiarize").mock.calls).toEqual([[NOTE, "fewer_speakers", false]]);
  await pick();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("playback:diarize.download") }));
  await waitFor(() => expect(commandMock("enqueueDiarize")).toHaveBeenLastCalledWith(NOTE, "fewer_speakers", true));
});

it("区分说话人排不进去：页脚只写那句话，不带错误码", async () => {
  setCommandReply("enqueueDiarize", { status: "error", error: "DIARIZE_DOWNLOAD_BLOCKED: 磁盘空间不够。" });
  await show([line()]);
  openMenu();
  fireEvent.click(await screen.findByRole("menuitem", { name: t("playback:diarize.run") }));
  expect((await screen.findByRole("alert")).textContent).toBe("磁盘空间不够。");
});
