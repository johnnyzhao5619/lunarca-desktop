import { describe, expect, it } from "vitest";
import {
  SETTINGS_PAGES,
  isSettingsPageId,
  parseSettingsRoute,
} from "./settings-information-architecture";
import { PAGE_ICONS } from "./SettingsNav";

describe("设置信息架构：一层平铺（PRD-09 §5 / ADR-130）", () => {
  it("一级导航是 7 个平铺页，顺序按用户任务", () => {
    expect(SETTINGS_PAGES).toEqual([
      "general",
      "account",
      "ai",
      "voice",
      "notes",
      "shortcuts",
      "privacy",
    ]);
  });

  it("旧页 id 一个不留：改名一步到位，不留兼容首段（ADR-046）", () => {
    for (const retired of [
      "appearance",
      "ai_services",
      "local_models",
      "translate",
      "voice_input",
      "recording",
      "glossary",
      "advanced",
      "external_tools",
      "plugins",
      "",
    ]) {
      expect(isSettingsPageId(retired), `${retired} 不是页`).toBe(false);
    }
  });
});

describe("深链解析（settings://<页>[/<键|分节>]）", () => {
  it("只有页与目标两段，目标原样透传", () => {
    expect(parseSettingsRoute("settings://general")).toEqual({ page: "general", target: null });
    expect(parseSettingsRoute("settings://ai/ai.compute_mode")).toEqual({
      page: "ai",
      target: "ai.compute_mode",
    });
    expect(parseSettingsRoute("settings://ai/models")?.target).toBe("models");
  });

  it("未知首段与非设置协议 fail closed", () => {
    expect(parseSettingsRoute("")).toBeNull();
    expect(parseSettingsRoute("settings://")).toBeNull();
    // 残留的旧深链要被改掉，而不是被悄悄兜住（ADR-046）。
    expect(parseSettingsRoute("settings://ai_services/ai.compute_mode")).toBeNull();
    expect(parseSettingsRoute("notes://general")).toBeNull();
  });
});

describe("导航图标", () => {
  it("图标两两不同——撞图标就是导航失效", () => {
    // 撞图标时 typecheck / lint / 其余测试一个都不会红，只有真机截图看得见。
    const seen = new Map<unknown, string>();
    for (const page of SETTINGS_PAGES) {
      const icon = PAGE_ICONS[page];
      expect(seen.has(icon), `${page} 与 ${seen.get(icon)} 用了同一枚图标`).toBe(false);
      seen.set(icon, page);
    }
  });
});
