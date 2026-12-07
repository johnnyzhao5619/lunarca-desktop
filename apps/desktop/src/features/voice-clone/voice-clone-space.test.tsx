// @vitest-environment happy-dom
/**
 * 语音克隆空间（PRD-22-002 / 042 / 057 / 058，TDD-18 §6.2 / §6.5 / §6.7）：可用性、向导还是首页、向导停在
 * 哪一步，全由 Rust 合成（`voice_clone_state` 与 `voice_clone://state`），本页只按快照渲染。
 *
 * 钉住：不可用时只显示那一个原因与它的可执行动作；没有可用的声音时是四步向导（当前步标出、已过的步标
 * 完成、回到第一步写明原因），等待步开页通知 Rust 自动刷新、试听与连接两步的「下一步 / 跳过 / 完成」各记
 * 进度；有了声音就是会议分身首页，「我的声音」「说过的话」是它的二级页，可返回；「我的声音」页能试听、
 * 重新录制（有未提交的段时离开先确认）与删除（先确认，失败照写原因）；「说过的话」页逐条重播、能存时才
 * 给保存、删除先确认、保留条数改设置；Rust 广播后界面跟着换。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: ((frame: unknown) => void) | null = null;
  },
}));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type {
  AssistantRow,
  HistoryEntry,
  PreviewSnapshot,
  TrainingSnapshot,
  TwinSnapshot,
  VoiceCloneAvailability,
  VoiceCloneStateChanged,
  VoiceRow,
} from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { ConfirmHost } from "../../components/ConfirmHost";
import { VoiceCloneSpace } from "./VoiceCloneSpace";

const VOICE: VoiceRow = {
  id: "v1",
  provider: "cartesia",
  label: "My voice",
  created_at: 1_796_040_000,
  progress: { kind: "ready" },
  supports_speed: true,
  needs_rerecord: false,
};

function state(overrides: Partial<VoiceCloneStateChanged> = {}): VoiceCloneStateChanged {
  return {
    availability: "available",
    surface: "home",
    setup_step: null,
    setup_reason: null,
    voice: VOICE,
    replacement: null,
    training_provider: "cartesia",
    ...overrides,
  };
}

function setup(step: NonNullable<VoiceCloneStateChanged["setup_step"]>, overrides: Partial<VoiceCloneStateChanged> = {}) {
  return state({ surface: "setup", setup_step: step, voice: null, ...overrides });
}

function entry(id: string, overrides: Partial<HistoryEntry> = {}): HistoryEntry {
  return {
    id,
    created_at: 1_796_040_000,
    source: "assistant",
    voice_id: "v1",
    voice_label: "My voice",
    speed_percent: 100,
    text: `<b>Said ${id}</b>`,
    duration_ms: 65_000,
    complete: true,
    ...overrides,
  };
}

function preview(overrides: Partial<PreviewSnapshot> = {}): PreviewSnapshot {
  return {
    open: true,
    voice: { id: "v1", label: "My voice", supports_speed: true },
    lane: "ready",
    speaking: false,
    playing_local: false,
    problem: null,
    sample: "Hello, this is my voice.",
    speed: { percent: 100, min: 70, max: 120, step: 5 },
    can_save: true,
    history: [],
    history_keep: 50,
    history_keep_max: 1000,
    recording: false,
    recording_mix: null,
    notice: null,
    output_device: "",
    output_devices: [],
    saved_path: null,
    ...overrides,
  };
}

function training(overrides: Partial<TrainingSnapshot> = {}): TrainingSnapshot {
  return {
    provider: "cartesia",
    lines: [{ text: "Good morning.", take: null }],
    recording: null,
    previewing: null,
    progress: null,
    status_card: null,
    can_submit: false,
    submit_blocker: { kind: "need_more_speech", missing_seconds: 10 },
    level_zone: { low: 77, high: 255 },
    failed_voices: [],
    notice: null,
    ...overrides,
  };
}

function twin(assistants: AssistantRow[]): TwinSnapshot {
  return {
    phase: "idle",
    session: {
      active: false,
      mode: "semi_auto",
      current: null,
      slot_free: true,
      drafts: [],
      last: null,
      ignored: 0,
      notice: null,
      connected: true,
      lease_ok: true,
      lane: null,
      voice: null,
      tts_paused: false,
    },
    problem: null,
    output_device: "",
    output_devices: [],
    recording_mix: null,
    panel: false,
    disclosure_tip: null,
    connect: {
      assistants,
      hookup: {
        mcp_url: "https://api.example/mcp/twin",
        cursor_link: "cursor://install",
        vscode_link: "vscode:mcp/install",
        claude_code_command: "claude mcp add lunarca",
        codex_command: "codex mcp add lunarca",
        codex_key_env_var: null,
        web_guides: [],
        developer_guide: "https://lunarca.app/connect.html#custom",
      },
    },
  };
}

function reply(data: VoiceCloneStateChanged) {
  setCommandReply("voiceCloneState", { status: "ok", data });
}

function previewReply(data: PreviewSnapshot) {
  for (const name of [
    "voiceClonePreviewEnter",
    "voiceClonePreviewState",
    "voiceClonePreviewSay",
    "voiceClonePreviewStop",
    "voiceCloneHistoryPlay",
    "voiceCloneHistorySave",
    "voiceCloneHistoryDelete",
  ]) {
    setCommandReply(name, { status: "ok", data });
  }
}

function trainingReply(data: TrainingSnapshot) {
  for (const name of ["voiceCloneTrainingState", "voiceCloneTrainingRefresh", "voiceCloneTrainingClear"]) {
    setCommandReply(name, { status: "ok", data });
  }
}

function renderSpace() {
  return render(
    withI18n(
      <ConfirmHost>
        <VoiceCloneSpace />
      </ConfirmHost>,
    ),
  );
}

function button(key: string) {
  return screen.getByRole("button", { name: t(`workspace:${key}`) }) as HTMLButtonElement;
}

/** 确认框的确认键（与页上同名按钮重名时取最后一个，即对话框里的那个）。 */
function confirmButton(key: string) {
  const all = screen.getAllByRole("button", { name: t(`workspace:${key}`) });
  return all[all.length - 1]!;
}

