// @vitest-environment happy-dom
/** 「只照资料答」的空间（ADR-199）：看得见、不能放宽；答案下有英文；问回来的答案点了才存。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    onmessage: (event: unknown) => void = () => {};
  },
}));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { AnswerMetaDto, RetrievalInfoDto, RetrievalSourceDto } from "../../ipc/bindings";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ChatPanel } from "./ChatPanel";

const STRICT = t("chat:strict.label");
const ENGLISH = t("chat:strict.english");
const LEARN = t("chat:strict.learn");
const SOURCE: RetrievalSourceDto = {
  index: 1,
  path: "工作/门店.md",
  title: "门店",
  note_type: "document",
  source_material: false,
  draft: false,
  snippet: "九点开门",
  page: null,
  anchor: { heading_path: [], quote: "", prefix: "", suffix: "", line_hint: 1, source_hash: "" },
};
const RETRIEVAL: RetrievalInfoDto = {
  scanned: 4,
  sources: [SOURCE],
  include_chat: false,
  exclude_drafts: false,
  excluded: [],
  truncated: false,
  semantic: "ready",
  failed: false,
  withheld_local_only: false,
  space: "工作",
  strict: true,
  outside: false,
  entire_library: false,
};

function mount(messages: unknown[] = []) {
  setCommandReply("chatAttach", {
    status: "ok",
    data: {
      scope: "panel",
      messages,
      busy: false,
      temporary: false,
      preset_id: null,
      note_path: null,
      grounding: false,
      space: "工作",
    },
  });
  render(withI18n(<ContextMenuHost><ConfirmHost><PromptHost><ChatPanel /></PromptHost></ConfirmHost></ContextMenuHost>));
}

/** 问一句，收到 `text` 这份终局。 */
async function ask(question: string, text: string, meta: AnswerMetaDto, retrieval = RETRIEVAL) {
  setCommandReply("chatSend", (...args: unknown[]) => {
    const channel = args[args.length - 1] as { onmessage: (event: unknown) => void };
    queueMicrotask(() => {
      channel.onmessage({ kind: "retrieval", data: retrieval });
      channel.onmessage({ kind: "done", data: { text, sources: meta.sources, answer_meta: meta } });
    });
    return { status: "ok", data: null };
  });
  await screen.findByRole("button", { name: "工作" });
  fireEvent.change(screen.getByRole("textbox"), { target: { value: question } });
  fireEvent.click(await screen.findByRole("button", { name: t("chat:action.send") }));
  await screen.findByText(text);
}

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listChatPresets", []);
  setCommandReply("listModels", { status: "ok", data: [] });
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("computeStatus", { status: "error", error: "" });
  setCommandReply("chatHistoryList", { status: "error", error: "" });
  setCommandReply("chatPrefillTake", { status: "ok", data: null });
  setCommandReply("vaultSpaces", {
    status: "ok",
    data: { spaces: ["个人", "工作"], strict: ["工作"], current: "工作", ask_purpose: false },
  });
});
afterEach(cleanup);

it("知识库那一格写着「只照资料答」、关不掉；在范围菜单里开关", async () => {
  mount();
  expect((await screen.findByRole<HTMLButtonElement>("button", { name: STRICT })).disabled).toBe(true);
  fireEvent.click(screen.getByRole("button", { name: "工作" }));
  const toggle = screen.getByRole("menuitemcheckbox", { name: STRICT });
  expect(toggle.getAttribute("aria-checked")).toBe("true");
  setCommandReply("setStrictSpace", {
    status: "ok",
    data: { spaces: ["个人", "工作"], strict: [], current: "工作", ask_purpose: false },
  });
  fireEvent.click(toggle);
  await waitFor(() => expect(screen.queryByRole("button", { name: STRICT })).toBeNull());
  expect(commandMock("setStrictSpace")).toHaveBeenCalledWith("工作", false);
});

