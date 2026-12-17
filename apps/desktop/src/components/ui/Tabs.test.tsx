// @vitest-environment happy-dom
import { createElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Tabs } from "./Tabs";

afterEach(cleanup);

describe("Tabs", () => {
  it("声明页签角色与它控制的面板，左右键切换", () => {
    const onChange = vi.fn();
    render(
      createElement(Tabs<"speak" | "voice">, {
        label: "语音克隆",
        idPrefix: "demo",
        panelId: "demo-panel",
        value: "speak",
        tabs: [
          { id: "speak", label: "说话" },
          { id: "voice", label: "我的声音" },
        ],
        onChange,
      }),
    );
    expect(screen.getByRole("tablist", { name: "语音克隆" })).toBeTruthy();
    const speak = screen.getByRole("tab", { name: "说话" });
    expect(speak.getAttribute("aria-selected")).toBe("true");
    expect(speak.getAttribute("aria-controls")).toBe("demo-panel");
    expect(speak.id).toBe("demo-speak");
    fireEvent.keyDown(speak, { key: "ArrowRight" });
    expect(onChange).toHaveBeenLastCalledWith("voice");
    fireEvent.click(screen.getByRole("tab", { name: "我的声音" }));
    expect(onChange).toHaveBeenCalledTimes(2);
  });
});
