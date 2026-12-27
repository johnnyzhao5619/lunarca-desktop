// @vitest-environment happy-dom
/**
 * 笔记 AI 的入口（PRD-21-060 / 062）：没订阅的账户看得到入口与「订阅」标，打开只说明需要什么方案、不发请求；
 * 标了只在本机处理的笔记没有 AI 入口。
 */

import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import { mountNoteEditor } from "../../app/mount-note-editor";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const mount = (text: string, entitled: boolean) => mountNoteEditor(text, { reply: { ai_entitled: () => entitled } }).call;

it("没订阅：入口带「订阅」标，打开只给说明，不发 AI 请求", async () => {
  const call = mount("正文一段", false);
  const open = await screen.findByTestId("ai-open");
  await waitFor(() => expect(open.textContent).toContain(i18n.t("web:ai.badge")));
  fireEvent.click(open);
  expect((await screen.findByTestId("ai-subscription")).textContent).toContain(i18n.t("web:ai.subscription.title"));
  expect(call.mock.calls.some(([cmd]) => cmd === "ai_run")).toBe(false);
});

it("换好方案回来点「重新检查」：面板当场换成动作清单，入口的「订阅」标也收走", async () => {
  let entitled = false;
  mountNoteEditor("正文一段", { reply: { ai_entitled: () => entitled } });
  const open = await screen.findByTestId("ai-open");
  await waitFor(() => expect(open.textContent).toContain(i18n.t("web:ai.badge")));
  fireEvent.click(open);
  const plan = await screen.findByTestId("ai-subscription");
  entitled = true;
  fireEvent.click(within(plan).getByRole("button", { name: i18n.t("web:plan.recheck") }));
  await screen.findByText(i18n.t("editor-core:floating.action.continue"));
  expect(screen.queryByTestId("ai-subscription")).toBeNull();
  expect(open.textContent).not.toContain(i18n.t("web:ai.badge"));
});

it("订阅了：入口不带标，打开是动作清单", async () => {
  const call = mount("正文一段", true);
  const open = await screen.findByTestId("ai-open");
  await waitFor(() => expect(call.mock.calls.some(([cmd]) => cmd === "ai_entitled")).toBe(true));
  expect(open.textContent).not.toContain(i18n.t("web:ai.badge"));
  fireEvent.click(open);
  await screen.findByTestId("ai-panel");
  expect(screen.queryByTestId("ai-subscription")).toBeNull();
  expect(screen.getByText(i18n.t("editor-core:floating.action.continue"))).toBeTruthy();
});

it("标了只在本机处理：没有 AI 入口", async () => {
  const call = mount("---\nluna:\n  compute: local\n---\n正文", true);
  await waitFor(() => expect(call.mock.calls.some(([cmd]) => cmd === "note_local_only")).toBe(true));
  await screen.findByRole("toolbar");
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(screen.queryByTestId("ai-open")).toBeNull();
});
