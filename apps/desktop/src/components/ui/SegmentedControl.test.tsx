// @vitest-environment happy-dom
import { createElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { SegmentedControl, type SegmentedOption } from "./SegmentedControl";

afterEach(cleanup);

const OPTIONS: SegmentedOption<"manual" | "auto" | "local">[] = [
  { value: "manual", label: "点了才说" },
  { value: "local", label: "本机" },
  { value: "auto", label: "自动" },
];

function setup(props: Partial<Parameters<typeof SegmentedControl<"manual" | "auto" | "local">>[0]> = {}) {
  const onChange = vi.fn();
  render(
    createElement(SegmentedControl<"manual" | "auto" | "local">, {
      label: "怎么出声",
      value: "auto",
      options: OPTIONS,
      onChange,
      ...props,
    }),
  );
  return { onChange, item: (name: string) => screen.getByRole("radio", { name }) };
}

describe("SegmentedControl", () => {
  it("方向键换选项并带走焦点，整组只有选中项是 Tab 停靠点", () => {
    const { onChange, item } = setup();
    expect(item("自动").tabIndex).toBe(0);
    expect(item("点了才说").tabIndex).toBe(-1);
    fireEvent.keyDown(item("自动"), { key: "ArrowLeft" });
    expect(onChange).toHaveBeenLastCalledWith("local");
    expect(document.activeElement).toBe(item("本机"));
    fireEvent.keyDown(item("自动"), { key: "Home" });
    expect(onChange).toHaveBeenLastCalledWith("manual");
  });

  it("选不了的一项说明差哪一步：点它没反应，方向键跳过它", () => {
    const { onChange, item } = setup({
      options: OPTIONS.map((o) => (o.value === "local" ? { ...o, disabledReason: "先下载语音组件" } : o)),
    });
    const blocked = item("本机");
    expect(blocked.getAttribute("aria-disabled")).toBe("true");
    expect(blocked.title).toBe("先下载语音组件");
    fireEvent.click(blocked);
    expect(onChange).not.toHaveBeenCalled();
    fireEvent.keyDown(item("自动"), { key: "ArrowLeft" });
    expect(onChange).toHaveBeenLastCalledWith("manual");
  });

  it("整组停用时都点不动；写入失败时带 aria-invalid", () => {
    const { onChange, item } = setup({ disabled: true, invalid: true });
    fireEvent.click(item("点了才说"));
    expect(onChange).not.toHaveBeenCalled();
    expect(screen.getByRole("radiogroup").getAttribute("aria-invalid")).toBe("true");
  });

  it("值不在选项里时，第一个能选的仍能用 Tab 进去", () => {
    const { item } = setup({ options: OPTIONS.slice(0, 2) });
    expect(item("点了才说").tabIndex).toBe(0);
  });
});
