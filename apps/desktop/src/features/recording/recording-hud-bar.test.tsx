// @vitest-environment happy-dom
/// <reference types="vite/client" />
/**
 * 录音控制条（ADR-137 H5）：一行就是整扇窗；停止是中性强调；归档后给「已保存 · 打开」。
 * 会话与命令归 `useRecording`（这里替成受控的假实现），本文件只看渲染与回执。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("../../hooks/use-hud-window-auto-grow", () => ({ useHudWindowAutoGrow: () => {} }));
vi.mock("../../hooks/use-window-drag", () => ({
  useWindowDrag: () => ({ onPointerDown: vi.fn() }),
}));
vi.mock("./use-translation-mirror", () => ({
  useTranslationMirror: () => ({ separate: false, setSeparate: vi.fn() }),
}));

let controller: Record<string, unknown> = {};
vi.mock("./use-recording", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./use-recording")>();
  return { ...actual, useRecording: () => controller };
});

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { RecordingHud } from "./RecordingHud";
import recordingCss from "./recording.css?raw";

function fakeRecording(status: string, extra: Record<string, unknown> = {}) {
  return {
    state: {
      status,
      purpose: "record",
      session_id: status === "idle" ? null : "s1",
      note_rel: null,
      elapsed_ms: 12_000,
      message_key: `recording:status.${status}`,
      message_detail: null,
    },
    levels: [],
    systemLevels: [],
    degradedTier: null,
    degradedReason: null,
    executor: null,
    transcribeStopped: null,
    translateStopped: null,
    transcribeReconnecting: false,
    transcript: [],
    hypotheses: [],
    translations: [],
    microphoneMuted: false,
    archivedNote: null,
    clearArchivedNote: vi.fn(),
    transcribeEnabled: false,
    translateEnabled: false,
    translateTarget: "en",
    transcribeLang: "auto",
    detectedLang: null,
    devices: [],
    captureSource: "input_device",
    inputDevice: "",
    actions: new Proxy({}, { get: () => vi.fn(() => Promise.resolve({ ok: true })) }),
    ...extra,
  };
}

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listSettings", { status: "ok", data: [] });
});
afterEach(cleanup);

describe("录音控制条", () => {
  it("空闲：身份位是唯一的「开始录音」，同一行是当前配置，不显示 00:00", () => {
    controller = fakeRecording("idle");
    const view = render(withI18n(createElement(RecordingHud)));
    expect(view.container.querySelectorAll(".luna-hud-header")).toHaveLength(1);
    expect(screen.getByText(t("recording:action.start"))).toBeTruthy();
    expect(view.container.querySelector(".luna-rec-hud__config-summary")).not.toBeNull();
    expect(view.container.querySelector(".luna-rec-hud__timer")).toBeNull();
  });

  it("预约倒计时只显示跳过，按本场标识取消，不发起采音", async () => {
    controller = fakeRecording("idle");
    setCommandReply("calendarSkipCountdown", { status: "ok", data: null });
    render(withI18n(createElement(RecordingHud)));
    await act(async () => emitEvent("meetingCountdown", { session: "scheduled", seconds: 8 }));
    expect(screen.getByText(t("recording:countdown.starts", { seconds: 8 }))).toBeTruthy();
    fireEvent.click(screen.getByText(t("recording:countdown.skip")));
    expect(commandMock("calendarSkipCountdown")).toHaveBeenCalledWith("scheduled");
    expect(commandMock("recordingStart")).not.toHaveBeenCalled();
    await act(async () => emitEvent("meetingCountdown", null));
    expect(screen.queryByText(t("recording:countdown.skip"))).toBeNull();
  });

  it("录音中：计时占身份位，暂停 / 书签 / 停止在同一行，停止是中性强调", () => {
    controller = fakeRecording("recording");
    const view = render(withI18n(createElement(RecordingHud)));
    const header = view.container.querySelector(".luna-hud-header")!;
    expect(header.querySelector(".luna-rec-hud__timer")).not.toBeNull();
    expect(within(header as HTMLElement).getByLabelText(t("recording:action.pause"))).toBeTruthy();
    const stop = screen.getByText(t("recording:action.stop")).closest("button")!;
    expect(stop.className).toContain("luna-btn--secondary");
    expect(stop.className).not.toContain("luna-btn--danger");
  });

  it("两条音量叠在一行里：最响也不高过各自那一半，控制条不被顶高", () => {
    const loud = Array.from({ length: 16 }, () => ({ peak: 1, rms: 1 }));
    controller = fakeRecording("recording", { captureSource: "both", levels: loud, systemLevels: loud });
    const view = render(withI18n(createElement(RecordingHud)));
    const bars = [...view.container.querySelectorAll(".luna-rec-hud__meters .luna-hud-meter__bar")];
    expect(bars.length).toBeGreaterThan(0);
    expect(bars.map((bar) => bar.getAttribute("data-level"))).toEqual(bars.map(() => "4"));
    // 竖排里的 `flex: 1` 会让行高跟着柱子走，写死的高度不生效。
    const row = recordingCss.match(/\.luna-rec-hud__meters \.luna-rec-hud__meter \{([^}]*)\}/)![1];
    expect(row).toContain("flex: 0 0 var(--hud-meter-size-5);");
  });

  it("电脑声音没试过就开录：停下来打开会前检查，只录麦克风要自己选；试通后红字撤掉", async () => {
    const preflight = (ready: boolean) => ({
      microphone: "granted", system_audio: ready ? "ready" : "needs_check", microphone_required: false,
      microphone_fallback: !ready, fallback_requires_confirmation: !ready,
    });
    setCommandReply("recordingAudioPreflight", preflight(false));
    controller = fakeRecording("error", { captureSource: "both" });
    (controller.state as Record<string, unknown>).message_key = "recording:error.system_audio_preparation";
    render(withI18n(createElement(RecordingHud)));
    await act(async () => {});
    expect(screen.getByText(t("recording:sound_check.system"))).toBeTruthy();
    expect(screen.getByText(t("recording:sound_check.start_microphone_only"))).toBeTruthy();
    expect(screen.queryAllByText(t("recording:error.system_audio_preparation"))).not.toHaveLength(0);

    setCommandReply("recordingAudioPreflight", preflight(true));
    setCommandReply("recordingCheckSound", { status: "ok", data: "signal" });
    await act(async () => { fireEvent.click(screen.getByText(t("recording:sound_check.system"))); });
    expect(screen.getByText(t("recording:action.start"))).toBeTruthy();
    expect(screen.queryAllByText(t("recording:error.system_audio_preparation"))).toHaveLength(0);
  });

  it("麦克风被拒：原因在开始键旁说一次，底部不再重复，办法在会前检查里", async () => {
    setCommandReply("recordingAudioPreflight", {
      microphone: "denied", system_audio: "ready", microphone_required: true,
      microphone_fallback: false, fallback_requires_confirmation: false,
    });
    controller = fakeRecording("error");
    (controller.state as Record<string, unknown>).message_key = "recording:error.microphone_permission";
    const { container } = render(withI18n(createElement(RecordingHud)));
    await act(async () => {});
    const reason = t("recording:error.microphone_permission");
    expect(container.querySelector(".luna-rec-hud__lane-text")?.textContent).toBe(reason);
    expect(container.querySelector(".luna-hud-receipt")).toBeNull();
    expect(screen.getByText(t("recording:sound_check.description"))).toBeTruthy();
  });

  describe("还没问过麦克风", () => {
    beforeEach(() =>
      setCommandReply("recordingAudioPreflight", {
        microphone: "not_determined", system_audio: "ready", microphone_required: true,
        microphone_fallback: false, fallback_requires_confirmation: false,
      }),
    );

    it("开始键就是「开始录音」，点它直接开始（由开始那一步去问），不先绕去会前检查", async () => {
      const start = vi.fn();
      controller = fakeRecording("idle", { actions: { start } });
      render(withI18n(createElement(RecordingHud)));
      await act(async () => {});
      fireEvent.click(screen.getByText(t("recording:action.start")));
      expect(start).toHaveBeenCalledTimes(1);
      expect(screen.queryByText(t("recording:sound_check.description"))).toBeNull();
    });

    it("等用户答系统弹窗时开始键转圈、点不动", async () => {
      controller = fakeRecording("idle", { askingMicrophone: true });
      render(withI18n(createElement(RecordingHud)));
      await act(async () => {});
      const button = screen.getByText(t("recording:action.start")).closest("button")!;
      expect(button.disabled).toBe(true);
      expect(button.querySelector(".luna-spinner")).not.toBeNull();
    });

    it("开会的那一场照旧先去会前检查", async () => {
      controller = fakeRecording("idle", { meetingSession: true });
      render(withI18n(createElement(RecordingHud)));
      await act(async () => {});
      fireEvent.click(screen.getByText(t("recording:sound_check.prepare_microphone")));
      expect(screen.getByText(t("recording:sound_check.description"))).toBeTruthy();
    });
  });

  it("归档之后给「已保存 · 打开」，打开去录音详情", () => {
    controller = fakeRecording("idle", { archivedNote: "Recordings/周会.md" });
    const seen: string[] = [];
    const onNavigate = (event: Event) => {
      seen.push((event as CustomEvent<string>).detail);
      event.preventDefault();
    };
    window.addEventListener(NAVIGATE_EVENT, onNavigate);
    render(withI18n(createElement(RecordingHud)));
    expect(screen.getByText(t("recording:status.saved"))).toBeTruthy();
    fireEvent.click(screen.getByText(t("recording:action.openRecording")));
    expect(seen).toEqual(["recording://Recordings/周会.md"]);
    window.removeEventListener(NAVIGATE_EVENT, onNavigate);
  });
});
