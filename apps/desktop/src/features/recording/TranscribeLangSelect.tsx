/**
 * 「说的语言」下拉（录音面板 / 实时字幕共用，PRD-04-046）：默认「自动识别」，引擎锁定后就地回显
 * 成「自动识别（中文）」。选项取自设置规格（Rust 注册表单一事实源）。
 */

import { useTranslation } from "react-i18next";
import { SelectBox } from "../../components/ui/SelectBox";
import { langLabelKey, TRANSCRIBE_LANG_SETTING, useSettingOptions } from "../settings/language-options";

export function TranscribeLangSelect({
  value,
  detectedLang,
  onChange,
  disabled,
  ariaLabel,
}: {
  /** "auto" 或语种码。 */
  value: string;
  /** auto 时引擎检测锁定的语言码（回显；null = 未检测 / 显式指定）。 */
  detectedLang: string | null;
  onChange: (lang: string) => void;
  disabled?: boolean;
  ariaLabel: string;
}) {
  const { t } = useTranslation("common");
  const options = useSettingOptions(TRANSCRIBE_LANG_SETTING);
  // 常用集内走 `editor-core:lang.*`，集外（whisper 可检测 99 语）回退裸码。
  const langDisplay = (code: string) => t(langLabelKey(code), { defaultValue: code });
  return (
    <SelectBox
      className="luna-subtitle-target"
      value={value}
      disabled={disabled}
      onChange={(event) => onChange(event.currentTarget.value)}
      ariaLabel={ariaLabel}
    >
      {options.map((lang) => (
        <option key={lang} value={lang}>
          {lang === "auto" && detectedLang
            ? t("editor-core:lang.autoDetected", { lang: langDisplay(detectedLang) })
            : langDisplay(lang)}
        </option>
      ))}
    </SelectBox>
  );
}
