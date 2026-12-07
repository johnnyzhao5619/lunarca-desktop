// @vitest-environment happy-dom
/**
 * 会议分身首页与浮窗（PRD-22-024–038 / 042 / 053 / 059–064，TDD-18 §6.8）：判定全在 Rust，这里只按快照渲染、
 * 发命令。
 *
 * 钉住：没有本场时开场，409 只给接管入口、确认后才带 `takeover`；首页带「连接你的助手」卡片，各客户端的
 * 接法走各自的命令；改稿逐条送进 Rust，「说出」排在最后一次改动之后；没有当前稿时当前稿就是空白输入框
 * （自己打一句就能说，没有可舍弃的）；有当前稿时新稿不能顶替、常用句不能填入；常用句的增删改移与填入
 * 各走命令；第一次开场的披露提示只填入、不出声；稿件正文、来源与送稿方按纯文本显示；自动期间显示
 * 「自动播放中」，正在说或有排队时给「停止」；各提示码有文案；浮窗只放送出控制（没有重播），常用句点
 * 一条即填入，收起与「取下一条」走对应命令，并标出当前输出设备。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
// 浮窗外壳借 Tauri 的窗口 API 做拖动与自动增高；与这里要证明的事无关，替掉即可。
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    setSize: () => Promise.resolve(),
    startDragging: () => Promise.resolve(),
  }),
  LogicalSize: class {
    constructor(
      public width: number,
      public height: number,
    ) {}
  },
}));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ConnectCard, Phrase, TwinDraftView, TwinMachineView, TwinNotice, TwinSnapshot } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ConfirmHost } from "../../components/ConfirmHost";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { TwinFloat } from "./TwinFloat";
import { TwinPanel } from "./TwinPanel";

function draft(id: string, overrides: Partial<TwinDraftView> = {}): TwinDraftView {
  return {
    draft_id: id,
    text: `Line ${id}.`,
    sources: [{ label: "Notes", date: "2026-12-03" }],
    origin: "assistant",
    sender: "Claude",
    state: "received",
    expires_in_ms: 42_000,
    queued: false,
    ...overrides,
  };
}

/** 本场中没有当前稿时 Rust 给的空白本地稿（当前槽位就是输入框）。 */
function blank(text = ""): TwinDraftView {
  return draft("", { text, sources: [], origin: "local", sender: null, state: "editing", expires_in_ms: null });
}

function session(overrides: Partial<TwinMachineView> = {}): TwinMachineView {
  return {
    active: true,
    mode: "semi_auto",
    current: blank(),
    slot_free: true,
    drafts: [],
    last: null,
    ignored: 0,
    notice: null,
    connected: true,
    lease_ok: true,
    lane: "ready",
    voice: { id: "v1", label: "Me", supports_speed: true },
    tts_paused: false,
    ...overrides,
  };
}

function snapshot(overrides: Partial<TwinSnapshot> = {}): TwinSnapshot {
  return {
    phase: "active",
    session: session(),
    problem: null,
    output_device: "",
    output_devices: [{ uid: "uid-1", name: "Headphones", is_default: true }],
    recording_mix: null,
    panel: true,
    disclosure_tip: null,
    connect: null,
    ...overrides,
  };
}

function reply(data: TwinSnapshot) {
  for (const name of [
    "voiceCloneTwinState",
    "voiceCloneTwinOpen",
    "voiceCloneTwinEnd",
    "voiceCloneTwinSelect",
    "voiceCloneTwinEdit",
    "voiceCloneTwinSpeak",
    "voiceCloneTwinDiscard",
    "voiceCloneTwinStop",
    "voiceCloneTwinSetAuto",
    "voiceCloneTwinPanel",
    "voiceCloneTwinDisclosure",
    "voiceCloneTwinConnectWatch",
    "voiceClonePhrasesFill",
  ]) {
    setCommandReply(name, { status: "ok", data });
  }
}

function action(key: string) {
  return screen.getByRole("button", { name: t(`workspace:voiceClone.twin.action.${key}`) }) as HTMLButtonElement;
}

function renderPanel() {
  return render(
    withI18n(
      <ConfirmHost>
        <TwinPanel replacing={false} />
      </ConfirmHost>,
    ),
  );
}

beforeEach(resetBindingsDouble);
afterEach(cleanup);

function phrasesReply(list: Phrase[]) {
  for (const name of [
    "voiceClonePhrasesList",
    "voiceClonePhrasesAdd",
    "voiceClonePhrasesUpdate",
    "voiceClonePhrasesMove",
    "voiceClonePhrasesRemove",
  ]) {
    setCommandReply(name, { status: "ok", data: list });
  }
}

