import { describe, expect, it } from "vitest";
import type { SettingSpecDto } from "../../ipc/bindings";
import {
  searchPages,
  searchSpecs,
  sectionsOfPage,
  visibleSpecs,
  type SettingSearchText,
} from "./settings-filter";
import { parseSettingError, settingErrorText, settingRange, shortcutDiagnosticKey } from "./settings-errors";
import { createSettingSpecFixture } from "./settings-test-fixture";

const spec = (key: string, overrides: Partial<SettingSpecDto> = {}) =>
  createSettingSpecFixture({
    key,
    i18n_key: `settings:${key}`,
    desc_i18n_key: `settings:${key}_desc`,
    ...overrides,
  });

const theme = spec("appearance.theme", { page: "general", section: "interface" });
const language = spec("appearance.language", { page: "general", section: "interface" });
const vaultRoot = spec("storage.vault_root", { page: "notes", section: "vault" });

const text: SettingSearchText = {
  label: (item) => (item.key === "appearance.theme" ? "外观" : item.key),
  description: (item) => (item.key === "appearance.theme" ? "跟随系统，或固定一种。" : ""),
  aliases: (item) => (item.key === "appearance.theme" ? "深色 暗色 夜间" : ""),
  pageLabel: (page) => (page === "general" ? "通用" : page),
  pageAliases: (page) => (page === "privacy" ? "占用空间 诊断" : ""),
  sectionLabel: (item) => (item.section === "vault" ? "笔记库" : ""),
};
const keys = (specs: SettingSpecDto[]) => specs.map((item) => item.key);

describe("settings-filter", () => {
  it("剔除应用自管的状态，与所属应用没启用的项", () => {
    const specs = [
      theme,
      spec("onboarding.completed", { surface: { kind: "internal" } }),
      spec("shortcuts.desktop_lens", { available: false }),
    ];
    expect(keys(visibleSpecs(specs))).toEqual(["appearance.theme"]);
  });

  it("一页的分节照 Rust 版面表的顺序；在现场改的键不属于任何一节", () => {
    const folded = spec("vault.notes_dir", { page: "notes", section: "advanced", folded: true });
    const inPlace = spec("editor.line_numbers", {
      page: null,
      section: null,
      surface: { kind: "in_place", place: "editor", route: "notes://" },
    });
    expect(sectionsOfPage([vaultRoot, folded, inPlace, theme], "notes")).toEqual([
      { id: "vault", folded: false, items: [vaultRoot] },
      { id: "advanced", folded: true, items: [folded] },
    ]);
  });

  it("搜索命中标签 / 说明 / 同义词 / 分节名 / key，空查询不返回任何项", () => {
    const specs = [theme, language, vaultRoot];
    expect(searchSpecs(specs, "  ", text)).toEqual([]);
    expect(keys(searchSpecs(specs, "外观", text))).toEqual(["appearance.theme"]);
    expect(keys(searchSpecs(specs, "跟随系统", text))).toEqual(["appearance.theme"]);
    expect(keys(searchSpecs(specs, "夜间", text))).toEqual(["appearance.theme"]);
    expect(keys(searchSpecs(specs, "笔记库", text))).toEqual(["storage.vault_root"]);
    // key 可搜——文档与错误提示里出现的正是 key。
    expect(keys(searchSpecs(specs, "LANGUAGE", text))).toEqual(["appearance.language"]);
  });

  it("行命中与页命中互不重叠：页名绝不下发给它的行", () => {
    const pages = ["general", "privacy"] as const;
    // 「占用空间」不对应任何一个键，遍历设置项的搜索碰不到它。
    expect(searchPages(pages, "占用空间", text)).toEqual(["privacy"]);
    expect(searchPages(pages, "通用", text)).toEqual(["general"]);
    expect(searchSpecs([theme], "通用", text)).toEqual([]);
    expect(searchPages(pages, "  ", text)).toEqual([]);
  });
});

describe("settings-errors", () => {
  it("稳定 code 翻成本地化文案 key，未知错误如实保留细节", () => {
    expect(parseSettingError("SETTING_SHORTCUT_CONFLICT: shortcuts.voice_input")).toEqual({
      i18nKey: "error.shortcut_conflict",
      params: { detail: "shortcuts.voice_input" },
    });
    // 落盘失败（磁盘满 / 无写权限）有自己的码：值没问题，是文件写不进去。
    expect(parseSettingError("SETTING_PERSIST: Permission denied (os error 13)")).toEqual({
      i18nKey: "error.persist",
      params: { detail: "Permission denied (os error 13)" },
    });
    const unknown = parseSettingError("Vault 未打开");
    expect(unknown.i18nKey).toBe("error.unknown");
    expect(unknown.raw).toBe("Vault 未打开");
  });

  it("超出范围时带上这一项的范围", () => {
    const number = spec("caption.max_lines", {
      control: { kind: "number", min: 1, max: 6, step: 1, unit: "none", style: "stepper" },
    });
    const seen: Record<string, unknown>[] = [];
    settingErrorText(
      { message: "SETTING_RANGE: x", attempted: { kind: "int", value: 9 } },
      (key, options) => { seen.push({ key, ...options }); return key; },
      settingRange(number),
    );
    expect(seen[seen.length - 1]).toMatchObject({ key: "error.range", min: 1, max: 6 });
    expect(settingRange(theme)).toBeUndefined();
  });

  it("快捷键诊断 code 各有专属提示", () => {
    expect(shortcutDiagnosticKey("unavailable")).toBe("shortcuts.diagnostic_unavailable");
    expect(shortcutDiagnosticKey("wat")).toBe("shortcuts.diagnostic_unknown");
  });
});
