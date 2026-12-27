// @vitest-environment happy-dom
/// <reference types="vite/client" />
/**
 * 五类创建动作落到真实命令的那一端（ADR-087 / PRD-07-069 / TDD-07 §4.2c）。
 *
 * 与隔壁 `create-actions.test.ts` 一起构成完整的一条链，两者按 `CreateActionContext`
 * 这个边界分工，谁都不覆盖谁：
 *   - `create-actions.test.ts`：注册表 → 上下文能力（五个 id 不重不漏、各调各的、终态原样回传）
 *   - 本文件：上下文能力 → 真实命令
 * 只守前半段，宿主里悄悄断掉一条接线不会让任何用例变红——用户看到的是那个入口按下去
 * 什么都不发生。「重组页面」最容易丢的正是它们中的某一条：丢了不报错，只是从此不存在。
 *
 * 批次 E：能真跑的就真跑，跑不动的说清楚为什么**。
 * - 「开始录音」「导入资料」的接线各自长在一个可独立挂载的 hook 上 → 真实调用：
 *   跑一遍 `start()`，断言真的按顺序发出了那几条命令、参数是那几个。
 * - 「文字速记」「新建笔记」「语音速记」的接线长在组装根 `app/WorkspaceApp.tsx` 上
 *   （两千余行、几十个 feature 的组合点）。把它整棵挂起来才能按到那几个入口，代价与
 *   收益不成比例，且组装根正被并行批次改动。故这三条仍按源码断言，并在此写明它
 *   证明的是"这条调用还在源码里"，不是"点下去真的发生了"——比对的三条链路则各自在
 *   `create-actions.test.ts`（注册表 → 能力）与 `hud-preset.test.ts`（HUD 落点）里
 *   有真实行为覆盖。
 */

import { createElement, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, renderHook, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("../../ipc/cloud-bindings", () => import("../../ipc/bindings-test-double"));

// 录音 hook 用 Tauri 的 `Channel` 收事件与电平。
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: ((message: unknown) => void) | null = null;
  },
}));

import {
  commandMock,
  emitEvent,
  resetBindingsDouble,
  setCommandReply,
  setCurrentWindow,
} from "../../ipc/bindings-test-double";
import { commands } from "../../ipc/bindings";
import { ConfirmHost } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import { useRecording } from "../recording/use-recording";
import { useTranscribeImport } from "../transcribe/use-transcribe-import";

const workspaceApps = import.meta.glob("../../app/WorkspaceApp.tsx", {
  eager: true,
  import: "default",
  query: "?raw",
}) as Record<string, string>;

const WORKSPACE_APP = Object.values(workspaceApps)[0] ?? "";

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("recordingState", { status: "idle", session_id: null, note_rel: null });
  setCommandReply("listAudioInputDevices", []);
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("recordingAudioPreflight", {
    microphone: "granted", system_audio: "ready", microphone_required: false,
    microphone_fallback: false, fallback_requires_confirmation: false,
  });
});
afterEach(cleanup);

const needsMicrophone = (microphone: "not_determined" | "denied") => ({
  microphone, system_audio: "needs_check", microphone_required: true,
  microphone_fallback: false, fallback_requires_confirmation: false,
});

/** 还没问过麦克风、系统弹窗开着没人答；返回「用户答了」。 */
function pendingMicrophoneAnswer() {
  const waiting: (() => void)[] = [];
  setCommandReply("requestPermission", () => new Promise<void>((resolve) => waiting.push(resolve)));
  setCommandReply("checkPermission", { status: "not_determined" });
  setCommandReply("recordingAudioPreflight", needsMicrophone("not_determined"));
  setCommandReply("createNote", { status: "ok", data: { path: "Recordings/a.md" } });
  setCommandReply("recordingStart", { status: "ok", data: { status: "recording", session_id: "s" } });
  setCommandReply("captionStart", { status: "ok", data: { status: "recording", session_id: "s" } });
  return async (status: "granted" | "denied") => {
    await waitFor(() => expect(waiting).not.toHaveLength(0));
    setCommandReply("checkPermission", { status });
    setCommandReply("recordingAudioPreflight", status === "denied" ? needsMicrophone("denied") : {
      microphone: "granted", system_audio: "ready", microphone_required: false,
      microphone_fallback: false, fallback_requires_confirmation: false,
    });
    await act(async () => {
      for (const resolve of waiting) resolve();
      await new Promise((done) => setTimeout(done));
    });
  };
}

