// @vitest-environment happy-dom
/** 菜单宿主的开合：点按钮打开的菜单怎么收起、Esc 归谁（PRD-07-059b / 059c）。 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { ContextMenuHost, useContextMenu } from "./ContextMenuHost";
import { useDialogBehavior } from "../hooks/use-dialog-behavior";

afterEach(cleanup);

const MORE = "更多";

function MoreButton() {
  const menu = useContextMenu();
  return (
    <button
      type="button"
      onClick={(event) =>
        menu.open(event, [{ kind: "action", id: "a", label: "第一项", onSelect: () => {} }])
      }
    >
      {MORE}
    </button>
  );
}

function Drawer({ onClose }: { onClose: () => void }) {
  const ref = useDialogBehavior<HTMLDivElement>({ onClose });
  return (
    <div ref={ref} role="dialog">
      <MoreButton />
    </div>
  );
}

/** 真实的一次点按：先按下、再点击。 */
function press(element: HTMLElement) {
  fireEvent.mouseDown(element);
  fireEvent.click(element);
}

describe("点按钮打开的菜单", () => {
  it("再点一次那颗按钮就收起，第三次又打开", () => {
    render(<MoreButton />, { wrapper: ContextMenuHost });
    const button = screen.getByText(MORE);
    press(button);
    expect(screen.queryByRole("menu")).not.toBeNull();
    press(button);
    expect(screen.queryByRole("menu")).toBeNull();
    press(button);
    expect(screen.queryByRole("menu")).not.toBeNull();
  });

  it("点别处照常关闭", () => {
    render(<MoreButton />, { wrapper: ContextMenuHost });
    press(screen.getByText(MORE));
    fireEvent.mouseDown(document.body);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("Esc 只关菜单，不连带关掉它所在的抽屉；菜单关了之后 Esc 才轮到抽屉", () => {
    const onClose = vi.fn();
    render(<Drawer onClose={onClose} />, { wrapper: ContextMenuHost });
    press(screen.getByText(MORE));
    fireEvent.keyDown(screen.getByRole("menu"), { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(screen.getByText(MORE), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
