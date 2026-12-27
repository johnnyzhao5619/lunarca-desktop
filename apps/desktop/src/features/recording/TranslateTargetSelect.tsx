/**
 * 「翻译成」下拉（录音页 / 录音面板 / 实时字幕共用，PRD-04-041）。
 *
 * 选项取自设置规格（Rust 注册表单一事实源）+ 标签走 `editor-core:lang.*`，杜绝各面板硬编码。
 * 智能双向语义：所选为「与母语互译的外语」——源为母语则译成它，源为它则译回母语。
 */

import { useTranslation } from "react-i18next";
import { SelectBox } from "../../components/ui/SelectBox";
import { langLabelKey, TRANSLATE_TARGET_SETTING, useSettingOptions } from "../settings/language-options";

interface TranslateTargetSelectProps {
  /** 目标语言；`null` = 不翻译（只在给了 `noneLabel` 时有这一项）。 */
  value: string | null;
  onChange: (lang: string | null) => void;
  /** 给了就多一项「不翻译」。 */
  noneLabel?: string;
  disabled?: boolean;
  ariaLabel: string;
}

export function TranslateTargetSelect({
  value,
  onChange,
  noneLabel,
  disabled,
  ariaLabel,
}: TranslateTargetSelectProps) {
  const { t } = useTranslation("common");
  const options = useSettingOptions(TRANSLATE_TARGET_SETTING);
  return (
    <SelectBox
      className="luna-subtitle-target"
      value={value ?? ""}
      disabled={disabled}
      onChange={(event) => onChange(event.currentTarget.value || null)}
      ariaLabel={ariaLabel}
    >
      {noneLabel ? <option value="">{noneLabel}</option> : null}
      {options.map((lang) => (
        <option key={lang} value={lang}>
          {t(langLabelKey(lang))}
        </option>
      ))}
    </SelectBox>
  );
}
