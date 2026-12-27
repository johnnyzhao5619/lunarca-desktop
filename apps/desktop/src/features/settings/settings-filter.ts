/**
 * 设置中心的纯派生逻辑（可测、零 IPC）：哪些项看得见、一页分几节、搜索命中什么。
 *
 * 前端零业务（ADR-003）：这里**不含任何取值范围/选项集合**——那些随规格从 Rust 注册表
 * 下发（`SettingSpecDto.control`）。一个键在哪一页哪一节、还是在用它的地方改，也由 Rust 声明。
 */

import type { SettingSpecDto } from "../../ipc/bindings";
import type { SettingsPageId } from "./settings-information-architecture";

/** 用户改得到的设置项：剔除应用自管的状态，与所属应用没启用的项。 */
export function visibleSpecs(specs: readonly SettingSpecDto[]): SettingSpecDto[] {
  return specs.filter((spec) => spec.available && spec.surface.kind !== "internal");
}

/** 页内的一节；标题文案走 `settings:section.<页>.<id>`。 */
export interface SettingsSection {
  id: string;
  /** 折在页底、点开才看。 */
  folded: boolean;
  /** 本节的键，含由面板画出来的那些（由视图决定画在哪）。 */
  items: SettingSpecDto[];
}

/** 一页的分节视图：段序与段内顺序都取 Rust 版面表的顺序（即列表顺序）。 */
export function sectionsOfPage(
  specs: readonly SettingSpecDto[],
  page: SettingsPageId,
): SettingsSection[] {
  const sections = new Map<string, SettingsSection>();
  for (const spec of specs) {
    if (spec.page !== page || spec.section === null) continue;
    const existing = sections.get(spec.section);
    if (existing) existing.items.push(spec);
    else sections.set(spec.section, { id: spec.section, folded: spec.folded, items: [spec] });
  }
  return [...sections.values()];
}

/**
 * 搜索匹配所需的本地化文案取值器（i18n 归调用方，纯函数不碰 t()）。
 *
 * **别名走 i18n 而不是 Rust 注册表**：同义词是**语言事实**，与标签、说明同类。派生约定与
 * `desc_i18n_key` 同构（标签 key + `_aliases`）；中英是否成对由 `check-settings-registry.py`
 * 强制（只译一半时搜索会在一种语言下悄悄失灵）。
 */
export interface SettingSearchText {
  label: (spec: SettingSpecDto) => string;
  description: (spec: SettingSpecDto) => string;
  /** 该项的同义词，空串 = 没声明。 */
  aliases: (spec: SettingSpecDto) => string;
  /** 该项所在分节的标题，空串 = 不在设置页上。 */
  sectionLabel: (spec: SettingSpecDto) => string;
  pageLabel: (page: string) => string;
  /** 该页的同义词，空串 = 没声明。 */
  pageAliases: (page: string) => string;
}

/** 大小写无关的「任一字段包含」。 */
function matches(needle: string, fields: readonly string[]): boolean {
  return fields.some((field) => field.toLowerCase().includes(needle));
}

/**
 * 命中的是**一项设置**：折在页底的、搬到现场的都照样搜得到。
 *
 * 判据是"命中的是谁的名字"：行的 key / 标签 / 说明 / 同义词 / 所在分节的名字 → 这一项；
 * 页名与页同义词 → 页（`searchPages`）。**页名绝不下发给它的行**，否则页名里出现过的词会把
 * 整页拉进结果。
 */
export function searchSpecs(
  specs: readonly SettingSpecDto[],
  query: string,
  text: SettingSearchText,
): SettingSpecDto[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  return specs.filter((spec) =>
    matches(needle, [
      spec.key,
      text.label(spec),
      text.description(spec),
      text.aliases(spec),
      text.sectionLabel(spec),
    ]),
  );
}

/** 命中的是**一整页**（搜「更新」「词典」「占用空间」）：给一张「去这一页」的卡片。 */
export function searchPages(
  pages: readonly SettingsPageId[],
  query: string,
  text: Pick<SettingSearchText, "pageLabel" | "pageAliases">,
): SettingsPageId[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [];
  return pages.filter((page) =>
    matches(needle, [page, text.pageLabel(page), text.pageAliases(page)]),
  );
}