const CARD: ConnectCard = {
  assistants: [
    {
      id: "c1",
      name: "<i>Desk bot</i>",
      origin: { kind: "key", prefix: "lk_ab12" },
      status: "connected",
      last_draft_at: null,
    },
  ],
  hookup: {
    mcp_url: "https://api.example/mcp/twin",
    cursor_link: "cursor://install",
    vscode_link: "vscode:mcp/install",
    claude_code_command: "claude mcp add lunarca",
    codex_command: "codex mcp add lunarca",
    codex_key_env_var: null,
    web_guides: [{ assistant: "chatgpt", url: "https://lunarca.app/connect.html#chatgpt" }],
    developer_guide: "https://lunarca.app/connect.html#custom",
  },
};

function recordRoutes() {
  const list: string[] = [];
  const listener = (event: Event) => {
    list.push(String((event as CustomEvent).detail));
    event.preventDefault();
  };
  window.addEventListener(NAVIGATE_EVENT, listener);
  return { list, stop: () => window.removeEventListener(NAVIGATE_EVENT, listener) };
}

describe("会议分身首页", () => {
  it("没有本场时开场；本账户已有本场只给接管入口，确认后才带 takeover", async () => {
    reply(snapshot({ phase: "idle", session: session({ active: false, voice: null, lane: null }) }));
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.twin.open") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinOpen")).toHaveBeenCalledWith(false));
    cleanup();

    reply(
      snapshot({
        phase: "idle",
        session: session({ active: false, voice: null, lane: null }),
        problem: { kind: "session_active" },
      }),
    );
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.twin.problem.session_active"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.takeover.confirm") }));
    expect(await screen.findByText(t("workspace:voiceClone.twin.takeover.title"))).toBeTruthy();
    expect(commandMock("voiceCloneTwinOpen")).not.toHaveBeenCalledWith(true);
    const confirmButtons = screen.getAllByRole("button", { name: t("workspace:voiceClone.twin.takeover.confirm") });
    fireEvent.click(confirmButtons[confirmButtons.length - 1]);
    await waitFor(() => expect(commandMock("voiceCloneTwinOpen")).toHaveBeenCalledWith(true));
  });

  it("开场没成的每个原因都有文案", async () => {
    for (const kind of ["no_voice", "voice_unavailable", "unavailable", "blocked", "failed"] as const) {
      reply(snapshot({ phase: "idle", session: session({ active: false }), problem: { kind } }));
      renderPanel();
      expect(await screen.findByText(t(`workspace:voiceClone.twin.problem.${kind}`))).toBeTruthy();
      cleanup();
    }
  });

  it("改稿逐条送进 Rust，「说出」排在最后一次改动之后", async () => {
    reply(snapshot({ session: session({ current: draft("d1", { state: "editing" }) }) }));
    renderPanel();
    const box = (await screen.findByRole("textbox", { name: t("workspace:voiceClone.twin.current.label") })) as HTMLTextAreaElement;
    expect(box.value).toBe("Line d1.");
    fireEvent.change(box, { target: { value: "Line d1, edited." } });
    fireEvent.click(action("say"));
    await waitFor(() => expect(commandMock("voiceCloneTwinSpeak")).toHaveBeenCalled());
    const edit = commandMock("voiceCloneTwinEdit");
    expect(edit).toHaveBeenLastCalledWith("Line d1, edited.");
    const edits = edit.mock.invocationCallOrder;
    expect(edits[edits.length - 1]!).toBeLessThan(
      commandMock("voiceCloneTwinSpeak").mock.invocationCallOrder[0]!,
    );
  });

  it("有当前稿时新稿不能顶替；没有当前稿时可以选一条", async () => {
    reply(
      snapshot({ session: session({ current: draft("d1", { state: "editing" }), slot_free: false, drafts: [draft("d2")] }) }),
    );
    renderPanel();
    expect((await screen.findByRole("button", { name: t("workspace:voiceClone.twin.action.pick") })).hasAttribute("disabled")).toBe(true);
    cleanup();

    reply(snapshot({ session: session({ drafts: [draft("d2"), draft("d3")] }) }));
    renderPanel();
    expect(await screen.findByPlaceholderText(t("workspace:voiceClone.twin.current.placeholder"))).toBeTruthy();
    const picks = screen.getAllByRole("button", { name: t("workspace:voiceClone.twin.action.pick") });
    fireEvent.click(picks[1]!);
    await waitFor(() => expect(commandMock("voiceCloneTwinSelect")).toHaveBeenCalledWith("d3"));
    // 来源带日期，到期倒计时按整秒。
    expect(screen.getAllByText(t("workspace:voiceClone.twin.draft.expires", { count: 42 }), { exact: false }).length).toBe(2);
  });

  it("半自动给「切到自动」；自动期间显示「自动播放中」，正在说或有排队时给「停止」", async () => {
    reply(snapshot());
    const view = renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.twin.action.auto") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinSetAuto")).toHaveBeenCalledWith(true));
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.twin.action.stop") })).toBeNull();
    view.unmount();

    reply(snapshot({ session: session({ mode: "auto", drafts: [draft("d2", { queued: true })] }) }));
    const auto = renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.twin.mode.auto"))).toBeTruthy();
    expect(auto.container.querySelector('[data-mode="auto"]')).not.toBeNull();
    fireEvent.click(action("stop"));
    await waitFor(() => expect(commandMock("voiceCloneTwinStop")).toHaveBeenCalled());
    fireEvent.click(action("semi"));
    await waitFor(() => expect(commandMock("voiceCloneTwinSetAuto")).toHaveBeenCalledWith(false));
  });

  it("各提示码都有文案；快照事件到达即刷新", async () => {
    const notices: TwinNotice[] = [
      { kind: "late" },
      { kind: "locked" },
      { kind: "network_lost" },
      { kind: "lease_lost" },
      { kind: "watermark_failed" },
      { kind: "taken_over" },
      { kind: "session_ended" },
      { kind: "speak", notice: "busy" },
    ];
    reply(snapshot());
    renderPanel();
    await screen.findByText(t("workspace:voiceClone.twin.current.label"));
    for (const notice of notices) {
      emitEvent("voiceCloneTwin", snapshot({ session: session({ notice }) }));
      const key = notice.kind === "speak" ? `voiceClone.speak.notice.${notice.notice}` : `voiceClone.twin.notice.${notice.kind}`;
      expect(await screen.findByText(t(`workspace:${key}`))).toBeTruthy();
    }
  });

  it("浮窗显示与收起、结束本场各走自己的命令", async () => {
    reply(snapshot({ panel: false }));
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.twin.action.show_panel") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinPanel")).toHaveBeenCalledWith(true));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.end") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinEnd")).toHaveBeenCalled());
  });

  it("没有当前稿时当前稿是空白输入框：自己打一句就能说，没有可舍弃的、也不能存为常用句", async () => {
    reply(snapshot());
    renderPanel();
    const box = (await screen.findByRole("textbox", { name: t("workspace:voiceClone.twin.current.label") })) as HTMLTextAreaElement;
    expect(box.value).toBe("");
    expect(box.placeholder).toBe(t("workspace:voiceClone.twin.current.placeholder"));
    expect(action("say").disabled).toBe(true);
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.twin.action.discard") })).toBeNull();
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.twin.action.save_phrase") })).toBeNull();
    fireEvent.change(box, { target: { value: "One moment, please." } });
    expect(action("say").disabled).toBe(false);
    fireEvent.click(action("say"));
    await waitFor(() => expect(commandMock("voiceCloneTwinSpeak")).toHaveBeenCalled());
    expect(commandMock("voiceCloneTwinEdit")).toHaveBeenLastCalledWith("One moment, please.");
  });

  it("稿件正文、来源与送稿方按纯文本显示", async () => {
    reply(
      snapshot({
        session: session({
          current: draft("d1", { text: "<b>bold</b>", sender: "<i>Bot</i>", state: "editing" }),
          slot_free: false,
          drafts: [draft("d2", { text: "<script>x</script>", sources: [{ label: "<u>Doc</u>", date: "2026-12-03" }] })],
        }),
      }),
    );
    const view = renderPanel();
    expect(((await screen.findByRole("textbox", { name: t("workspace:voiceClone.twin.current.label") })) as HTMLTextAreaElement).value).toBe(
      "<b>bold</b>",
    );
    expect(screen.getByText(t("workspace:voiceClone.twin.draft.from", { sender: "<i>Bot</i>" }), { exact: false })).toBeTruthy();
    expect(screen.getByText("<script>x</script>")).toBeTruthy();
    expect(view.container.textContent).toContain("<u>Doc</u>");
    expect(view.container.querySelector("b, i, u, script")).toBeNull();
  });

  it("有当前稿时可以存为常用句", async () => {
    phrasesReply([]);
    reply(snapshot({ session: session({ current: draft("d1", { state: "editing" }), slot_free: false }) }));
    renderPanel();
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.twin.action.save_phrase") }));
    await waitFor(() => expect(commandMock("voiceClonePhrasesAdd")).toHaveBeenCalledWith("Line d1."));
  });

  it("常用句：当前槽空着时可填入，增删改移各走命令；有当前稿时不能填入并说明", async () => {
    const list: Phrase[] = [
      { id: "p1", text: "Sorry, could you repeat that?" },
      { id: "p2", text: "Let me check and get back to you." },
    ];
    phrasesReply(list);
    reply(snapshot());
    renderPanel();
    const fills = await screen.findAllByRole("button", { name: t("workspace:voiceClone.phrases.fill") });
    fireEvent.click(fills[1]!);
    await waitFor(() => expect(commandMock("voiceClonePhrasesFill")).toHaveBeenCalledWith("p2"));
    expect(commandMock("voiceCloneTwinSpeak")).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.phrases.move_down", { text: list[0]!.text }) }));
    await waitFor(() => expect(commandMock("voiceClonePhrasesMove")).toHaveBeenCalledWith("p1", 1));
    expect(
      (screen.getByRole("button", { name: t("workspace:voiceClone.phrases.move_up", { text: list[0]!.text }) }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);

    fireEvent.click(screen.getAllByRole("button", { name: t("workspace:voiceClone.phrases.edit") })[0]!);
    const editBox = screen.getByRole("textbox", { name: t("workspace:voiceClone.phrases.edit_label") });
    fireEvent.change(editBox, { target: { value: "Sorry, say again?" } });
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.phrases.save") }));
    await waitFor(() => expect(commandMock("voiceClonePhrasesUpdate")).toHaveBeenCalledWith("p1", "Sorry, say again?"));

    fireEvent.change(screen.getByRole("textbox", { name: t("workspace:voiceClone.phrases.add_label") }), {
      target: { value: "Thanks, everyone." },
    });
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.phrases.add") }));
    await waitFor(() => expect(commandMock("voiceClonePhrasesAdd")).toHaveBeenCalledWith("Thanks, everyone."));

    fireEvent.click(screen.getAllByRole("button", { name: t("workspace:voiceClone.phrases.delete") })[1]!);
    expect(await screen.findByText(t("workspace:voiceClone.phrases.delete_title"))).toBeTruthy();
    expect(commandMock("voiceClonePhrasesRemove")).not.toHaveBeenCalled();
    const confirms = screen.getAllByRole("button", { name: t("workspace:voiceClone.phrases.delete") });
    fireEvent.click(confirms[confirms.length - 1]!);
    await waitFor(() => expect(commandMock("voiceClonePhrasesRemove")).toHaveBeenCalledWith("p2"));
    cleanup();

    phrasesReply(list);
    reply(snapshot({ session: session({ current: draft("d1", { state: "editing" }), slot_free: false }) }));
    renderPanel();
    const locked = await screen.findAllByRole("button", { name: t("workspace:voiceClone.phrases.fill") });
    expect(locked.every((b) => (b as HTMLButtonElement).disabled)).toBe(true);
    expect(screen.getByText(t("workspace:voiceClone.phrases.fill_when_free"))).toBeTruthy();
  });

  it("常用句存不下时写明原因", async () => {
    phrasesReply([]);
    setCommandReply("voiceClonePhrasesAdd", { status: "error", error: "too_many" });
    reply(snapshot());
    renderPanel();
    fireEvent.change(await screen.findByRole("textbox", { name: t("workspace:voiceClone.phrases.add_label") }), {
      target: { value: "One more." },
    });
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.phrases.add") }));
    expect(await screen.findByText(t("workspace:voiceClone.phrases.error"))).toBeTruthy();
  });

  it("第一次开场的披露提示：「填入当前稿」只填入不出声，「跳过」也记下", async () => {
    reply(snapshot({ disclosure_tip: "I'm using a synthesized voice today." }));
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.twin.disclosure.body"))).toBeTruthy();
    expect(screen.getByText("I'm using a synthesized voice today.", { exact: false })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.disclosure.use") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinDisclosure")).toHaveBeenCalledWith(true));
    expect(commandMock("voiceCloneTwinSpeak")).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.disclosure.skip") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinDisclosure")).toHaveBeenLastCalledWith(false));
  });

  it("「连接你的助手」：开页通知 Rust 刷新，离开即停；各客户端的接法走各自的命令，助手名按纯文本显示", async () => {
    reply(snapshot({ phase: "idle", session: session({ active: false, voice: null, lane: null }), connect: CARD }));
    const routes = recordRoutes();
    const view = renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.connect.title"))).toBeTruthy();
    await waitFor(() => expect(commandMock("voiceCloneTwinConnectWatch")).toHaveBeenCalledWith(true));
    expect(screen.getByText("https://api.example/mcp/twin")).toBeTruthy();
    expect(screen.getByText("claude mcp add lunarca")).toBeTruthy();
    expect(screen.getByText("<i>Desk bot</i>")).toBeTruthy();
    expect(view.container.querySelector("i")).toBeNull();
    expect(screen.getByText(t("workspace:voiceClone.connect.status.connected"))).toBeTruthy();
    expect(view.container.textContent).toContain(t("workspace:voiceClone.connect.origin.key", { prefix: "lk_ab12" }));

    const cursor = t("workspace:voiceClone.connect.client.cursor");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.connect.install", { client: cursor }) }));
    await waitFor(() => expect(commandMock("voiceCloneOpenInstallLink")).toHaveBeenCalledWith("cursor"));
    const vscode = t("workspace:voiceClone.connect.client.vscode");
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.connect.install", { client: vscode }) }));
    await waitFor(() => expect(commandMock("voiceCloneOpenInstallLink")).toHaveBeenLastCalledWith("vscode"));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.connect.steps") }));
    await waitFor(() => expect(commandMock("openExternalUrl")).toHaveBeenCalledWith("https://lunarca.app/connect.html#chatgpt"));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.connect.developer_guide") }));
    await waitFor(() => expect(commandMock("openExternalUrl")).toHaveBeenLastCalledWith("https://lunarca.app/connect.html#custom"));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.connect.manage") }));
    expect(routes.list).toEqual(["settings://account"]);
    routes.stop();
    view.unmount();
    expect(commandMock("voiceCloneTwinConnectWatch")).toHaveBeenLastCalledWith(false);
  });

  it("本场中只显示连上了几个助手", async () => {
    reply(snapshot({ connect: CARD }));
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.connect.summary", { count: 1 }))).toBeTruthy();
    expect(screen.queryByText(t("workspace:voiceClone.connect.title"))).toBeNull();
  });

  it("重新录制在途时说明新声音可用前照常用旧声音", async () => {
    reply(snapshot());
    render(
      withI18n(
        <ConfirmHost>
          <TwinPanel replacing />
        </ConfirmHost>,
      ),
    );
    expect(await screen.findByText(t("workspace:voiceClone.twin.replacing"))).toBeTruthy();
  });
});