describe("start_recording：先建 `recording` 归档笔记，再启动会话", () => {
  it("会议录音使用现有 HUD，归档由宿主持有且不写全局设置", async () => {
    const meeting = { revision: 1, id: "meeting", occurrence_date: "2026-12-12" };
    setCommandReply("recordingStartMeeting", {
      status: "ok", data: { status: "recording", session_id: "meeting-session" },
    });
    const { result } = renderHook(() => useRecording());
    await act(async () => emitEvent("meetingRecordingRequested", { request: meeting, live: false, twin: false, target: null }));

    expect(commandMock("recordingStartMeeting")).toHaveBeenCalledWith(
      expect.any(String), meeting, false, false, expect.anything(),
    );
    expect(commandMock("recordingStart")).not.toHaveBeenCalled();
    expect(commandMock("createNote")).not.toHaveBeenCalled();
    expect(commandMock("setSetting")).not.toHaveBeenCalled();
    expect(result.current.transcribeEnabled).toBe(false);
    expect(result.current.translateEnabled).toBe(false);
  });

  it("预约复用同一 HUD 通道，下一场只接收本场字幕、译文与归档回执", async () => {
    const { result } = renderHook(() => useRecording());
    const channel = commandMock("subscribeRecordingLevels").mock.calls[0][1] as {
      onmessage: (event: unknown) => void;
    };
    const meeting = {
      request: { revision: 1, id: "meeting", occurrence_date: "2026-12-12" },
      automatic: true, live: false, twin: false, target: null,
    };
    await act(async () => emitEvent("meetingRecordingRequested", meeting));
    act(() => channel.onmessage({
      kind: "state", data: { status: "recording", session_id: "scheduled", elapsed_ms: 1250 },
    }));
    expect(result.current.state.elapsed_ms).toBe(1250);
    const note = "Recordings/Meetings/one.md";
    act(() => channel.onmessage({ kind: "archived", data: { note_rel: note } }));
    expect(result.current.archivedNote).toBe(note);
    await act(async () => emitEvent("meetingRecordingRequested", {
      ...meeting, live: true, target: "zh", request: { ...meeting.request, id: "next" },
    }));
    expect(result.current.archivedNote).toBeNull();
    expect(result.current.transcribeEnabled).toBe(true);
    expect(result.current.translateTarget).toBe("zh");
    expect(result.current.translateEnabled).toBe(true);
    const segment = { start_ms: 100, end_ms: 900, track: null };
    act(() => {
      channel.onmessage({ kind: "partial", data: { ...segment, text: "Hello" } });
      channel.onmessage({ kind: "translation", data: { ...segment, text: "你好" } });
    });
    expect(result.current.transcript[0]?.text).toBe("Hello");
    expect(result.current.translations[0]?.text).toBe("你好");
    expect(commandMock("recordingStartMeeting")).not.toHaveBeenCalled();
    expect(commandMock("recordingStart")).not.toHaveBeenCalled();
    expect(commandMock("createNote")).not.toHaveBeenCalled();
  });

  it("发给别的窗口的「开会」不理：录音窗要开的那场，字幕窗不抢麦克风", async () => {
    setCommandReply("createNote", { status: "ok", data: { path: "Recordings/Meeting.md" } });
    const launch = { request: null, automatic: false, live: true, twin: true, target: null };
    setCommandReply("captionState", { status: "idle", session_id: null, note_rel: null });
    setCurrentWindow("live-caption");
    renderHook(() => useRecording({ mode: "caption" }));
    await act(async () => emitEvent("meetingRecordingRequested", launch, "recording-hud"));
    expect(commandMock("captionStart")).not.toHaveBeenCalled();
    setCurrentWindow("recording-hud");
    renderHook(() => useRecording());
    await act(async () => emitEvent("meetingRecordingRequested", launch, "recording-hud"));
    await waitFor(() => expect(commandMock("recordingStart")).toHaveBeenCalledTimes(1));
    expect(commandMock("captionStart")).not.toHaveBeenCalled();
  });

  it("双语会议按本场目标显示，普通录音偏好保持不变", async () => {
    const request = { revision: 2, id: "meeting", occurrence_date: "2026-12-12" };
    setCommandReply("recordingStartMeeting", {
      status: "ok", data: { status: "recording", session_id: "meeting-session" },
    });
    const { result } = renderHook(() => useRecording());
    await act(async () => emitEvent("meetingRecordingRequested", { request, live: true, twin: false, target: "zh" }));
    expect(result.current.transcribeEnabled).toBe(true);
    expect(result.current.translateEnabled).toBe(true);
    expect(result.current.translateTarget).toBe("zh");
    expect(commandMock("setSetting")).not.toHaveBeenCalled();
  });

  it("从会议分身直接「开会」：没有日程也照样建笔记，两路一起录、分身一起开，不改采集源设置", async () => {
    setCommandReply("createNote", { status: "ok", data: { path: "Recordings/Meeting.md" } });
    setCommandReply("recordingStart", { status: "ok", data: { status: "recording" } });
    const { result } = renderHook(() => useRecording());
    await act(async () => emitEvent("meetingRecordingRequested", {
      request: null, automatic: false, live: true, twin: true, target: null,
    }));
    await waitFor(() => expect(commandMock("recordingStart")).toHaveBeenCalledWith(
      expect.any(String), "Recordings/Meeting.md", true, false, expect.anything(),
    ));
    expect(commandMock("recordingAudioPreflight")).toHaveBeenLastCalledWith(true);
    expect(commandMock("recordingStartMeeting")).not.toHaveBeenCalled();
    expect(commandMock("setSetting")).not.toHaveBeenCalled();
    expect(result.current.captureSource).toBe("both");
  });

  it("顺序不能反——先有归档笔记，`recording_start` 才有地方写", async () => {
    setCommandReply("createNote", { status: "ok", data: { path: "资料/录音/2026-08-26.md" } });
    setCommandReply("recordingStart", { status: "ok", data: null });

    const { result } = renderHook(() => useRecording());
    await act(async () => {
      await result.current.actions.start();
    });

    expect(commandMock("createNote")).toHaveBeenCalledWith("recording");
    const [sessionId, noteRel] = commandMock("recordingStart").mock.calls[0];
    expect(typeof sessionId).toBe("string");
    expect(noteRel, "启动会话时必须带上那篇归档笔记").toBe("资料/录音/2026-08-26.md");
    expect(
      commandMock("createNote").mock.invocationCallOrder[0],
      "建笔记必须在启动之前",
    ).toBeLessThan(commandMock("recordingStart").mock.invocationCallOrder[0]);
  });

  it("建不出归档笔记就**不启动会话**，并如实报错", async () => {
    // 反过来（照样启动）的表现是：录完一段，落盘时才发现没地方写，音频已经没了。
    setCommandReply("createNote", { status: "error", error: "VAULT_UNAVAILABLE" });

    const { result } = renderHook(() => useRecording());
    await act(async () => {
      await result.current.actions.start();
    });

    expect(commandMock("recordingStart")).not.toHaveBeenCalled();
    await waitFor(() => expect(result.current.state.status).toBe("error"));
    expect(result.current.state.message_key).toBe("recording:error.note_create_failed");
  });

  it("麦克风拒绝过：不再弹系统授权，也不创建空录音笔记", async () => {
    setCommandReply("recordingAudioPreflight", needsMicrophone("denied"));
    const { result } = renderHook(() => useRecording());
    await act(async () => { await result.current.actions.start(); });

    expect(commandMock("requestPermission")).not.toHaveBeenCalled();
    expect(commandMock("createNote")).not.toHaveBeenCalled();
    expect(commandMock("recordingStart")).not.toHaveBeenCalled();
    expect(result.current.state.message_key).toBe("recording:error.microphone_permission");
  });

  it("第一次录音：点一下就问麦克风，允许后接着录，不用再点；等回答时再点不重复发起", async () => {
    const answer = pendingMicrophoneAnswer();
    const { result } = renderHook(() => useRecording());
    act(() => void result.current.actions.start());
    await waitFor(() => expect(result.current.askingMicrophone).toBe(true));
    await act(async () => { await result.current.actions.start(); });
    expect(commandMock("requestPermission").mock.calls).toEqual([["microphone"]]);
    expect(commandMock("createNote")).not.toHaveBeenCalled();

    await answer("granted");
    expect(commandMock("recordingStart")).toHaveBeenCalledTimes(1);
    expect(result.current.askingMicrophone).toBe(false);
    expect(result.current.state.status).toBe("recording");
  });

  it("第一次录音选了不允许：进会前检查，不建空笔记", async () => {
    const answer = pendingMicrophoneAnswer();
    const { result } = renderHook(() => useRecording());
    act(() => void result.current.actions.start());
    await answer("denied");
    expect(commandMock("createNote")).not.toHaveBeenCalled();
    expect(result.current.state.message_key).toBe("recording:error.microphone_permission");
  });

  it.each(["关掉了面板", "已经另外开录", "正在试音", "预约的会议接了手"])(
    "系统弹窗答得晚：%s，就不再偷偷开录，也不报错",
    async (what) => {
      const answer = pendingMicrophoneAnswer();
      const startBlocked = { current: false };
      const { result } = renderHook(() => useRecording({ startBlocked }));
      act(() => void result.current.actions.start());
      await waitFor(() => expect(result.current.askingMicrophone).toBe(true));
      if (what === "关掉了面板") await act(() => result.current.actions.dismiss());
      if (what === "已经另外开录")
        act(() => emitEvent("recordingStateChanged", { status: "recording", purpose: "record", session_id: "other" }));
      if (what === "正在试音") startBlocked.current = true;
      if (what === "预约的会议接了手")
        act(() => emitEvent("meetingRecordingRequested", {
          request: { revision: 1, id: "m", occurrence_date: "2026-12-12" }, automatic: true, live: false, twin: false, target: null,
        }));
      await answer("granted");
      expect(commandMock("createNote")).not.toHaveBeenCalled();
      expect(commandMock("recordingStart")).not.toHaveBeenCalled();
      expect(result.current.state.status).not.toBe("error");
    },
  );

  it("等回答时关掉又重新点开始：允许后只开一场", async () => {
    const answer = pendingMicrophoneAnswer();
    const { result } = renderHook(() => useRecording());
    act(() => void result.current.actions.start());
    await waitFor(() => expect(result.current.askingMicrophone).toBe(true));
    await act(() => result.current.actions.dismiss());
    act(() => void result.current.actions.start());
    await waitFor(() => expect(commandMock("requestPermission")).toHaveBeenCalledTimes(2));
    await answer("granted");
    expect(commandMock("recordingStart")).toHaveBeenCalledTimes(1);
  });

  it("会议录音没问过麦克风：照旧停在会前检查，不当场弹系统授权", async () => {
    setCommandReply("recordingAudioPreflight", needsMicrophone("not_determined"));
    const { result } = renderHook(() => useRecording());
    await act(async () => emitEvent("meetingRecordingRequested", {
      request: null, automatic: false, live: true, twin: true, target: null,
    }));
    expect(commandMock("requestPermission")).not.toHaveBeenCalled();
    expect(result.current.state.message_key).toBe("recording:error.microphone_permission");
  });

  it("录到一半采集断了：留着 Rust 说的原因，不被后到的失败码换成认不出的一句", async () => {
    setCommandReply("createNote", { status: "ok", data: { path: "Recordings/a.md" } });
    setCommandReply("recordingStart", { status: "ok", data: { status: "recording", session_id: "s" } });
    const { result } = renderHook(() => useRecording());
    await act(async () => { await result.current.actions.start(); });
    const channel = commandMock("recordingStart").mock.calls[0][4] as { onmessage: (event: unknown) => void };
    act(() => {
      channel.onmessage({ kind: "state", data: { status: "error", session_id: "s", message_key: "recording:error.capture_failed" } });
      channel.onmessage({ kind: "failed", data: { code: "CAPTURE_FAILED: device gone" } });
    });
    expect(result.current.state.message_key).toBe("recording:error.capture_failed");
  });

  it("要录的电脑声音还没试通时，改用麦克风必须明确选择，且不会修改全局声源", async () => {
    setCommandReply("recordingAudioPreflight", {
      microphone: "granted", system_audio: "needs_check", microphone_required: false,
      microphone_fallback: true, fallback_requires_confirmation: true,
    });
    setCommandReply("createNote", { status: "ok", data: { path: "Recordings/Meeting.md" } });
    setCommandReply("recordingStart", { status: "ok", data: { status: "recording" } });
    const { result } = renderHook(() => useRecording());
    await act(async () => { await result.current.actions.start(); });
    expect(commandMock("createNote")).not.toHaveBeenCalled();
    expect(result.current.state.message_key).toBe("recording:error.system_audio_preparation");

    await act(async () => { await result.current.actions.start(true); });
    expect(commandMock("recordingStart")).toHaveBeenCalledWith(
      expect.any(String), "Recordings/Meeting.md", false, true, expect.anything(),
    );
    expect(commandMock("setSetting")).not.toHaveBeenCalled();
    expect(commandMock("requestPermission")).not.toHaveBeenCalled();
  });
});

