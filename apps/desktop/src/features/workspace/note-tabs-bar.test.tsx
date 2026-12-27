// @vitest-environment happy-dom
/**
 * 标签行是「笔记」空间里唯一的一层页头（PRD-07-065）：编辑器的动作落在它的右端，改名在活跃标签上就地输入，
 * 分屏与移到新窗口在标签右键和「⋯」里是同一份条目。
 */
import { createPortal } from "react-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ContextMenuHost } from "../../components/ContextMenuHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { resetBindingsDouble } from "../../ipc/bindings-test-double";
import { EditorTabSlotProvider, useEditorTabSlot, type EditorTabSlot } from "../editor/editor-tab-slot";
import { NoteTabsBar, type NoteTabsBarProps } from "./NoteTabsBar";

afterEach(cleanup);
beforeEach(resetBindingsDouble);

const READ = "阅读";
const NAME = "名称";
let slot: EditorTabSlot | null = null;

/** 站在编辑器的位置：把一颗动作和改名输入框放进标签行给的两格。 */
function EditorProbe() {
  slot = useEditorTabSlot();
  return (
    <>
      {slot?.actions ? createPortal(<button type="button">{READ}</button>, slot.actions) : null}
      {slot?.title ? createPortal(<input aria-label={NAME} />, slot.title) : null}
    </>
  );
}

function mount(overrides: Partial<NoteTabsBarProps> = {}) {
  const props: NoteTabsBarProps = {
    pane: {
      id: 1,
      activeTabId: 2,
      tabs: [
        { id: 1, path: "Notes/甲.md", mode: "live" },
        { id: 2, path: "Notes/乙.md", mode: "live" },
      ],
      history: { entries: [], cursor: 0 },
    },
    paneActive: true,
    activeTabDirty: false,
    canSplit: true,
    canClosePane: false,
    canPopOut: true,
    onActivateTab: vi.fn(),
    onCloseTab: vi.fn(),
    onNewTab: vi.fn(),
    onGoBack: vi.fn(),
    onGoForward: vi.fn(),
    onSplit: vi.fn(),
    onClosePane: vi.fn(),
    onPopOut: vi.fn(),
    onMoveTab: vi.fn(),
    ...overrides,
  };
  render(
    withI18n(
      <ContextMenuHost>
        <EditorTabSlotProvider>
          <NoteTabsBar {...props} />
          <EditorProbe />
        </EditorTabSlotProvider>
      </ContextMenuHost>,
    ),
  );
  return props;
}

const bar = () => document.querySelector(".luna-tabbar") as HTMLElement;

describe("NoteTabsBar", () => {
  it("编辑器的动作落在标签行里；分屏与移到新窗口不再各占一颗按钮", () => {
    mount();
    expect(bar().contains(screen.getByRole("button", { name: READ }))).toBe(true);
    expect(screen.queryByRole("button", { name: t("workspace:tabsbar.splitRight") })).toBeNull();
    expect(screen.queryByRole("button", { name: t("workspace:tabsbar.popOut") })).toBeNull();
  });

  it("「⋯」来取的条目 = 此刻能做的分屏动作", () => {
    const props = mount();
    const items = slot?.paneMenu.current() ?? [];
    expect(items.map((item) => (item ? item.id : null))).toEqual(["splitRight", "popOut"]);
    const split = items[0];
    if (split && split.kind === "action") split.onSelect();
    expect(props.onSplit).toHaveBeenCalledOnce();
    cleanup();
    mount({ canSplit: false, canPopOut: false });
    expect(slot?.paneMenu.current()).toEqual([]);
  });

  it("重命名从标签右键进：活跃标签换成输入框，别的标签照旧", () => {
    mount();
    fireEvent.contextMenu(screen.getByRole("tab", { name: "乙" }));
    fireEvent.click(screen.getByRole("menuitem", { name: t("common:menu.rename") }));
    expect(bar().contains(screen.getByRole("textbox", { name: NAME }))).toBe(true);
    expect(screen.queryByRole("tab", { name: "乙" })).toBeNull();
    expect(screen.getByRole("tab", { name: "甲" })).toBeTruthy();
    act(() => slot?.setRenaming(false));
    expect(screen.getByRole("tab", { name: "乙" })).toBeTruthy();
    expect(screen.queryByRole("textbox")).toBeNull();
  });
});
