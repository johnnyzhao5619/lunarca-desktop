/**
 * 一次导入几个音视频时，逐个文件选语言与译文（PRD-05-003 单文件覆盖）。
 *
 * 哪些算音视频、默认值是什么都由 Rust 给（`media_import_options`）；这里改完原样交回去。
 * 只有一个音视频时不问：它跟随设置。
 */

import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { useConfirm } from "../../components/ConfirmHost";
import { SelectBox } from "../../components/ui/SelectBox";
import { i18n } from "../../i18n/i18n";
import { commands, type MediaImportOptionDto } from "../../ipc/bindings";
import { langLabelKey, TRANSLATE_TARGET_SETTING, useSettingOptions } from "../settings/language-options";

/** 「全部」那一行在各文件取值不一时显示的空档。 */
const MIXED = "mixed";

/** 选好的逐文件参数；`null` = 用户取消了这次导入。 */
export function useMediaImportOptions(): (paths: string[]) => Promise<MediaImportOptionDto[] | null> {
  const ask = useConfirm();
  return useCallback(
    async (paths) => {
      if (paths.length < 2) return [];
      let options = await commands.mediaImportOptions(paths);
      if (options.length < 2) return [];
      const confirmed = await ask({
        title: i18n.t("transcribe:importOptions.title", { count: options.length }),
        content: <MediaImportOptions initial={options} onChange={(next) => (options = next)} />,
        confirmLabel: i18n.t("transcribe:importOptions.start"),
        destructive: false,
      });
      return confirmed ? options : null;
    },
    [ask],
  );
}

function MediaImportOptions({
  initial,
  onChange,
}: {
  initial: MediaImportOptionDto[];
  onChange: (next: MediaImportOptionDto[]) => void;
}) {
  const { t } = useTranslation("transcribe");
  const [options, setOptions] = useState(initial);
  const langs = useSettingOptions("transcribe.lang");
  const targets = useSettingOptions(TRANSLATE_TARGET_SETTING);

  /** `path` 为 `null` = 整批一起改。 */
  function change(path: string | null, patch: Partial<MediaImportOptionDto>) {
    const next = options.map((option) =>
      path === null || option.path === path ? { ...option, ...patch } : option,
    );
    setOptions(next);
    onChange(next);
  }

  function shared(values: string[]): string {
    return values.every((value) => value === values[0]) ? (values[0] ?? MIXED) : MIXED;
  }

  /** `target` 空串 = 不翻译。 */
  function row(name: string, path: string | null, lang: string, target: string) {
    return (
      <li key={path ?? ""} className="luna-import-options__row">
        <span className="luna-import-options__name" title={path ?? undefined}>
          {name}
        </span>
        <SelectBox
          size="sm"
          ariaLabel={t("importOptions.langOf", { name })}
          value={lang}
          onChange={(event) => change(path, { lang: event.currentTarget.value })}
        >
          {lang === MIXED && <option value={MIXED} disabled />}
          {langs.map((code) => (
            <option key={code} value={code}>
              {t(langLabelKey(code))}
            </option>
          ))}
        </SelectBox>
        <SelectBox
          size="sm"
          ariaLabel={t("importOptions.targetOf", { name })}
          value={target}
          onChange={(event) => change(path, { translate_to: event.currentTarget.value || null })}
        >
          {target === MIXED && <option value={MIXED} disabled />}
          <option value="">{t("importOptions.noTranslation")}</option>
          {targets.map((code) => (
            <option key={code} value={code}>
              {t("importOptions.translateTo", { lang: t(langLabelKey(code)) })}
            </option>
          ))}
        </SelectBox>
      </li>
    );
  }

  return (
    <ul className="luna-import-options">
      {row(
        t("importOptions.all"),
        null,
        shared(options.map((option) => option.lang)),
        shared(options.map((option) => option.translate_to ?? "")),
      )}
      {options.map((option) =>
        row(
          option.path.split(/[\\/]/u).pop() ?? option.path,
          option.path,
          option.lang,
          option.translate_to ?? "",
        ),
      )}
    </ul>
  );
}