describe("import_material：导入走统一处理队列的既有导入命令", () => {
  // 选与入队之间过一道任务前预估（PRD-13-040 ②），那道门用全应用唯一的确认宿主。
  const wrapper = ({ children }: { children: ReactNode }) => createElement(ConfirmHost, null, children);

  it("选好文件后入队，并把 Rust 回的入队件数原样交回调用方", async () => {
    setCommandReply("pickMediaFiles", { status: "ok", data: ["/a.m4a", "/b.mp4", "/c.wav"] });
    setCommandReply("taskEstimate", null);
    const options = ["/a.m4a", "/b.mp4", "/c.wav"].map((path) => ({
      path,
      lang: "auto",
      translate_to: null,
      asr_model: null,
    }));
    setCommandReply("mediaImportOptions", { files: options, asr_models: [] });
    setCommandReply("importMediaPaths", { status: "ok", data: 3 });
    const { result } = renderHook(() => useTranscribeImport(() => {}), { wrapper });

    let queued: Promise<number> = Promise.resolve(0);
    act(() => {
      queued = result.current.start();
    });
    // 一次选了几个音视频：先让用户逐个选语言与译文（PRD-05-003），确认才入队。
    const confirm = await screen.findByText(i18n.t("transcribe:importOptions.start"));
    expect(commandMock("importMediaPaths")).not.toHaveBeenCalled();
    await act(async () => {
      fireEvent.click(confirm);
      await queued;
    });

    expect(commandMock("pickMediaFiles")).toHaveBeenCalledTimes(1);
    expect(commandMock("taskEstimate")).toHaveBeenCalledWith({
      kind: "import_media",
      paths: ["/a.m4a", "/b.mp4", "/c.wav"],
    });
    expect(commandMock("importMediaPaths")).toHaveBeenCalledWith(["/a.m4a", "/b.mp4", "/c.wav"], options);
    expect(await queued, "件数是入口到达率之外的另一半事实").toBe(3);
  });

  it("「导入资料」（ADR-164 ⑩）：音视频与文档同一个选择框，整批交给 Rust 分流", async () => {
    setCommandReply("pickMaterialFiles", { status: "ok", data: ["/a.m4a", "/提纲.docx", "/论文.pdf"] });
    setCommandReply("taskEstimate", null);
    setCommandReply("mediaImportOptions", {
      files: [{ path: "/a.m4a", lang: "auto", translate_to: null, asr_model: null }],
      asr_models: [],
    });
    setCommandReply("importMaterialPaths", { status: "ok", data: 3 });
    const { result } = renderHook(
      () =>
        useTranscribeImport(
          () => {},
          (paths, options) => commands.importMaterialPaths(paths, null, options),
          commands.pickMaterialFiles,
        ),
      { wrapper },
    );

    let queued = 0;
    await act(async () => {
      queued = await result.current.start();
    });

    expect(commandMock("pickMediaFiles")).not.toHaveBeenCalled();
    expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith(["/a.m4a", "/提纲.docx", "/论文.pdf"], null, []);
    expect(commandMock("importMediaPaths")).not.toHaveBeenCalled();
    expect(queued).toBe(3);
  });

  it("取消选择：不估、不入队，计 0 件", async () => {
    setCommandReply("pickMediaFiles", { status: "ok", data: [] });
    const { result } = renderHook(() => useTranscribeImport(() => {}), { wrapper });
    let queued = -1;
    await act(async () => {
      queued = await result.current.start();
    });
    expect(queued).toBe(0);
    expect(commandMock("taskEstimate")).not.toHaveBeenCalled();
    expect(commandMock("importMediaPaths")).not.toHaveBeenCalled();
  });

  it("失败经 `onError` 回流且计 0 件——不能把一次失败伪装成「导入了 0 个文件」", async () => {
    setCommandReply("pickMediaFiles", { status: "error", error: "MODEL_MISSING" });
    const onError = vi.fn();
    const { result } = renderHook(() => useTranscribeImport(onError), { wrapper });

    let queued = -1;
    await act(async () => {
      queued = await result.current.start();
    });

    expect(onError).toHaveBeenCalledWith("MODEL_MISSING");
    expect(queued).toBe(0);
  });

  it("在途时不重复唤起（对话框已经开着，再开一个是两份选择）", async () => {
    let release: (value: unknown) => void = () => {};
    setCommandReply("pickMediaFiles", () => new Promise((resolve) => (release = resolve)));
    const { result } = renderHook(() => useTranscribeImport(() => {}), { wrapper });

    let first: Promise<number> = Promise.resolve(0);
    act(() => {
      first = result.current.start();
    });
    await waitFor(() => expect(result.current.importing).toBe(true));
    await act(async () => {
      expect(await result.current.start()).toBe(0);
    });
    expect(commandMock("pickMediaFiles")).toHaveBeenCalledTimes(1);

    await act(async () => {
      release({ status: "ok", data: [] });
      await first;
    });
  });
});