describe("会议分身浮窗", () => {
  it("只放送出控制：当前稿、说出、停止、新稿计数与输出设备；没有重播", async () => {
    reply(
      snapshot({
        output_device: "uid-1",
        session: session({ current: draft("d1", { state: "speaking" }), drafts: [draft("d2"), draft("d3")] }),
      }),
    );
    render(withI18n(<TwinFloat />));
    expect(await screen.findByDisplayValue("Line d1.")).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.twin.drafts.count", { count: 2 }))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.twin.float.output", { device: "Headphones" }))).toBeTruthy();
    // 正在说：不能改、不能再说，「停止」在。
    expect(action("say").disabled).toBe(true);
    fireEvent.click(action("stop"));
    await waitFor(() => expect(commandMock("voiceCloneTwinStop")).toHaveBeenCalled());
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.history.play") })).toBeNull();
  });

  it("没有当前稿时「取下一条」选最早的那条；收起走浮窗命令", async () => {
    reply(snapshot({ session: session({ drafts: [draft("d2")] }) }));
    render(withI18n(<TwinFloat />));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.twin.action.next") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinSelect")).toHaveBeenCalledWith(null));
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.twin.action.hide_panel") }));
    await waitFor(() => expect(commandMock("voiceCloneTwinPanel")).toHaveBeenCalledWith(false));
  });

  it("常用句：点开列表、点一条即填入；有当前稿时按钮不可用", async () => {
    phrasesReply([{ id: "p1", text: "Sorry, could you repeat that?" }]);
    reply(snapshot());
    render(withI18n(<TwinFloat />));
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.phrases.title") }));
    fireEvent.click(await screen.findByRole("button", { name: "Sorry, could you repeat that?" }));
    await waitFor(() => expect(commandMock("voiceClonePhrasesFill")).toHaveBeenCalledWith("p1"));
    expect(screen.queryByRole("list", { name: t("workspace:voiceClone.phrases.title") })).toBeNull();
    cleanup();

    reply(snapshot({ session: session({ current: draft("d1", { state: "editing" }), slot_free: false }) }));
    render(withI18n(<TwinFloat />));
    expect(
      ((await screen.findByRole("button", { name: t("workspace:voiceClone.phrases.title") })) as HTMLButtonElement).disabled,
    ).toBe(true);
  });
});