it("资料里没有：不给放宽，也不译；「问到了，记下来」带出原问题，点了才存", async () => {
  mount();
  await ask(
    "几点打烊？",
    "资料里没有写",
    { segments: [], sources: [], grounding_outcome: "not_found", strict: { missing: [], incomplete: false, trimmed: false, unsure: [] } },
    { ...RETRIEVAL, sources: [], outside: true },
  );
  expect(screen.queryByRole("button", { name: t("chat:space.searchAll") })).toBeNull();
  expect(screen.getByText(t("chat:strict.outside"))).toBeTruthy();
  expect(commandMock("chatAnswerInEnglish")).not.toHaveBeenCalled();

  fireEvent.click(screen.getByRole("button", { name: LEARN }));
  expect(screen.getByLabelText<HTMLTextAreaElement>(t("chat:strict.question")).value).toBe("几点打烊？");
  const save = screen.getByRole<HTMLButtonElement>("button", { name: t("chat:strict.save") });
  expect(save.disabled).toBe(true);
  fireEvent.change(screen.getByLabelText(t("chat:strict.answer")), { target: { value: "晚上十点" } });
  fireEvent.change(screen.getByLabelText(t("chat:strict.toldBy")), { target: { value: "店长" } });
  expect(commandMock("chatSaveLearned")).not.toHaveBeenCalled();

  // 没存成：填的内容留着。
  setCommandReply("chatSaveLearned", { status: "error", error: "" });
  fireEvent.click(save);
  await waitFor(() => expect(save.disabled).toBe(false));
  expect(screen.getByLabelText<HTMLTextAreaElement>(t("chat:strict.answer")).value).toBe("晚上十点");
  setCommandReply("chatSaveLearned", { status: "ok", data: { path: "工作/Notes/几点打烊？.md" } });
  fireEvent.click(save);
  await waitFor(() => expect(screen.queryByRole("form", { name: LEARN })).toBeNull());
  expect(commandMock("chatSaveLearned")).toHaveBeenLastCalledWith("panel", "几点打烊？", "晚上十点", "店长");
  // 存过了就不再给这个按钮，免得像没存、又存一遍。
  expect(screen.queryByRole("button", { name: LEARN })).toBeNull();
});

it("英文是答完才补上的：停在底部时跟着往下，往上翻着看时不动", async () => {
  let arrive: (reply: unknown) => void = () => {};
  const answer: AnswerMetaDto = {
    segments: [{ kind: "knowledge_evidence", markdown: "九点开门" }],
    sources: [SOURCE],
    grounding_outcome: "grounded_only",
    strict: { missing: [], incomplete: false, trimmed: false, unsure: [] },
  };
  const wait = () => setCommandReply("chatAnswerInEnglish", () => new Promise((resolve) => (arrive = resolve)));
  wait();
  mount();
  await ask("几点开门？", "九点开门", answer);
  const list = screen.getByText("九点开门").closest<HTMLElement>(".luna-chat__messages")!;
  let height = 500;
  Object.defineProperty(list, "scrollHeight", { configurable: true, get: () => height });
  Object.defineProperty(list, "clientHeight", { configurable: true, get: () => 200 });
  height = 580;
  arrive({ status: "ok", data: "Opens at nine." });
  await screen.findByText("Opens at nine.");
  expect(list.scrollTop).toBe(580);

  wait();
  await ask("那几点开门呢？", "还是九点开门", { ...answer, segments: [{ kind: "knowledge_evidence", markdown: "还是九点开门" }] });
  list.scrollTop = 0;
  fireEvent.scroll(list);
  height = 660;
  arrive({ status: "ok", data: "Still nine." });
  await screen.findByText("Still nine.");
  expect(list.scrollTop).toBe(0);
});

it("往上翻着看时再提问：页面回到最底，跟着新的回答走", async () => {
  const none: AnswerMetaDto = {
    segments: [],
    sources: [],
    grounding_outcome: "not_found",
    strict: { missing: [], incomplete: false, trimmed: false, unsure: [] },
  };
  mount();
  await ask("几点开门？", "九点开门", none);
  const list = screen.getByText("九点开门").closest<HTMLElement>(".luna-chat__messages")!;
  let height = 500;
  Object.defineProperty(list, "scrollHeight", { configurable: true, get: () => height });
  Object.defineProperty(list, "clientHeight", { configurable: true, get: () => 200 });
  list.scrollTop = 0;
  fireEvent.scroll(list);
  height = 700;
  await ask("几点打烊？", "晚上十点", none);
  expect(list.scrollTop).toBe(700);
});

