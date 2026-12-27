/**
 * 「同步」一节里的「录音怎么同步」（ADR-156）。键、默认值与选项都在 Rust 设置注册表，由这一节承载、
 * 不渲染成设置行。前端零业务：改动直接写设置，同步服务每轮读取。
 */

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { SelectBox } from "../../components/ui/SelectBox";
import { commands, events, type SettingSpecDto } from "../../ipc/bindings";

const RECORDINGS_MODE = "sync.recordings_mode";

export function SyncPreferences() {
  const { t } = useTranslation("settings");
  const [spec, setSpec] = useState<SettingSpecDto | null>(null);
  useEffect(() => {
    let disposed = false;
    const load = () => {
      void commands.listSettings().then((result) => {
        if (disposed || result.status !== "ok") return;
        setSpec(result.data.find((item) => item.key === RECORDINGS_MODE && item.available) ?? null);
      });
    };
    load();
    const unlisten = events.settingsChanged.listen((event) => {
      if (event.payload.key === RECORDINGS_MODE) load();
    });
    return () => {
      disposed = true;
      void unlisten.then((dispose) => dispose());
    };
  }, []);
  if (spec?.control.kind !== "select" || spec.current_value.kind !== "str") return null;
  const labelId = `cloud-sync-pref-${spec.key}`;
  return (
    <div className="luna-settings-panel__row" data-setting-key={spec.key}>
      <div className="luna-settings-panel__row-label">
        <span id={labelId} className="luna-settings-panel__row-title">
          {t(spec.i18n_key)}
        </span>
      </div>
      <SelectBox
        labelledBy={labelId}
        value={spec.current_value.value}
        onChange={(event) =>
          void commands.setSetting(spec.key, { kind: "str", value: event.target.value })
        }
      >
        {spec.control.options.map((option) => (
          <option key={option} value={option}>
            {t(`option.${spec.key}.${option}`)}
          </option>
        ))}
      </SelectBox>
    </div>
  );
}
