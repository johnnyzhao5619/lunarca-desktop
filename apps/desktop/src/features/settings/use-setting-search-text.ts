/** 搜索匹配用的本地化文案取值器（`SettingSearchText`）的**唯一构造处**：侧栏与主区共用一份。 */

import { useMemo } from "react";
import { useTranslation } from "react-i18next";

import type { SettingSearchText } from "./settings-filter";

export function useSettingSearchText(): SettingSearchText {
  const { t } = useTranslation("settings");
  return useMemo(
    () => ({
      label: (spec) => t(spec.i18n_key),
      description: (spec) => t(spec.desc_i18n_key, { defaultValue: "" }),
      aliases: (spec) => t(`${spec.i18n_key}_aliases`, { defaultValue: "" }),
      pageLabel: (page) => t(`group.${page}`),
      pageAliases: (page) => t(`group_aliases.${page}`, { defaultValue: "" }),
      sectionLabel: (spec) =>
        spec.section ? t(`section.${spec.page}.${spec.section}`, { defaultValue: "" }) : "",
    }),
    [t],
  );
}
