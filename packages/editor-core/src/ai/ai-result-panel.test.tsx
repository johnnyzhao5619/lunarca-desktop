// @vitest-environment happy-dom
/**
 * 共享结果区（TDD-17 §5.8）一个宿主附加件都不给时照样完整：网页就是这么用的——落地、丢弃、重试、追问都在。
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { fakeEditorUi, recordingHost, t, withI18n } from "../test-fixture";
import { AiResultPanel, type AiResultPanelProps } from "./AiResultPanel";
import { INITIAL_RESULT, type FloatingMenuResult } from "./floating-menu-state";

afterEach(cleanup);

function panel(result: FloatingMenuResult, overrides: Partial<AiResultPanelProps> = {}) {
  const props: AiResultPanelProps = {
    scope: "selection",
    result,
    originalText: "原文",
    candidateIndex: 0,
    candidateCount: 1,
    onSelectCandidate: vi.fn(),
    markdown: recordingHost(),
    ui: fakeEditorUi,
    acceptShortcut: "⌘↵",
    onStop: vi.fn(),
    onRetry: vi.fn(),
    onReject: vi.fn(),
    onLand: vi.fn(),
    onFollowUp: vi.fn(),
    ...overrides,
  };
  render(withI18n(<AiResultPanel {...props} />));
  return props;
}

const DONE: FloatingMenuResult = {
  ...INITIAL_RESULT,
  status: "done",
  output: "新的一段",
  action: "optimize",
  meta: { suggested_landing: "insert_below", on_server: true, sent_chars: 2, context_chars: 0, chunks: 0 },
};

describe("共享结果区 · 不给任何宿主附加件", () => {
  it("建议的落地方式是主按钮；落地交出这一版文本，丢弃与重试都在", () => {
    const props = panel(DONE);
    const landings = screen.getAllByRole("button").filter((button) => button.className.includes("fake-button"));
    expect(landings[0]?.textContent).toBe(t("floating.action.insert_below"));
    expect(landings[0]?.className).toContain("fake-button--primary");
    fireEvent.click(screen.getByRole("button", { name: t("floating.action.replace") }));
    expect(props.onLand).toHaveBeenCalledWith("replace", "新的一段");
    fireEvent.click(screen.getByRole("button", { name: t("floating.action.retry") }));
    expect(props.onRetry).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: t("floating.action.reject") }));
    expect(props.onReject).toHaveBeenCalledTimes(1);
  });

  it("追问：回车把这条指令交出去并清空输入框", () => {
    const props = panel(DONE);
    const input = screen.getByRole("textbox", { name: t("floating.ask_label") });
    expect(input.className).toBe("fake-field luna-floating-menu__input");
    fireEvent.change(input, { target: { value: "再短一点" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(props.onFollowUp).toHaveBeenCalledWith("再短一点");
    expect((input as HTMLInputElement).value).toBe("");
  });

  it("追问框组字中按回车是在上屏，不交指令；组字中途失焦（没收到 compositionend）后回来，回车照常交出去", () => {
    const props = panel(DONE);
    const input = screen.getByRole("textbox", { name: t("floating.ask_label") });
    input.focus();
    fireEvent.change(input, { target: { value: "再短一点" } });
    fireEvent.compositionStart(input);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(props.onFollowUp).not.toHaveBeenCalled();
    input.blur();
    input.focus();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(props.onFollowUp).toHaveBeenCalledWith("再短一点");
  });

  it("宿主给了结果操作插槽时，落地行不再自带「重试」（重试在宿主的操作里）", () => {
    panel(DONE, { resultActions: (text) => <p data-testid="actions">{text}</p> });
    expect(screen.queryByRole("button", { name: t("floating.action.retry") })).toBeNull();
    expect(screen.getByTestId("actions").textContent).toBe("新的一段");
  });

  it("完成了却一个字都没有：不给落地，但重试与丢弃都在（面板不卡住）", () => {
    const props = panel({ ...DONE, output: "" });
    expect(screen.queryByRole("button", { name: t("floating.action.insert_below") })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("floating.action.retry") }));
    expect(props.onRetry).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: t("floating.action.reject") }));
    expect(props.onReject).toHaveBeenCalledTimes(1);
  });

  it("没成时宿主的去处插在「重试」前面；没给就只有重试与丢弃", () => {
    const failed: FloatingMenuResult = { ...DONE, status: "failed", output: "", message: "还没有可用的 AI。" };
    const labels = () => screen.getAllByRole("button").map((button) => button.textContent);
    const own = [t("floating.action.retry"), t("floating.action.reject")];
    const step = "去登录";
    panel(failed);
    expect(labels()).toEqual(own);
    cleanup();
    panel(failed, { failureActions: <button type="button">{step}</button> });
    expect(labels()).toEqual([step, ...own]);
    cleanup();
    panel(DONE, { failureActions: <button type="button">{step}</button> });
    expect(labels()).not.toContain(step);
  });

  it("逐条差异：没给「为什么」就不出那颗按钮", () => {
    panel({ ...DONE, action: "proofread", output: "原稿" });
    const change = document.querySelector(".luna-floating-menu__diff-change");
    expect(change).not.toBeNull();
    fireEvent.mouseEnter(change!);
    expect(document.querySelector(".luna-floating-menu__diff-explain")).not.toBeNull();
    expect(screen.queryByRole("button", { name: t("floating.diff.explain") })).toBeNull();
  });
});
