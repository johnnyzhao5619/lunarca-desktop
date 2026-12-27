// @vitest-environment happy-dom
/** 带进快捷对话的内容（PRD-03-008、PRD-24-022）：问题只填进输入框由用户发，写了一半的字不丢。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: ((event: unknown) => void) | null = null;
  },
}));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { ChatPanel } from "./ChatPanel";

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listChatPresets", []);
  setCommandReply("listModels", { status: "ok", data: [] });
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("computeStatus", { status: "error", error: "" });
  setCommandReply("chatAttach", { status: "error", error: "" });
  setCommandReply("chatHistoryList", { status: "error", error: "" });
});
afterEach(cleanup);

it("问题接在草稿后面，备注作带入内容，都等用户自己发", async () => {
  setCommandReply("chatPrefillTake", { status: "ok", data: null });
  render(withI18n(<ContextMenuHost><ConfirmHost><PromptHost><ChatPanel /></PromptHost></ConfirmHost></ContextMenuHost>));
  const input = await screen.findByRole<HTMLTextAreaElement>("textbox");
  fireEvent.change(input, { target: { value: "写了一半" } });
  setCommandReply("chatPrefillTake", {
    status: "ok",
    data: { context: "带上报价单", question: "「周会」要开会了。", mention: null },
  });
  act(() => emitEvent("chatPrefill", { scope: "panel" }));
  await waitFor(() => expect(input.value).toBe("写了一半\n「周会」要开会了。"));
  // 在日历里又点了一次：同一句不填第二遍。
  act(() => emitEvent("chatPrefill", { scope: "panel" }));
  await waitFor(() => expect(commandMock("chatPrefillTake")).toHaveBeenCalledTimes(3));
  expect(input.value).toBe("写了一半\n「周会」要开会了。");
  expect(screen.getByText("带上报价单")).toBeTruthy();
  expect(commandMock("chatSend")).not.toHaveBeenCalled();
});

it("就这篇提问：带进来的是范围芯片；没发出就换了一篇，只问后一篇", async () => {
  const ask = (value: string) =>
    setCommandReply("chatPrefillTake", {
      status: "ok",
      data: { context: null, question: null, mention: { kind: "note", value } },
    });
  ask("项目/周报.md");
  render(withI18n(<ContextMenuHost><ConfirmHost><PromptHost><ChatPanel /></PromptHost></ConfirmHost></ContextMenuHost>));
  const input = await screen.findByRole<HTMLTextAreaElement>("textbox");
  await screen.findByText("项目/周报.md");
  ask("项目/计划.md");
  act(() => emitEvent("chatPrefill", { scope: "panel" }));
  await screen.findByText("项目/计划.md");
  expect(screen.queryByText("项目/周报.md")).toBeNull();
  expect(input.value).toBe("");
  fireEvent.change(input, { target: { value: "讲了什么" } });
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(commandMock("chatSetRetrievalOverrides")).toHaveBeenCalled());
  expect(commandMock("chatSetRetrievalOverrides").mock.calls[0]).toContainEqual([{ kind: "note", value: "项目/计划.md" }]);
});
