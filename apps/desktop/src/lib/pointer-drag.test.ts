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
  it("移动与松手挤在同一帧里（还没来得及渲染）也算放下", () => {
    const zone = document.createElement("div");
    zone.setAttribute(DROP_ID_ATTR, "here");
    document.elementFromPoint = () => zone;
    const onDrop = vi.fn();
    const { result } = renderHook(() => usePointerDrag<string>(onDrop));
    const at = (type: string, clientX: number) => window.dispatchEvent(new MouseEvent(type, { clientX, clientY: 0 }));
    act(() => {
      result.current.begin({ button: 0, clientX: 0, clientY: 0 } as React.PointerEvent, "item");
      at("pointermove", 40);
      at("pointerup", 40);
    });
    expect(onDrop).toHaveBeenCalledWith("item", "here", { x: 40, y: 0 });
    expect(result.current.payload).toBeNull();

    onDrop.mockClear();
    act(() => {
      result.current.begin({ button: 0, clientX: 0, clientY: 0 } as React.PointerEvent, "item");
      at("pointerup", 1);
    });
    expect(onDrop).not.toHaveBeenCalled();
  });
});