describe("组装根上的三条接线（源码断言，理由见文件头）", () => {
  it("扫描面非空", () => {
    expect(WORKSPACE_APP.length).toBeGreaterThan(200);
  });

  it("text_quick_note：文字捕获恒传 `drafts` 目的地，落点判定在 Rust", () => {
    expect(WORKSPACE_APP).toContain('commands.createNoteFromText(text, "drafts")');
  });

  it("text_quick_note：入口要**显式聚焦**捕获框，不靠挂载副作用", () => {
    // 2026-09-09 评审：这条接线此前只有 `go("quick_notes")`，聚焦全靠 `CaptureBox` 的
    // `autoFocus`——那只在这一格第一次挂载时生效。用户已经站在「速记」时再点这一
    // 项，`go()` 是空操作、组件不重挂载，于是屏幕上什么都不发生。这是「丢了不报错，只是从此不存在」的又一个实例，故钉在这里。
    // 2026-10-08 起文字捕获默认收起（R1）：入口发一次展开请求，由捕获胶囊展开并聚焦
    // （`CaptureBox.openRequest`，行为由 capture-ux.test.ts 真实渲染断言）。
    expect(WORKSPACE_APP).toContain("setCaptureOpenRequest((request) => request + 1)");
    expect(WORKSPACE_APP).toContain("captureOpenRequest={captureOpenRequest}");
  });

  it("new_note：新建正式笔记走 `create_note('note')`", () => {
    expect(WORKSPACE_APP).toContain('commands.createNote("note")');
  });

  it("voice_quick_note：语音速记入口显式把本次会话预设成速记（PRD-02-020）", () => {
    expect(WORKSPACE_APP).toContain('showVoiceInputHud("quick_note")');
  });
});

