/**
 * 设置导航（渲染在**主侧栏**，PRD-07-057）：搜索框 + 一层平铺的页面清单，主区是选中页的内容。
 *
 * 只有图标 + 名字，没有计数或状态点（PRD-09-070 ⑤）：设置改完即时落盘，没有「待保存」可提示。
 * 搜索态是同一份清单按命中过滤。
 */

import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import {
  KeyboardIcon,
  LanguagesIcon,
  NotebookIcon,
  SettingsIcon,
  ShieldIcon,
  SparklesIcon,
  UserIcon,
} from "@lunarca/editor-core/Icon";
import { QueryBox } from "../../components/ui/QueryBox";
import { searchPages, searchSpecs } from "./settings-filter";
import { useSettingSearchText } from "./use-setting-search-text";
import { SETTINGS_PAGES, type SettingsPageId } from "./settings-information-architecture";
import type { SettingsController } from "./use-settings-controller";
import { goTo } from "../../lib/navigate";

/** 收紧为 `Record<SettingsPageId, …>`：漏登记一页就是编译错误；撞图标由 IA 守护测试拦。 */
export const PAGE_ICONS: Record<SettingsPageId, (props: { size?: number }) => ReactNode> = {
  general: SettingsIcon,
  account: UserIcon,
  ai: SparklesIcon,
  voice: LanguagesIcon,
  notes: NotebookIcon,
  shortcuts: KeyboardIcon,
  privacy: ShieldIcon,
};

export function SettingsNav({ controller }: { controller: SettingsController }) {
  const { t } = useTranslation("settings");
  const searchText = useSettingSearchText();
  const { query } = controller;
  const searching = query.trim().length > 0;
  const matches = searchSpecs(controller.specs, query, searchText);
  const pageHits = searchPages(SETTINGS_PAGES, query, searchText);
  // 命中里有搬到现场的设置时，它们不属于任何一页，只在主区列出。
  const pages = searching
    ? SETTINGS_PAGES.filter(
        (page) => pageHits.includes(page) || matches.some((spec) => spec.page === page),
      )
    : SETTINGS_PAGES;

  return (
    <div className="luna-settings-nav">
      <QueryBox
        value={query}
        onChange={controller.setQuery}
        placeholder={t("search.placeholder")}
        ariaLabel={t("search.placeholder")}
      />
      {searching && matches.length === 0 && pageHits.length === 0 ? (
        <p className="luna-empty">{t("search.empty", { query: query.trim() })}</p>
      ) : null}
      <nav className="luna-settings-nav__list" aria-label={t("nav")}>
        {pages.map((page) => {
          const Icon = PAGE_ICONS[page];
          return (
            <button
              key={page}
              type="button"
              className="luna-settings-nav__item"
              data-active={!searching && controller.activePage === page}
              onClick={() => {
                // 搜索态点某页 = 收起搜索、深链过去。
                if (searching) goTo(`settings://${page}`);
                else controller.selectPage(page);
              }}
            >
              <Icon size={15} />
              <span className="luna-settings-nav__label">{t(`group.${page}`)}</span>
            </button>
          );
        })}
      </nav>
    </div>
  );
}
