// @vitest-environment happy-dom
/** 缺 AI 时的对话（PRD-19-039）：先说去哪补、字留着、不发出去；补齐后自己发，失败的那条能原样重来。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    onmessage: (event: unknown) => void = () => {};
  },
}));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { ChatPanel } from "./ChatPanel";

const SIGN_IN = t("common:failure.action.sign_in");
const DOWNLOAD = t("common:failure.action.download_model");

async function compute(missing: string[]) {
  setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing }) });
  await act(() => refreshComputeStatus());
}

const buttons = (name: string) => screen.queryAllByRole("button", { name });
const send = () => screen.getByRole<HTMLButtonElement>("button", { name: t("chat:action.send") });

async function open() {
  render(withI18n(<ContextMenuHost><ConfirmHost><PromptHost><ChatPanel /></PromptHost></ConfirmHost></ContextMenuHost>));
  const input = await screen.findByRole<HTMLTextAreaElement>("textbox");
  fireEvent.change(input, { target: { value: "帮我列个提纲" } });
  return input;
}

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listChatPresets", []);
  setCommandReply("listModels", { status: "ok", data: [] });
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("chatAttach", { status: "error", error: "" });
  setCommandReply("chatHistoryList", { status: "error", error: "" });
  setCommandReply("chatPrefillTake", { status: "ok", data: null });
});
afterEach(cleanup);

it("缺 AI 时发不出去、字还在；补齐后去处消失，由人自己按发送", async () => {
  await compute(["chat"]);
  const input = await open();
  expect(buttons(SIGN_IN)).toHaveLength(1);
  expect(buttons(DOWNLOAD)).toHaveLength(1);
  expect(send().disabled).toBe(true);
  fireEvent.keyDown(input, { key: "Enter" });
  fireEvent.submit(input.closest("form")!);
  expect(input.value).toBe("帮我列个提纲");
  expect(commandMock("chatSend")).not.toHaveBeenCalled();

  await compute([]);
  expect(buttons(SIGN_IN)).toHaveLength(0);
  expect(buttons(DOWNLOAD)).toHaveLength(0);
  expect(input.value).toBe("帮我列个提纲");
  expect(commandMock("chatSend")).not.toHaveBeenCalled();
  fireEvent.click(send());
  await waitFor(() => expect(commandMock("chatSend")).toHaveBeenCalledTimes(1));
  expect(commandMock("chatSend").mock.calls[0]![1]).toBe("帮我列个提纲");
});

it("因缺 AI 没成的那条：还缺时只有输入框上方那一处去处，补齐后给「重新生成」", async () => {
  await compute([]);
  setCommandReply("chatSend", (_scope: unknown, _text: unknown, channel: { onmessage: (event: unknown) => void }) => {
    channel.onmessage({ kind: "failed", data: { code: "MODEL_MISSING", retriable: false, retry_after_secs: null } });
    return { status: "ok", data: null };
  });
  await open();
  fireEvent.click(send());
  await screen.findByRole("alert");

  await compute(["chat"]);
  expect(buttons(SIGN_IN)).toHaveLength(1);
  expect(buttons(DOWNLOAD)).toHaveLength(1);
  expect(buttons(t("chat:action.regenerate"))).toHaveLength(0);

  await compute([]);
  fireEvent.click(screen.getByRole("button", { name: t("chat:action.regenerate") }));
  await waitFor(() => expect(commandMock("chatRegenerate")).toHaveBeenCalledTimes(1));
  expect(commandMock("chatSend")).toHaveBeenCalledTimes(1);
});
