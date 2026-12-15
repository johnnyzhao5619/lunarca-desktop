import { describe, expect, it } from "vitest";
import { semanticActionSlot } from "./SemanticIndexPanel";
import zhSettings from "../../i18n/locales/zh-CN/settings.json";
import enSettings from "../../i18n/locales/en-US/settings.json";

describe("semanticActionSlot（PRD-09-072：渐进披露只能少说，不能改说法）", () => {
  it("高级模式有待索引时给重建入口", () => {
    expect(semanticActionSlot({ advancedMode: true, pending: 36, serverHosted: false })).toBe("rebuild");
  });

  it("标准模式隐藏重建细节，但绝不因此宣称「都已是最新」", () => {
    // 反向验证：把两个判据并回一个三元表达式，这一条会变成 "all-fresh" 而变红。
    expect(semanticActionSlot({ advancedMode: false, pending: 36, serverHosted: false })).toBe("none");
  });

  it("服务端落点在标准模式也给建库入口（本机不自动补建，要用户自己点）", () => {
    expect(semanticActionSlot({ advancedMode: false, pending: 36, serverHosted: true })).toBe("rebuild");
  });

  it("真的没有待索引时两种模式都说「已是最新」", () => {
    expect(semanticActionSlot({ advancedMode: false, pending: 0, serverHosted: false })).toBe("all-fresh");
    expect(semanticActionSlot({ advancedMode: true, pending: 0, serverHosted: true })).toBe("all-fresh");
  });
});

describe("「改用本机并重建」入口的文案（ADR-187 ⑦）", () => {
  it("中英两份都译得出来，确认框带上篇数与预计时长", () => {
    for (const bundle of [zhSettings, enSettings]) {
      const semantic: Record<string, unknown> = bundle.semantic;
      for (const key of ["switchToLocal", "switchToLocalHint", "switchToLocalTitle", "switchToLocalConfirm"]) {
        expect(semantic[key], key).toEqual(expect.any(String));
      }
      expect(semantic.switchToLocalBody).toContain("{{notes}}");
      expect(semantic.switchToLocalBody).toContain("{{eta}}");
      expect(bundle.compute_card.reason.index_on_server).toEqual(expect.any(String));
    }
  });
});
