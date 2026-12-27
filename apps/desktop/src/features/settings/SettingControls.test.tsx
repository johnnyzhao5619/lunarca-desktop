/**
 * 设置控件形态守护：控件形态由注册表声明，前端不自行推断。
 */

import { createElement } from "react";
import { describe, expect, it } from "vitest";

import zh from "../../i18n/locales/zh-CN/settings.json";
import { SettingControl } from "./SettingControls";
import { createSettingSpecFixture, renderWithSettingsHosts } from "./settings-test-fixture";

/**
 * 枚举控件的形态由注册表 `control.style` 决定（`SelectStyle`），前端不按文案长度猜——
 * 同一项的中英文标签长度不同，按字数猜会让同一个设置在两种语言下长成两种控件。
 */
describe("枚举控件形态随注册表声明", () => {
  function selectSpec(style: string) {
    return {
      ...createSettingSpecFixture(),
      key: "appearance.theme",
      i18n_key: "settings:appearance.theme",
      desc_i18n_key: "settings:appearance.theme_desc",
      current_value: { kind: "str" as const, value: "dark" },
      modified: false, available: true, default_value: { kind: "str" as const, value: "system" },
    resettable: true,
      control: { kind: "select" as const, options: ["system", "light", "dark"], style },
    };
  }

  it("`segmented` 渲染为 radiogroup，当前档 aria-checked，且组有可读名字", () => {
    const html = renderWithSettingsHosts(
      createElement(SettingControl, {
        spec: selectSpec("segmented"),
        setValue: async (_key, value) => value,
        onVaultChanged: () => {},
      }),
    );
    expect(html).toContain('role="radiogroup"');
    expect(html).toContain(`aria-label="${zh.appearance.theme}"`);
    expect(html).toContain(`aria-checked="true"`);
    expect(html).toContain(zh.option.appearance.theme.dark);
    expect(html).not.toContain("<select");
  });

  it("`dropdown` 仍是原生下拉", () => {
    const html = renderWithSettingsHosts(
      createElement(SettingControl, {
        spec: selectSpec("dropdown"),
        setValue: async (_key, value) => value,
        onVaultChanged: () => {},
      }),
    );
    expect(html).toContain("<select");
    expect(html).not.toContain('role="radiogroup"');
  });
});
