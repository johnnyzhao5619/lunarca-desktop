/**
 * 在使用现场改一项设置：名称、控件形态与取值都来自注册表声明（`SettingSurface::InPlace`），
 * 现场只决定把它放在哪。改完即上次的选择，写不进去时就地说原因。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";

import { commands, type SettingValueDto } from "../../ipc/bindings";
import { SettingControl } from "./SettingControls";
import { settingErrorText, settingRange, type SettingWriteFailure } from "./settings-errors";
import { useSettingSpec } from "./use-settings";

export function InPlaceSetting({ settingKey }: { settingKey: string }) {
  const { t } = useTranslation("settings");
  const spec = useSettingSpec(settingKey);
  const [error, setError] = useState<SettingWriteFailure | null>(null);
  if (!spec) return null;

  const setValue = async (key: string, value: SettingValueDto) => {
    const result = await commands.setSetting(key, value);
    setError(result.status === "error" ? { message: result.error, attempted: value } : null);
    return result.status === "error" ? null : result.data;
  };

  return (
    <div className="luna-in-place-setting" data-setting-key={settingKey}>
      <span className="luna-in-place-setting__label">{t(spec.i18n_key)}</span>
      <SettingControl spec={spec} setValue={setValue} invalid={error !== null} clearError={() => setError(null)} onVaultChanged={() => undefined} />
      {error ? (
        <p className="luna-field-error" role="alert">
          {settingErrorText(error, t, settingRange(spec))}
        </p>
      ) : null}
    </div>
  );
}
