/** 明暗偏好：跟随系统（根节点不设 `data-theme`），或固定浅色 / 深色；只记在这个浏览器里。 */

export const THEMES = ["system", "light", "dark"] as const;
export type Theme = (typeof THEMES)[number];

const THEME_KEY = "luna:web-theme";

export function storedTheme(): Theme {
  try {
    const value = window.localStorage.getItem(THEME_KEY);
    return THEMES.find((item) => item === value) ?? "system";
  } catch {
    return "system";
  }
}

export function applyTheme(theme: Theme): void {
  if (theme === "system") delete document.documentElement.dataset.theme;
  else document.documentElement.dataset.theme = theme;
}

export function chooseTheme(theme: Theme): void {
  try {
    window.localStorage.setItem(THEME_KEY, theme);
  } catch {
    // 存不了：这一页照常切换，下次回到跟随系统。
  }
  applyTheme(theme);
}
