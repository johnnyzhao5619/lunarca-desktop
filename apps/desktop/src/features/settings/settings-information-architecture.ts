/**
 * 设置中心的一层页面清单。顺序即侧栏顺序；有哪些页、每个键在哪一页哪一节由 Rust 的版面表
 * 声明（ADR-130），前端只消费。
 */
import { SETTINGS_PAGES } from "../../ipc/bindings";
export { SETTINGS_PAGES };

export type SettingsPageId = (typeof SETTINGS_PAGES)[number];

/** 运行时字符串是否是合法页 id。 */
export function isSettingsPageId(value: string): value is SettingsPageId {
  return (SETTINGS_PAGES as readonly string[]).includes(value);
}

/** 解析后的设置深链：落到哪一页、（可选）定位到哪个键或分节。 */
export interface ParsedSettingsRoute {
  page: SettingsPageId;
  target: string | null;
}

const SETTINGS_ROUTE_SCHEME = "settings://";

/**
 * 解析 `settings://<页>[/<键|分节>]`。
 *
 * 未知首段返回 `null`——深链笔误、过期文档、改名后残留的旧路由一律在此 fail closed，
 * 调用方据此忽略而不是停在空白页。
 */
export function parseSettingsRoute(route: string): ParsedSettingsRoute | null {
  if (!route.startsWith(SETTINGS_ROUTE_SCHEME)) return null;
  const [head = "", ...rest] = route.slice(SETTINGS_ROUTE_SCHEME.length).split("/");
  if (!isSettingsPageId(head)) return null;
  return { page: head, target: rest.join("/") || null };
}