describe("HUD 落点预设没有缺省值（TDD-07 §2.3）", () => {
  // 规格明写"preset 为必填，无缺省参数兼容"。理由是调用点可读性：留一个
  // `= "current"`，"忘了传"与"就是要 current"从调用点看长得一模一样——而这两者的区别
  // 正是 PRD-07-069 的全部内容。真机 2026-08-26 栽的就是这一下：速记捕获框上的 🎤
  // 靠着那个缺省值拿到了「注入光标」，而它所在的那一格标着「速记」。
  //
  // 这条只能按源码断言：缺省参数是语法，运行时看不见（传了 `undefined` 与不传在
  // 函数里毫无区别），TypeScript 也不会因为多一个缺省值而报错。
  const FRONTEND = import.meta.glob(["/src/**/*.{ts,tsx}", "../../../../../packages/*/src/**/*.{ts,tsx}"], {
    eager: true,
    import: "default",
    query: "?raw",
  }) as Record<string, string>;

  it("扫描面覆盖整个前端源码树", () => {
    expect(Object.keys(FRONTEND).length).toBeGreaterThan(100);
  });

  it("声明处不带缺省值", () => {
    expect(WORKSPACE_APP).not.toMatch(/preset:\s*VoiceInputHudPresetDto\s*=/);
  });

  it("没有任何调用点空着手唤起 HUD", () => {
    const offenders = Object.entries(FRONTEND)
      .filter(([path]) => !path.endsWith(".test.ts") && !path.endsWith(".test.tsx"))
      .filter(([, source]) =>
        /\b(showVoiceInputHud|voiceInputShowHud)\s*\(\s*\)/.test(source),
      )
      .map(([path]) => path);
    expect(offenders, "空参唤起 = 落点由缺省值决定，入口标注随即成为一句空话").toEqual([]);
  });
});

