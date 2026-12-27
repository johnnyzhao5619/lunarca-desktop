// @vitest-environment happy-dom
import { act, renderHook } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { DROP_ID_ATTR, usePointerDrag } from "./pointer-drag";

describe("落点约定", () => {
  it("落点属性名是稳定契约（两个消费方靠它对齐，改名即断）", () => {
    expect(DROP_ID_ATTR).toBe("data-drop-id");
  });
});

describe("拖放", () => {
  const at = (type: string, clientX: number) => window.dispatchEvent(new MouseEvent(type, { clientX, clientY: 0 }));
  const press = (currentTarget: Element) => ({ button: 0, clientX: 0, clientY: 0, currentTarget }) as unknown as React.PointerEvent;
  /** 一块拖放区域，里面一个拖拽源和一个落点。 */
  function region(dropId: string) {
    document.body.insertAdjacentHTML("beforeend", `<div data-drop-scope><button></button><div data-drop-id="${dropId}"></div></div>`);
    const root = document.body.lastElementChild as Element;
    return { source: root.children[0], zone: root.children[1] };
  }

  it("移动与松手挤在同一帧里（还没来得及渲染）也算放下", () => {
    const { source, zone } = region("here");
    document.elementFromPoint = () => zone;
    const onDrop = vi.fn();
    const { result } = renderHook(() => usePointerDrag<string>(onDrop));
    act(() => {
      result.current.begin(press(source), "item");
      at("pointermove", 40);
      at("pointerup", 40);
    });
    expect(onDrop).toHaveBeenCalledWith("item", "here", { x: 40, y: 0 });
    expect(result.current.payload).toBeNull();

    onDrop.mockClear();
    act(() => {
      result.current.begin(press(source), "item");
      at("pointerup", 1);
    });
    expect(onDrop).not.toHaveBeenCalled();
  });

  it("只认自己那块区域里的落点：笔记拖到标签栏上，不能当成放进名叫「1」的文件夹", () => {
    const tree = region("项目");
    const tabs = region("1");
    document.elementFromPoint = () => tabs.zone;
    const onDrop = vi.fn();
    const onOutside = vi.fn();
    const { result } = renderHook(() => usePointerDrag<string>(onDrop, onOutside));
    act(() => {
      result.current.begin(press(tree.source), "note.md");
      at("pointermove", 40);
    });
    expect(result.current.dropId).toBeNull();
    act(() => { at("pointerup", 40); });
    expect(onDrop).not.toHaveBeenCalled();
    expect(onOutside).toHaveBeenCalledWith("note.md", { x: 40, y: 0 });
  });

  it("没标区域就不放：漏标的界面拖不动，而不是放到别处去", () => {
    document.body.innerHTML = '<button></button><div data-drop-id="1"></div>';
    const [source, zone] = document.body.children;
    document.elementFromPoint = () => zone;
    const onDrop = vi.fn();
    const { result } = renderHook(() => usePointerDrag<string>(onDrop));
    act(() => {
      result.current.begin(press(source), "item");
      at("pointermove", 40);
      at("pointerup", 40);
    });
    expect(onDrop).not.toHaveBeenCalled();
  });
});
