/**
 * 信息面板的页签注册表（PRD-07-031 / PRD-07-063）。
 *
 * 与 React 组件分离：守护测试直接读它，组件模块也不因导出非组件值让 Fast Refresh 退化成整页重载。
 */

export type ContextTab = "outline" | "links" | "info";

/** 这一篇的结构 → 它和别的笔记的关系 → 它自己的事实（类型、时间、标签、旧版本）。 */
export const CONTEXT_TABS = [
  { id: "outline", label: "panel.outline" },
  { id: "links", label: "panel.links" },
  { id: "info", label: "panel.noteInfo" },
] as const satisfies ReadonlyArray<{ id: ContextTab; label: string }>;
