/// <reference types="vite/client" />
// 读屏可达性：活动栏（ADR-087 / PRD-00 §7）。
//
// 仓库没有 jsdom（见 `draft-distill-entry.test.ts` 先例），故按源码断言——这里要拦的
// 恰好都是源码层面的复发：tooltip 与可访问名分叉、名字被念第二遍。换位的键盘等价见 `rail-keyboard-move.test.tsx`。

import { describe, expect, it } from "vitest";

const SOURCES = import.meta.glob(
  "./WorkspacePrimaryRail.tsx",
  { eager: true, import: "default", query: "?raw" },
) as Record<string, string>;

const RAIL = Object.entries(SOURCES).find(([p]) => p.includes("PrimaryRail"))?.[1] as
  | string
  | undefined;
function code(source: string): string {
  return source
    .replace(/\/\*[\s\S]*?\*\//g, "\n")
    .split("\n")
    .filter((line) => !/^\s*(\/\/|\*)/.test(line))
    .join("\n");
}

describe("活动栏：tooltip 与可访问名同源（PRD-00 §7 / PRD-07-002）", () => {
  it("扫描面非空", () => {
    expect(RAIL?.length ?? 0).toBeGreaterThan(500);
  });

  it("`title` 与 `aria-label` 是**同一个值**", () => {
    // 两者各算各的，鼠标看到的和读屏听到的就会是两句话——而它们描述的是同一颗按钮。
    const body = code(RAIL ?? "");
    expect(body).toContain("aria-label={name}");
    expect(body).toContain("title={name}");
  });

  it("悬浮标签 `aria-hidden`——它是可访问名的视觉重复", () => {
    expect(code(RAIL ?? "")).toContain('className="luna-workspace__rail-flyout" aria-hidden="true"');
  });
});