function recordRoutes() {
  const list: string[] = [];
  const listener = (event: Event) => {
    list.push(String((event as CustomEvent).detail));
    event.preventDefault();
  };
  window.addEventListener(NAVIGATE_EVENT, listener);
  return { list, stop: () => window.removeEventListener(NAVIGATE_EVENT, listener) };
}

beforeEach(resetBindingsDouble);
afterEach(cleanup);

describe("不可用", () => {
  const reasons: { reason: Exclude<VoiceCloneAvailability, "available">; route: string | null }[] = [
    { reason: "app_disabled", route: "apps://voice_clone" },
    { reason: "signed_out", route: "settings://account" },
    { reason: "account_erasing", route: "settings://account/deletion" },
    { reason: "no_entitlement", route: "settings://account/billing" },
    { reason: "organization_server", route: "settings://account" },
    { reason: "service_not_ready", route: null },
    { reason: "strict_local", route: "settings://privacy/privacy.strict_local" },
  ];

  it.each(reasons)("$reason：只显示这一个原因与它的动作，没有向导也没有首页", async ({ reason, route }) => {
    reply(state({ availability: reason, surface: null, voice: null }));
    const routes = recordRoutes();
    renderSpace();
    expect(await screen.findByText(t(`workspace:voiceClone.reason.${reason}.title`))).toBeTruthy();
    expect(screen.getByText(t(`workspace:voiceClone.reason.${reason}.body`))).toBeTruthy();
    expect(screen.queryByRole("list", { name: t("workspace:voiceClone.setup.steps") })).toBeNull();
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.voice.title") })).toBeNull();
    for (const other of reasons.filter((r) => r.reason !== reason)) {
      expect(screen.queryByText(t(`workspace:voiceClone.reason.${other.reason}.title`))).toBeNull();
    }
    const action = screen.queryByRole("button", { name: t(`workspace:voiceClone.reason.${reason}.action`) });
    if (route === null) {
      expect(action).toBeNull();
    } else {
      fireEvent.click(action!);
      expect(routes.list).toEqual([route]);
    }
    routes.stop();
  });
});

