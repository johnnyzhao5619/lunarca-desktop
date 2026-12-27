/**
 * 信息面板的**页签密度**（PRD-07-031）。
 *
 * 面板宽度固定 260px（`.luna-workspace__panel`，不可拖拽），扣掉内距后页签可用约 228px：
 * 三格一行每格约 73px，刚好放得下「图标 + 一个短词」。第四格要么挤成两行，要么截断——
 * 加它之前先回答它为什么不能并进「大纲 / 链接 / 信息」里的某一格。
 */

import { describe, expect, it } from "vitest";

import { CONTEXT_TABS } from "./context-panel-tabs";
import { runtimeStyleCss as css } from "../../theme/style-source";

describe("信息面板的页签密度", () => {
  it("三格排一行", () => {
    expect(CONTEXT_TABS.length).toBe(3);
    expect(css).toMatch(/\.luna-context-panel__tabs\s*\{[^}]*grid-template-columns:\s*repeat\(3,/s);
  });

  it("面板宽度是固定的——上面那段推理的前提", () => {
    expect(css).toMatch(/\.luna-workspace__panel\s*\{[^}]*width:\s*260px/s);
  });
});
