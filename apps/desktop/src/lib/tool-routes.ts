/**
 * `tools://<名>`：不是设置、也不常用的几件事，各开一个弹窗。入口散在用到它的
 * 地方（对话出处、体检、通知、命令面板、菜单栏），打开的都是同一处。
 */
export const TOOLS = ["semantic", "orphans", "backup"] as const;

export type ToolId = (typeof TOOLS)[number];

export function toolRoute(tool: ToolId): string {
  return `tools://${tool}`;
}

export function toolOfRoute(route: string): ToolId | null {
  return TOOLS.find((tool) => toolRoute(tool) === route) ?? null;
}
