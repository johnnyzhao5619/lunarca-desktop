// @vitest-environment happy-dom
/**
 * 录音页的主区与录音面板共用同一份选项：页上改的写回设置、面板跟着设置事件更新；
 * 应用内「开始录音」只开始、不会把正在录的停掉（PRD-04-001、PRD-07-012）。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    onmessage = () => {};
  },
}));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ComputeLocation, SettingSpecDto, SettingValueDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { createSettingSpecFixture } from "../settings/settings-test-fixture";
import { RecordingStart } from "./RecordingStart";
import { useRecording } from "./use-recording";

const flush = () => act(async () => {});
const str = (value: string): SettingValueDto => ({ kind: "str", value });
const bool = (value: boolean): SettingValueDto => ({ kind: "bool", value });

function specs(over: Record<string, SettingValueDto> = {}): SettingSpecDto[] {
  const select = (values: string[]) => ({
    kind: "select" as const,
    style: "dropdown" as const,
    options: values,
  });
  const spec = (key: string, value: SettingValueDto, control?: unknown) =>
    createSettingSpecFixture({
      key,
      i18n_key: `settings:${key}`,
      surface: { kind: "in_place", place: "recording", route: null },
      current_value: over[key] ?? value,
      ...(control ? { control: control as SettingSpecDto["control"] } : {}),
    });
  return [
    spec("recording.capture_source", str("input_device"), select(["input_device", "both"])),
    spec("realtime.transcribe_lang", str("auto"), select(["auto", "zh"])),
    spec("realtime.transcribe_enabled", bool(true), { kind: "toggle" }),
    spec("realtime.translate_enabled", bool(false), { kind: "toggle" }),
    spec("realtime.translate_target_lang", str("en"), select(["en", "zh"])),
  ];
}

async function show(active = false, over: Record<string, SettingValueDto> = {}, importing = false) {
  setCommandReply("listSettings", { status: "ok", data: specs(over) });
  const props = { onStart: vi.fn(), onReturn: vi.fn(), importing, onImport: vi.fn() };
  render(withI18n(<RecordingStart active={active} shortcut="⌥R" {...props} />));
  await flush();
  return props;
}

const translateTo = () => screen.getByRole("combobox", { name: t("recording:option.translateTo") });

beforeEach(resetBindingsDouble);
afterEach(cleanup);

describe("录音页的主区", () => {
  it("一颗按钮就开始；已经在录时换成回到面板，选项收起", async () => {
    const idle = await show();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:capture.startRecording") }));
    expect(idle.onStart).toHaveBeenCalledOnce();
    cleanup();

    const active = await show(true);
    expect(screen.queryByRole("combobox")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:create.repairReturnToRecording") }));
    expect(active.onReturn).toHaveBeenCalledOnce();
    expect(active.onStart).not.toHaveBeenCalled();
  });

  it("主区就能导入音视频；导入途中转圈、点不动", async () => {
    const importButton = () =>
      screen.getByRole<HTMLButtonElement>("button", { name: t("workspace:capture.importMedia") });
    const idle = await show();
    fireEvent.click(importButton());
    expect(idle.onImport).toHaveBeenCalledOnce();
    expect(importButton().querySelector(".luna-spinner")).toBeNull();
    cleanup();

    await show(false, {}, true);
    expect(importButton().disabled).toBe(true);
    expect(importButton().querySelector(".luna-spinner")).not.toBeNull();
  });

  it("「同时翻译成」一个选择写回开关与目标；选「不翻译」只关开关", async () => {
    await show();
    expect((translateTo() as HTMLSelectElement).value).toBe("");
    fireEvent.change(translateTo(), { target: { value: "zh" } });
    expect(commandMock("setSetting").mock.calls).toEqual([
      ["realtime.translate_target_lang", str("zh")],
      ["realtime.translate_enabled", bool(true)],
    ]);
    cleanup();
    commandMock("setSetting").mockClear();

    await show(false, { "realtime.translate_enabled": bool(true) });
    fireEvent.change(translateTo(), { target: { value: "" } });
    expect(commandMock("setSetting").mock.calls).toEqual([["realtime.translate_enabled", bool(false)]]);
  });

  it("两路声音各自识别语言，此时不给「说的语言」", async () => {
    await show();
    expect(screen.getByText(t("settings:realtime.transcribe_lang"))).toBeTruthy();
    cleanup();
    await show(false, { "recording.capture_source": str("both") });
    expect(screen.queryByText(t("settings:realtime.transcribe_lang"))).toBeNull();
  });

  it.each([
    ["device", "official_cloud", "workspace:capture.where.device"],
    ["server", "official_cloud", "workspace:capture.where.official_cloud"],
    ["server", "organization", "workspace:capture.where.organization"],
  ] as const)("声音去哪儿按此刻的实际去向写：%s / %s", async (route, location, key) => {
    setCommandReply("computeStatus", {
      status: "ok",
      data: {
        location: location satisfies ComputeLocation,
        routes: [{ capability: "transcription", location: route, reason: "server_default" }],
      },
    });
    await show();
    await act(() => refreshComputeStatus());
    expect(screen.getByText(t(key))).toBeTruthy();
  });
});

describe("录音面板", () => {
  async function panel() {
    setCommandReply("listSettings", { status: "ok", data: specs() });
    setCommandReply("listAudioInputDevices", []);
    setCommandReply("createNote", { status: "ok", data: { path: "Recordings/a.md" } });
    setCommandReply("recordingStart", (session: unknown) => ({
      status: "ok",
      data: {
        status: "recording",
        purpose: "record",
        session_id: session,
        note_rel: "Recordings/a.md",
        elapsed_ms: 0,
        message_key: "recording:status.recording",
        message_detail: null,
      },
    }));
    setCommandReply("recordingState", {
      status: "idle",
      purpose: "record",
      session_id: null,
      note_rel: null,
      elapsed_ms: 0,
      message_key: "recording:status.idle",
      message_detail: null,
    });
    const view = renderHook(() => useRecording());
    await flush();
    return view;
  }

  it("在录音页改了选项，常驻面板跟着更新", async () => {
    const view = await panel();
    expect(view.result.current.transcribeLang).toBe("auto");
    setCommandReply("listSettings", {
      status: "ok",
      data: specs({
        "realtime.transcribe_lang": str("zh"),
        "realtime.translate_enabled": bool(true),
        "realtime.transcribe_enabled": bool(false),
      }),
    });
    for (const key of ["realtime.transcribe_lang", "realtime.translate_enabled", "realtime.transcribe_enabled"]) {
      emitEvent("settingsChanged", { key });
    }
    await flush();
    expect(view.result.current).toMatchObject({
      transcribeLang: "zh",
      translateEnabled: true,
      transcribeEnabled: false,
    });
  });

  it("应用内「开始录音」只开始：已经在录时再点一次不停、也不重开", async () => {
    const view = await panel();
    await act(async () => window.__lunaRecordingHotkey?.("start"));
    await flush();
    expect(view.result.current.state.status).toBe("recording");
    await act(async () => window.__lunaRecordingHotkey?.("start"));
    await flush();
    expect(commandMock("recordingStart")).toHaveBeenCalledOnce();
    expect(commandMock("recordingStop")).not.toHaveBeenCalled();
  });
});

describe("译文停了能接着译（PRD-04-003）", () => {
  const running = {
    status: "recording",
    purpose: "caption",
    session_id: "s1",
    note_rel: null,
    elapsed_ms: 0,
    message_key: "recording:status.recording",
    message_detail: null,
  };

  it("重试先收起横幅；还是接不上就再出现；译出一句后收起", async () => {
    setCommandReply("listSettings", { status: "ok", data: specs() });
    setCommandReply("checkPermission", { status: "granted" });
    setCommandReply("captionStart", { status: "ok", data: running });
    const { result } = renderHook(() => useRecording({ mode: "caption" }));
    await flush();
    await act(async () => result.current.actions.start());
    const channel = commandMock("captionStart").mock.calls[0]?.[2] as { onmessage: (event: unknown) => void };
    const stopped = { kind: "translate_stopped", data: { code: "TIMEOUT" } };
    act(() => channel.onmessage(stopped));
    expect(result.current.translateStopped).toBe("TIMEOUT");

    await act(async () => result.current.actions.retryTranslate());
    expect(commandMock("recordingRetryTranslate")).toHaveBeenCalledWith("s1");
    expect(result.current.translateStopped).toBeNull();

    act(() => channel.onmessage(stopped));
    expect(result.current.translateStopped).toBe("TIMEOUT");
    act(() => channel.onmessage({ kind: "translate_resumed" }));
    expect(result.current.translateStopped).toBeNull();
  });
});
