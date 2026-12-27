// 双击手势用不了时自动启用的备用键（PRD-01-002）：Rust 说生效才显示，跟在权限提示后面。
import { createElement } from "react";
import { describe, expect, it } from "vitest";
import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { SettingField } from "./SettingField";
import { SettingsFieldContext } from "./settings-field-context";
import {
  createSettingSpecFixture,
  createSettingsControllerFixture,
  renderWithSettingsHosts,
  translateForTest,
} from "./settings-test-fixture";

function render(fallback: string | null): string {
  const key = "shortcuts.popup_translate";
  const spec = createSettingSpecFixture({
    key,
    i18n_key: `settings:${key}`,
    current_value: { kind: "str", value: "double_tap:cmd_or_ctrl+c" },
    control: { kind: "shortcut", scope: "global" },
  });
  const controller = createSettingsControllerFixture({
    diagnostics: { [key]: { key, code: "accessibility_required", fallback } },
  });
  return renderWithSettingsHosts(
    createElement(
      SettingsFieldContext.Provider,
      { value: controller },
      createElement(SettingField, { spec, setValue: controller.setValue }),
    ),
  );
}

describe("快捷键行的备用键", () => {
  it("生效时和权限提示放在一起", () => {
    const html = render("ctrl+alt+t");
    expect(html).toContain(translateForTest("settings:shortcuts.diagnostic_accessibility_required"));
    expect(html).toContain(
      translateForTest("settings:shortcuts.fallback", { shortcut: formatShortcut("ctrl+alt+t") }),
    );
  });

  it("没生效就不提", () => {
    expect(render(null)).not.toContain(translateForTest("settings:shortcuts.fallback", { shortcut: "" }).trim());
  });
});
