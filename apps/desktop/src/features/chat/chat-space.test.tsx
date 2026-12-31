// @vitest-environment happy-dom
/** 对话在哪个空间里找（PRD-06-066）：看得见、当场能换；没找到时一键改到整个库重答。 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    onmessage: (event: unknown) => void = () => {};
  },
}));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { RetrievalInfoDto, RetrievalSourceDto } from "../../ipc/bindings";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ChatPanel } from "./ChatPanel";
import { ChatSources, citationTextRenderer } from "./ChatSources";

const ALL = t("chat:space.all");
const SEARCH_ALL = t("chat:space.searchAll");

function snapshot(extra: Record<string, unknown> = {}) {
  setCommandReply("chatAttach", {
    status: "ok",
    data: {
      scope: "panel",
      messages: [],
      busy: false,
      temporary: false,
      preset_id: null,
      note_path: null,
      grounding: true,
      space: null,
      ...extra,
    },
  });
}

function spaces(list: string[], current: string | null = null) {
  setCommandReply("vaultSpaces", { status: "ok", data: { spaces: list, strict: [], current } });
}

function mount() {
  render(withI18n(<ContextMenuHost><ConfirmHost><PromptHost><ChatPanel /></PromptHost></ConfirmHost></ContextMenuHost>));
}

const RETRIEVAL: RetrievalInfoDto = {
  scanned: 4,
  sources: [],
  include_chat: false,
  exclude_drafts: false,
  excluded: [],
  truncated: false,
  semantic: "ready",
  failed: false,
  withheld_local_only: false,
  space: "工作",
  strict: false,
  outside: false,
  entire_library: false,
};

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listChatPresets", []);
  setCommandReply("listModels", { status: "ok", data: [] });
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("computeStatus", { status: "error", error: "" });
  setCommandReply("chatHistoryList", { status: "error", error: "" });
  setCommandReply("chatPrefillTake", { status: "ok", data: null });
});
afterEach(cleanup);

describe("输入区的范围", () => {
  it("没分空间的库、或没开知识库时不出现", async () => {
    snapshot();
    spaces([]);
    mount();
    await waitFor(() => expect(commandMock("vaultSpaces")).toHaveBeenCalled());
    await act(async () => {});
    expect(screen.queryByRole("button", { name: ALL })).toBeNull();
    cleanup();

    snapshot({ grounding: false, space: "工作" });
    spaces(["工作"]);
    mount();
    await act(async () => {});
    expect(screen.queryByRole("button", { name: "工作" })).toBeNull();
  });

  it("写着这段对话在哪里找，点开能换到另一个空间或整个库", async () => {
    snapshot({ space: "工作" });
    spaces(["个人", "工作"], "工作");
    setCommandReply("chatSetSpace", { status: "ok", data: null });
    mount();
    fireEvent.click(await screen.findByRole("button", { name: "工作" }));
    expect(
      screen.getAllByRole("menuitemcheckbox").map((item) => [item.textContent, item.getAttribute("aria-checked")]),
    ).toEqual([
      ["个人", "false"],
      ["工作", "true"],
      [ALL, "false"],
      [t("chat:strict.label"), "false"],
    ]);
    fireEvent.click(screen.getByRole("menuitemcheckbox", { name: ALL }));
    expect(await screen.findByRole("button", { name: ALL })).toBeTruthy();
    expect(commandMock("chatSetSpace")).toHaveBeenCalledWith("panel", null);
  });

  it("回答途中不能换", async () => {
    snapshot({ space: "工作", busy: true });
    spaces(["工作"]);
    mount();
    expect((await screen.findByRole<HTMLButtonElement>("button", { name: "工作" })).disabled).toBe(true);
  });

  it("当前空间变了只重取范围，正在看的消息不动", async () => {
    snapshot({ messages: [{ role: "user", content: "原来的问题", sources: [], answer_meta: null }] });
    spaces(["工作"]);
    mount();
    await screen.findByRole("button", { name: ALL });
    snapshot({ space: "工作" });
    spaces(["工作"], "工作");
    act(() => emitEvent("vaultChanged", { rel_path: ".luna/spaces.json", deleted: false }));
    expect(await screen.findByRole("button", { name: "工作" }, { timeout: 2000 })).toBeTruthy();
    expect(screen.getByText("原来的问题")).toBeTruthy();
  });
});

it("在这个空间里没找到：最后一条回答上给「在整个库里找」，只把这一问改在整个库里重答", async () => {
  snapshot({ space: "工作" });
  spaces(["工作"], "工作");
  type Turn = { onmessage: (event: unknown) => void };
  const turn = (_scope: unknown, ...rest: unknown[]) => {
    const channel = rest[rest.length - 1] as Turn;
    queueMicrotask(() => {
      channel.onmessage({ kind: "retrieval", data: RETRIEVAL });
      channel.onmessage({ kind: "done", data: { text: "没有依据的回答", sources: [], answer_meta: null } });
    });
    return { status: "ok", data: null };
  };
  setCommandReply("chatSend", turn);
  setCommandReply("chatRegenerate", turn);
  setCommandReply("chatSetRetrievalOverrides", { status: "ok", data: null });
  mount();
  await screen.findByRole("button", { name: "工作" });
  const ask = async (question: string) => {
    fireEvent.change(screen.getByRole("textbox"), { target: { value: question } });
    fireEvent.click(await screen.findByRole("button", { name: t("chat:action.send") }));
    await screen.findByRole("button", { name: SEARCH_ALL });
  };
  await ask("押金多少");
  await ask("租期多长");
  await waitFor(() => expect(screen.getAllByText("没有依据的回答")).toHaveLength(2));
  // 重答的永远是最后一条，所以旧回答上没有这颗按钮（getByRole 遇到两颗会报错）。
  fireEvent.click(screen.getByRole("button", { name: SEARCH_ALL }));
  await waitFor(() => expect(commandMock("chatRegenerate")).toHaveBeenCalledTimes(1));
  expect(commandMock("chatSetRetrievalOverrides")).toHaveBeenLastCalledWith("panel", false, false, [], [], true, []);
  expect(commandMock("chatSetSpace"), "这段对话仍在原来的空间").not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "工作" })).toBeTruthy();
});

describe("回答上方与出处", () => {
  const source: RetrievalSourceDto = {
    index: 1,
    path: "工作/合同.md",
    title: "合同",
    note_type: "document",
    source_material: false,
    draft: false,
    snippet: "押金两个月",
    page: 3,
    anchor: { heading_path: [], quote: "", prefix: "", suffix: "", line_hint: 1, source_hash: "" },
  };

  function sources(retrieval: RetrievalInfoDto, cited: RetrievalSourceDto[] = [], onReask = vi.fn(), busy = false) {
    render(
      withI18n(
        <ChatSources
          retrieval={retrieval}
          cited={cited}
          onReask={onReask}
          canSearchAll
          onOpen={vi.fn()}
          busy={busy}
        />,
      ),
    );
  }

  it("检索到几篇、一篇都没引用也算没找到：答完了就给「在整个库里找」", () => {
    const onReask = vi.fn();
    sources({ ...RETRIEVAL, sources: [source], excluded: ["工作/旧.md"] }, [], onReask, true);
    // 还在写：引用要答完才有，这时说没找到太早。
    expect(screen.queryByRole("button", { name: SEARCH_ALL })).toBeNull();
    cleanup();
    sources({ ...RETRIEVAL, sources: [source], excluded: ["工作/旧.md"] }, [], onReask);
    fireEvent.click(screen.getByRole("button", { name: SEARCH_ALL }));
    expect(onReask, "已经剔除的照样不要").toHaveBeenCalledWith(
      expect.objectContaining({ entireLibrary: true, excluded: ["工作/旧.md"] }),
    );
  });

  it("以空间名开头；有引用、或本来就是整个库时不给「在整个库里找」", () => {
    sources({ ...RETRIEVAL, sources: [source] }, [source], vi.fn());
    expect(screen.getByRole("button", { expanded: false }).textContent).toMatch(/^工作/u);
    expect(screen.queryByRole("button", { name: SEARCH_ALL })).toBeNull();
    cleanup();
    sources({ ...RETRIEVAL, space: null }, [], vi.fn());
    expect(screen.queryByRole("button", { name: SEARCH_ALL })).toBeNull();
  });

  it("在整个库里找到之后再剔除一篇重答，仍在整个库里找", () => {
    const onReask = vi.fn();
    sources({ ...RETRIEVAL, space: null, entire_library: true, sources: [source] }, [source], onReask);
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    fireEvent.click(screen.getByRole("button", { name: t("chat:sources.dropOne", { title: "合同" }) }));
    expect(onReask).toHaveBeenCalledWith(expect.objectContaining({ entireLibrary: true, excluded: ["工作/合同.md"] }));
  });

  it("只在一个空间里找时不给「把对话记录也算作依据」", () => {
    const option = t("chat:sources.includeChat");
    sources(RETRIEVAL);
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(screen.queryByLabelText(option)).toBeNull();
    cleanup();
    sources({ ...RETRIEVAL, space: null });
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(screen.getByLabelText(option)).toBeTruthy();
  });

  it("出自 PDF 的出处写明第几页，正文角标的读法也带上", () => {
    const page = t("chat:sources.page", { page: 3 });
    sources({ ...RETRIEVAL, sources: [source] }, [source]);
    expect(screen.getByRole("button", { name: new RegExp(`合同.*${page}`, "u") }).textContent).toContain(page);
    cleanup();
    render(<>{citationTextRenderer([source], vi.fn(), (key, params) => t(`chat:${key}`, params))("两个月 [1]", 0)}</>);
    expect(screen.getByRole("button").getAttribute("aria-label")).toContain(page);
  });
});