it("有依据：自动附英文；去掉过的、对不上的数字标出来；没写的那部分能单独记", async () => {
  setCommandReply("chatAnswerInEnglish", { status: "ok", data: "The shop opens at nine." });
  mount();
  await ask("几点开门，几点打烊？", "九点开门", {
    segments: [{ kind: "knowledge_evidence", markdown: "九点开门" }],
    sources: [SOURCE],
    grounding_outcome: "grounded_only",
    strict: { missing: ["几点打烊"], incomplete: true, trimmed: true, unsure: ["9:30"] },
  });
  expect(await screen.findByText("The shop opens at nine.")).toBeTruthy();
  expect(commandMock("chatAnswerInEnglish")).toHaveBeenCalledWith("panel", 1);
  expect(screen.getByText(t("chat:strict.trimmed"))).toBeTruthy();
  expect(screen.getByText(t("chat:strict.unsure", { items: "9:30" }))).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: LEARN }));
  expect(screen.getByLabelText<HTMLTextAreaElement>(t("chat:strict.question")).value).toBe("几点打烊");
});

it("重新打开的对话：英文点了才译，译不成可重试；没有出处的那条仍能记下来", async () => {
  setCommandReply("chatAnswerInEnglish", { status: "error", error: "" });
  mount([
    { role: "user", content: "几点开门？", sources: [], answer_meta: null },
    {
      role: "assistant",
      content: "九点开门",
      sources: [SOURCE],
      answer_meta: {
        segments: [{ kind: "knowledge_evidence", markdown: "九点开门" }],
        sources: [SOURCE],
        grounding_outcome: "grounded_only",
        strict: null,
      },
    },
    { role: "user", content: "几点打烊？", sources: [], answer_meta: null },
    { role: "assistant", content: "资料里没有写", sources: [], answer_meta: null },
  ]);
  const english = await screen.findByRole("button", { name: ENGLISH });
  expect(commandMock("chatAnswerInEnglish")).not.toHaveBeenCalled();
  fireEvent.click(english);
  const retry = await screen.findByRole("button", { name: t("chat:strict.englishFailed") });
  setCommandReply("chatAnswerInEnglish", { status: "ok", data: "Opens at nine." });
  fireEvent.click(retry);
  expect(await screen.findByText("Opens at nine.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: LEARN }));
  expect(screen.getByLabelText<HTMLTextAreaElement>(t("chat:strict.question")).value).toBe("几点打烊？");
});

it.each([
  { kind: "failed", data: { code: "RESOURCE_EXHAUSTED", retriable: true, retry_after_secs: null } },
  { kind: "cancelled", data: "" },
])("前面有一轮没答出来（$kind）：英文、存为笔记认的仍是这一条", async (end) => {
  setCommandReply("chatAnswerInEnglish", { status: "ok", data: "Opens at nine." });
  setCommandReply("chatSaveMessageToNote", { status: "ok", data: { path: "工作/Notes/开门.md" } });
  mount();
  setCommandReply("chatSend", (...args: unknown[]) => {
    const channel = args[args.length - 1] as { onmessage: (event: unknown) => void };
    queueMicrotask(() => channel.onmessage(end));
    return { status: "ok", data: null };
  });
  await screen.findByRole("button", { name: "工作" });
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "在吗？" } });
  fireEvent.click(await screen.findByRole("button", { name: t("chat:action.send") }));
  await waitFor(() => expect(screen.queryByRole("button", { name: t("chat:action.stop") })).toBeNull());
  await ask("几点开门？", "九点开门", {
    segments: [{ kind: "knowledge_evidence", markdown: "九点开门" }],
    sources: [SOURCE],
    grounding_outcome: "grounded_only",
    strict: { missing: [], incomplete: false, trimmed: false, unsure: [] },
  });
  await screen.findByText("Opens at nine.");
  // 后台不留没答出来的那条：问、问、答。
  expect(commandMock("chatAnswerInEnglish")).toHaveBeenLastCalledWith("panel", 2);
  const answer = screen.getByText("九点开门").closest("article")!;
  fireEvent.click(within(answer).getByRole("button", { name: t("chat:action.more") }));
  fireEvent.click(screen.getByRole("menuitem", { name: t("chat:action.save_message") }));
  await waitFor(() => expect(commandMock("chatSaveMessageToNote")).toHaveBeenLastCalledWith("panel", 2));
});