describe("设置向导", () => {
  function currentStep() {
    const list = screen.getByRole("list", { name: t("workspace:voiceClone.setup.steps") });
    return list.querySelector('[aria-current="step"]')?.textContent ?? "";
  }

  it("① 录制：标出当前步，页里是录制面板；回到第一步时先写原因", async () => {
    trainingReply(training());
    reply(setup("record", { setup_reason: { kind: "failed", reason: { kind: "sample" } } }));
    renderSpace();
    expect(await screen.findByText(t("workspace:voiceClone.setup.record.title"))).toBeTruthy();
    expect(currentStep()).toContain(t("workspace:voiceClone.setup.step.record"));
    expect(screen.getByText(t("workspace:voiceClone.setup.reason.failed"))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.card.failed.sample"))).toBeTruthy();
    expect(await screen.findByText(t("workspace:voiceClone.record.requirement.cartesia"))).toBeTruthy();
    // 首页的二级页入口这时不出现。
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.voice.title") })).toBeNull();
  });

  it("① 录制：声音失效时写明要重新录制", async () => {
    trainingReply(training());
    reply(setup("record", { setup_reason: { kind: "needs_rerecord" } }));
    renderSpace();
    expect(await screen.findByText(t("workspace:voiceClone.setup.reason.needs_rerecord"))).toBeTruthy();
  });

  it("② 等待处理：显示进度、前一步标完成；开页通知 Rust 自动刷新，可重新查询，离开即停", async () => {
    reply(setup("waiting", { voice: { ...VOICE, progress: { kind: "processing" } } }));
    const view = renderSpace();
    expect(await screen.findByText(t("workspace:voiceClone.record.card.title.processing"))).toBeTruthy();
    const list = screen.getByRole("list", { name: t("workspace:voiceClone.setup.steps") });
    expect(list.querySelectorAll('[data-done="true"]')).toHaveLength(1);
    expect(currentStep()).toContain(t("workspace:voiceClone.setup.step.waiting"));
    await waitFor(() => expect(commandMock("voiceCloneTrainingWatch")).toHaveBeenCalledWith(true));
    fireEvent.click(button("voiceClone.record.submission.recheck"));
    await waitFor(() => expect(commandMock("voiceCloneTrainingRefresh")).toHaveBeenCalled());
    view.unmount();
    expect(commandMock("voiceCloneTrainingWatch")).toHaveBeenLastCalledWith(false);
  });

  it("③ 试听：说一句听听，「下一步」记进度", async () => {
    previewReply(preview());
    reply(setup("preview", { voice: VOICE }));
    renderSpace();
    const sentence = (await screen.findByRole("textbox", { name: t("workspace:voiceClone.preview.sentence") })) as HTMLTextAreaElement;
    expect(sentence.value).toBe("Hello, this is my voice.");
    fireEvent.click(button("voiceClone.preview.play"));
    await waitFor(() => expect(commandMock("voiceClonePreviewSay")).toHaveBeenCalledWith("Hello, this is my voice."));
    fireEvent.click(button("voiceClone.setup.preview.next"));
    await waitFor(() => expect(commandMock("voiceCloneSetupComplete")).toHaveBeenCalledWith("preview"));
  });

  it("④ 连接：一个都没连上是「跳过」，连上了是「完成」，都记进度", async () => {
    setCommandReply("voiceCloneTwinState", { status: "ok", data: twin([]) });
    setCommandReply("voiceCloneTwinConnectWatch", { status: "ok", data: twin([]) });
    reply(setup("connect", { voice: VOICE }));
    renderSpace();
    expect(await screen.findByText(t("workspace:voiceClone.connect.empty"))).toBeTruthy();
    await waitFor(() => expect(commandMock("voiceCloneTwinConnectWatch")).toHaveBeenCalledWith(true));
    fireEvent.click(button("voiceClone.setup.connect.skip"));
    await waitFor(() => expect(commandMock("voiceCloneSetupComplete")).toHaveBeenCalledWith("connect"));
    cleanup();

    const row: AssistantRow = {
      id: "c1",
      name: "Claude",
      origin: { kind: "oauth", verified: true },
      status: "connected",
      last_draft_at: null,
    };
    setCommandReply("voiceCloneTwinState", { status: "ok", data: twin([row]) });
    setCommandReply("voiceCloneTwinConnectWatch", { status: "ok", data: twin([row]) });
    renderSpace();
    expect(await screen.findByText("Claude")).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.setup.connect.skip") })).toBeNull();
    fireEvent.click(button("voiceClone.setup.connect.done"));
    await waitFor(() => expect(commandMock("voiceCloneSetupComplete")).toHaveBeenLastCalledWith("connect"));
  });

  it("Rust 广播做好了：向导换成会议分身首页", async () => {
    reply(setup("waiting", { voice: { ...VOICE, progress: { kind: "processing" } } }));
    renderSpace();
    await screen.findByText(t("workspace:voiceClone.setup.waiting.title"));
    await act(async () => {
      emitEvent("voiceCloneState", state());
    });
    expect(await screen.findByRole("button", { name: t("workspace:voiceClone.voice.title") })).toBeTruthy();
    expect(screen.queryByRole("list", { name: t("workspace:voiceClone.setup.steps") })).toBeNull();
  });
});

describe("会议分身首页与二级页", () => {
  it("首页给「我的声音」「说过的话」；进二级页后可返回", async () => {
    previewReply(preview());
    reply(state());
    renderSpace();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.voice.title") }));
    expect(await screen.findByRole("heading", { name: t("workspace:voiceClone.voice.title") })).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.history.title") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.title") }));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.history.title") }));
    expect(await screen.findByRole("heading", { name: t("workspace:voiceClone.history.title") })).toBeTruthy();
  });

  it("「我的声音」：写明状态、录制时间与数据去向；删除先确认，失败照写原因", async () => {
    previewReply(preview());
    reply(state());
    setCommandReply("voiceCloneVoiceDelete", { status: "error", error: "voice_unavailable" });
    renderSpace();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.voice.title") }));
    expect(await screen.findByText(t("workspace:voiceClone.record.card.title.ready"))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.voice.destination.recipient.cartesia"))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.confirm.exception"))).toBeTruthy();
    fireEvent.click(button("voiceClone.voice.delete.action"));
    expect(await screen.findByText(t("workspace:voiceClone.voice.delete.title"))).toBeTruthy();
    expect(commandMock("voiceCloneVoiceDelete")).not.toHaveBeenCalled();
    fireEvent.click(confirmButton("voiceClone.voice.delete.confirm"));
    await waitFor(() => expect(commandMock("voiceCloneVoiceDelete")).toHaveBeenCalledWith("v1"));
    expect(await screen.findByText(t("workspace:voiceClone.voice.delete.error.still_processing"))).toBeTruthy();
  });

  it("「我的声音」：替换在途时不能再重新录制，并显示新声音的进度", async () => {
    previewReply(preview());
    reply(state({ replacement: { ...VOICE, id: "v2", progress: { kind: "processing" } } }));
    renderSpace();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.voice.title") }));
    expect(await screen.findByText(t("workspace:voiceClone.voice.replacing"))).toBeTruthy();
    expect(button("voiceClone.voice.rerecord.action").disabled).toBe(true);
    expect(screen.getByText(t("workspace:voiceClone.voice.rerecord.one_at_a_time"))).toBeTruthy();
  });

  it("「我的声音」：重新录制有未提交的段时返回首页先确认，确认后才清空", async () => {
    previewReply(preview());
    trainingReply(
      training({
        lines: [
          {
            text: "Good morning.",
            take: {
              script_index: 0,
              duration_ms: 6_000,
              voiced_ms: 5_000,
              hints: [],
              too_short: false,
              keep_clipped: false,
              gain_db: 0,
            },
          },
        ],
      }),
    );
    reply(state());
    renderSpace();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.voice.title") }));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.voice.rerecord.action") }));
    await screen.findByText(t("workspace:voiceClone.record.line.recorded", { seconds: 6, voiced: 5 }));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.title") }));
    expect(await screen.findByText(t("workspace:voiceClone.record.leave.title"))).toBeTruthy();
    expect(commandMock("voiceCloneTrainingClear")).not.toHaveBeenCalled();
    fireEvent.click(confirmButton("voiceClone.record.leave.confirm"));
    await waitFor(() => expect(commandMock("voiceCloneTrainingClear")).toHaveBeenCalled());
    expect(await screen.findByRole("button", { name: t("workspace:voiceClone.history.title") })).toBeTruthy();
  });

  it("「说过的话」：正文按纯文本显示，逐条重播；能存时才给保存；删除先确认；保留条数改设置", async () => {
    previewReply(preview({ history: [entry("h1"), entry("h2", { complete: false })] }));
    reply(state());
    const view = renderSpace();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.history.title") }));
    expect(await screen.findByText("<b>Said h1</b>")).toBeTruthy();
    expect(view.container.querySelector("b")).toBeNull();
    expect(screen.getByText(t("workspace:voiceClone.history.incomplete"))).toBeTruthy();
    expect(view.container.textContent).toContain("1:05");

    fireEvent.click(screen.getAllByRole("button", { name: t("workspace:voiceClone.history.play") })[1]!);
    await waitFor(() => expect(commandMock("voiceCloneHistoryPlay")).toHaveBeenCalledWith("h2"));
    fireEvent.click(screen.getAllByRole("button", { name: t("workspace:voiceClone.history.save") })[0]!);
    await waitFor(() => expect(commandMock("voiceCloneHistorySave")).toHaveBeenCalledWith("h1"));

    fireEvent.click(screen.getAllByRole("button", { name: t("workspace:voiceClone.history.delete") })[0]!);
    expect(await screen.findByText(t("workspace:voiceClone.history.delete_title"))).toBeTruthy();
    expect(commandMock("voiceCloneHistoryDelete")).not.toHaveBeenCalled();
    fireEvent.click(confirmButton("voiceClone.history.delete"));
    await waitFor(() => expect(commandMock("voiceCloneHistoryDelete")).toHaveBeenCalledWith("h1"));

    fireEvent.change(screen.getByRole("combobox", { name: t("workspace:voiceClone.history.keep") }), {
      target: { value: "200" },
    });
    await waitFor(() =>
      expect(commandMock("setSetting")).toHaveBeenCalledWith("voice_clone.history_keep", { kind: "int", value: 200 }),
    );
  });

  it("「说过的话」：录音中不给保存并说明原因", async () => {
    previewReply(preview({ history: [entry("h1")], can_save: false, recording: true }));
    reply(state());
    renderSpace();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.history.title") }));
    await screen.findByText("<b>Said h1</b>");
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.history.save") })).toBeNull();
    expect(screen.getByText(t("workspace:voiceClone.history.no_save_recording"))).toBeTruthy();
  });
});
