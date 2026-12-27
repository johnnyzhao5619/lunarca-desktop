// @vitest-environment happy-dom
// 活动栏换位的键盘等价（PRD-00 §7）：Option/Alt+↑↓ 与右键菜单；换完焦点留在那一格并播报位置。
import { createElement, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

import type { RailLayoutItemDto } from "../../ipc/bindings";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import type { WorkspaceSpace } from "./workspace-ia";
import { WorkspacePrimaryRail } from "./WorkspacePrimaryRail";

afterEach(cleanup);

const onReorder = vi.fn();

function Rail() {
  const [order, setOrder] = useState<readonly WorkspaceSpace[]>(["notes", "knowledge", "chat"]);
  const layout = order.map((space) => ({ space, visible: true, locked: space !== "chat" })) as RailLayoutItemDto[];
  return createElement(WorkspacePrimaryRail, {
    activeSpace: "notes",
    layout,
    forceVisible: new Set<WorkspaceSpace>(),
    onSelect: () => {},
    onSetVisible: () => {},
    onReorder: (expected, ordered) => {
      onReorder(expected, ordered);
      setOrder(ordered);
    },
  });
}

const cell = (space: string) => document.querySelector<HTMLElement>(`[data-space="${space}"]`)!;

describe("活动栏换位", () => {
  it("Alt+↑ 上移一格，焦点跟着走，并说出新位置；到头不再动", () => {
    render(withI18n(createElement(ContextMenuHost, null, createElement(Rail))));
    cell("knowledge").focus();
    fireEvent.keyDown(cell("knowledge"), { key: "ArrowUp", altKey: true });
    expect(onReorder).toHaveBeenLastCalledWith(["notes", "knowledge", "chat"], ["knowledge", "notes", "chat"]);
    expect(document.activeElement).toBe(cell("knowledge"));
    const label = t("workspace:nav.knowledge");
    expect(screen.getByRole("status").textContent).toBe(t("workspace:rail.moved", { label, position: 1, total: 3 }));
    fireEvent.keyDown(cell("knowledge"), { key: "ArrowUp", altKey: true });
    expect(onReorder).toHaveBeenCalledTimes(1);
  });

  it("右键菜单里也能换位，末位的「下移」不可点", () => {
    render(withI18n(createElement(ContextMenuHost, null, createElement(Rail))));
    fireEvent.contextMenu(cell("chat"));
    const down = screen.getByRole("menuitem", { name: t("workspace:rail.moveDown") });
    expect(down.getAttribute("aria-disabled") === "true" || (down as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("menuitem", { name: t("workspace:rail.moveUp") }));
    expect(onReorder).toHaveBeenLastCalledWith(["notes", "knowledge", "chat"], ["notes", "chat", "knowledge"]);
  });
});
