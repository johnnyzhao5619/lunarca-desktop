/**
 * 应用自己的设置（PRD-09-072）：注册表里声明「在这个应用里改」的那些键——快捷键、网页剪藏一类。
 * 哪些键属于哪个应用由 Rust 声明（`SettingPlace`），这里只按应用 id 取来渲染；没有就不出这一节。
 */

import { useTranslation } from "react-i18next";

import { SettingField } from "../settings/SettingField";
import { useSettingsController } from "../settings/use-settings-controller";

export function AppSettings({ app }: { app: string }) {
  const { t } = useTranslation("workspace");
  const controller = useSettingsController(true);
  const specs = controller.specs.filter(
    ({ surface }) => surface.kind === "in_place" && surface.place === app,
  );
  if (specs.length === 0) return null;
  return (
    <section className="luna-apps__section luna-app-settings" aria-labelledby="luna-apps-settings">
      <h2 id="luna-apps-settings">{t("apps.settings")}</h2>
      <ul className="luna-settings-group__items">
        {specs.map((spec) => (
          <SettingField key={spec.key} spec={spec} controller={controller} />
        ))}
      </ul>
    </section>
  );
}