it("会议只看字幕走现有面板，不创建录音或改写默认翻译", async () => {
  const request = { revision: 1, id: "meeting", occurrence_date: "2026-12-12" };
  setCommandReply("checkPermission", { status: "granted" });
  setCommandReply("captionStart", { status: "ok", data: { status: "recording", session_id: "captions" } });
  const { result } = renderHook(() => useRecording({ mode: "caption" }));
  await act(async () => emitEvent("meetingRecordingRequested", { request, live: true, automatic: false, twin: false, target: "en" }));
  expect(commandMock("captionStart")).toHaveBeenCalledWith(expect.any(String), request, expect.anything());
  expect(commandMock("createNote")).not.toHaveBeenCalled();
  expect(commandMock("recordingStartMeeting")).not.toHaveBeenCalled();
  act(() => result.current.actions.setTranslate(false));
  expect(result.current.translateEnabled).toBe(false);
  expect(commandMock("setSetting")).not.toHaveBeenCalled();
});

describe("实时字幕第一次用麦克风", () => {
  it("点「开始」就问，允许后字幕接着开始", async () => {
    const answer = pendingMicrophoneAnswer();
    const { result } = renderHook(() => useRecording({ mode: "caption" }));
    act(() => void result.current.actions.start());
    await waitFor(() => expect(result.current.askingMicrophone).toBe(true));
    expect(result.current.state.status).toBe("idle");
    await answer("granted");
    expect(commandMock("captionStart")).toHaveBeenCalledTimes(1);
    expect(result.current.state.status).toBe("recording");
  });

  it("不允许才进错误态", async () => {
    const answer = pendingMicrophoneAnswer();
    const { result } = renderHook(() => useRecording({ mode: "caption" }));
    act(() => void result.current.actions.start());
    await answer("denied");
    expect(commandMock("captionStart")).not.toHaveBeenCalled();
    expect(result.current.state.message_key).toBe("recording:error.microphone_permission");
  });

  it("等回答时关掉了字幕窗：答完不再开始", async () => {
    const answer = pendingMicrophoneAnswer();
    const { result } = renderHook(() => useRecording({ mode: "caption" }));
    act(() => void result.current.actions.start());
    await waitFor(() => expect(result.current.askingMicrophone).toBe(true));
    await act(() => result.current.actions.dismiss());
    await answer("granted");
    expect(commandMock("captionStart")).not.toHaveBeenCalled();
  });

  it("会议只看字幕：等回答时改了翻译语言，允许后照样开始这一场", async () => {
    const answer = pendingMicrophoneAnswer();
    const request = { revision: 1, id: "meeting", occurrence_date: "2026-12-12" };
    const { result } = renderHook(() => useRecording({ mode: "caption" }));
    act(() => emitEvent("meetingRecordingRequested", { request, live: true, automatic: false, twin: false, target: "en" }));
    await waitFor(() => expect(result.current.askingMicrophone).toBe(true));
    act(() => result.current.actions.setTranslateTarget("zh"));
    await answer("granted");
    expect(commandMock("captionStart")).toHaveBeenCalledWith(expect.any(String), request, expect.anything());
  });
});
