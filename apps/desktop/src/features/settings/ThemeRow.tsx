/**
 * 通用页「配色主题」一行：选用哪一套（ADR-169 ③）。预览、安装与卸载在「应用 › 主题」（ADR-168 ⑦），
 * 这里给一条去那里的路。有哪些主题、在用哪一套都是 Rust 主题注册表的投影。
 */
import { useContext, useRef } from "react";
import { useTranslation } from "react-i18next";
import type { SettingSpecDto } from "../../ipc/bindings";
import { ThemeSwatch } from "../../components/ThemeSwatch";
import { goTo } from "../../lib/navigate";
import { useThemeLibrary } from "../../theme/use-theme-library";
import { ActionRow } from "./ActionRow";
import { SettingsFieldContext } from "./settings-field-context";

export function ThemeRow({ spec }: { spec: SettingSpecDto }) {
  const { t } = useTranslation("settings");
  const controller = useContext(SettingsFieldContext);
  const { themes, inUse } = useThemeLibrary();
  const group = useRef<HTMLDivElement>(null);

  function select(id: string) {
    if (id !== inUse) void controller?.setValue(spec.key, { kind: "str", value: id });
  }

  /** 单选组的方向键：移到相邻一项并选中。 */
  function move(step: number) {
    const index = themes.findIndex((theme) => theme.id === inUse);
    const next = themes[(index + step + themes.length) % themes.length];
    if (!next) return;
    select(next.id);
    group.current?.querySelector<HTMLElement>(`[data-theme-id="${CSS.escape(next.id)}"]`)?.focus();
  }

  return (
    <ActionRow
      settingKey={spec.key}
      title={t(spec.i18n_key)}
      below={
        <div ref={group} className="luna-theme-row" role="radiogroup" aria-label={t(spec.i18n_key)}>
          {themes.map((theme) => (
            <button
              key={theme.id}
              type="button"
              role="radio"
              data-theme-id={theme.id}
              aria-checked={theme.id === inUse}
              tabIndex={theme.id === inUse ? 0 : -1}
              className="luna-theme-row__item"
              onClick={() => select(theme.id)}
              onKeyDown={(event) => {
                if (event.key === "ArrowRight" || event.key === "ArrowDown") {
                  event.preventDefault();
                  move(1);
                } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
                  event.preventDefault();
                  move(-1);
                }
              }}
            >
              <ThemeSwatch id={theme.id} />
              <span>{theme.displayName}</span>
            </button>
          ))}
        </div>
      }
    >
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        onClick={() => goTo("apps://themes")}
      >
        {t("theme_library.browse")}
      </button>
    </ActionRow>
  );
}
