// @vitest-environment happy-dom
/** 撤销提示（PRD-06-009 / PRD-06-030 ③）：做完才说、凭据原样交回、说清结果，过一会儿自己走。 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { RelocationReceiptDto } from "../../ipc/bindings";
import { RELOCATED_EVENT } from "../../lib/app-events";
import { i18n } from "../../i18n/i18n";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { registerEditorSave } from "../../lib/editor-save-guard";
import { announceRelocation, deleteNotes } from "./undo-receipt";
import { UNDO_RECEIPT_WINDOW_MS, UndoReceiptHost } from "./UndoReceiptHost";

const MOVED: RelocationReceiptDto = {
  links: 3,
  notes: 2,
  undo: [{ from: "a.md", to: "b.md", attachments: [], notes: [{ path: "引用.md", before_hash: "h0", after_hash: "h1" }] }],
};
const UNDO = { trash_ids: ["1"], research_links: [] };
const undoButton = () => screen.queryByRole("button", { name: t("workspace:undo.action") });

beforeEach(() => {
  resetBindingsDouble();
  // 摘要取自应用的 i18n 单例（派发方不是组件），语言跟着测试环境走，这里钉成与断言同一种。
  void i18n.changeLanguage("zh-CN");
  render(withI18n(<UndoReceiptHost />));
});
afterEach(() => {
  vi.useRealTimers();
  cleanup();
});

describe("撤销提示", () => {
  it("删除先落盘再删；说清删了什么，撤销把凭据原样交回", async () => {
    const order: string[] = [];
    const unregister = registerEditorSave(async () => {
      order.push("save");
      return false; // 存不成也照样删
    });
    setCommandReply("vaultDelete", { status: "ok", data: { deleted: ["笔记/周报.md"], failed: [], undo: UNDO } });
    setCommandReply("vaultUndoDelete", { status: "ok", data: ["笔记/周报.md"] });
    let deleted: readonly string[] = [];
    await act(async () => {
      deleted = await deleteNotes(["笔记/周报.md"], vi.fn());
    });
    unregister();
    expect(order).toEqual(["save"]);
    expect(deleted).toEqual(["笔记/周报.md"]);
    expect(screen.getByText(t("workspace:undo.deletedOne", { name: "周报" }))).toBeTruthy();
    await act(async () => void fireEvent.click(undoButton()!));
    expect(commandMock("vaultUndoDelete")).toHaveBeenCalledWith(UNDO);
    expect(screen.getByText(t("workspace:undo.restored"))).toBeTruthy();
    expect(undoButton()).toBeNull();
  });

  it("移动：说出改了几处；撤销后标签页跟回去，被拒则说出原因", async () => {
    const moved = vi.fn();
    const onRelocated = (event: Event) => moved((event as CustomEvent).detail);
    window.addEventListener(RELOCATED_EVENT, onRelocated);
    setCommandReply("vaultUndoRelocation", {
      status: "ok",
      data: { moved_back: [{ from: "b.md", to: "a.md" }], restored: [] },
    });
    act(() => announceRelocation(MOVED));
    expect(screen.getByText(t("workspace:undo.relocated", { count: 3, notes: 2 }))).toBeTruthy();
    await act(async () => void fireEvent.click(undoButton()!));
    expect(moved).toHaveBeenCalledWith([{ from: "b.md", to: "a.md" }]);

    setCommandReply("vaultUndoRelocation", { status: "error", error: "VAULT_RELOCATION_STALE: 引用.md" });
    act(() => announceRelocation(MOVED));
    await act(async () => void fireEvent.click(undoButton()!));
    expect(moved).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status").textContent).not.toContain("VAULT_RELOCATION_STALE");
    window.removeEventListener(RELOCATED_EVENT, onRelocated);
  });

  it("指针点完撤销，结果那句照样过一会儿自己走（按钮被拿掉后浏览器不报指针离开）", async () => {
    vi.useFakeTimers();
    setCommandReply("vaultUndoRelocation", { status: "ok", data: { moved_back: [], restored: [] } });
    act(() => announceRelocation(MOVED));
    fireEvent.pointerEnter(undoButton()!.parentElement!);
    await act(async () => void fireEvent.click(undoButton()!));
    expect(screen.getByRole("status").textContent).not.toBe("");
    act(() => void vi.advanceTimersByTime(UNDO_RECEIPT_WINDOW_MS));
    expect(screen.getByRole("status").textContent).toBe("");
  });

  it("没有可撤销的凭据不出条；出了条过一会儿自己走，指针停在上面时不走", () => {
    vi.useFakeTimers();
    act(() => announceRelocation({ links: 0, notes: 0, undo: [] }));
    expect(undoButton()).toBeNull();
    act(() => announceRelocation(MOVED));
    fireEvent.pointerEnter(undoButton()!.parentElement!);
    act(() => void vi.advanceTimersByTime(UNDO_RECEIPT_WINDOW_MS * 2));
    expect(undoButton()).toBeTruthy();
    fireEvent.pointerLeave(undoButton()!.parentElement!);
    act(() => void vi.advanceTimersByTime(UNDO_RECEIPT_WINDOW_MS));
    expect(undoButton()).toBeNull();
  });
});
