/**
 * 一次导入几个音视频时，逐个文件选语言、译文与本机转写模型（PRD-05-003 单文件覆盖）。
 *
 * 哪些算音视频、默认值是什么、有哪些模型可选都由 Rust 给（`media_import_options`）；这里改完
 * 原样交回去。Rust 不给模型（转写此刻不在本机做）就没有模型这一栏。只有一个音视频时不问：
 * 它跟随设置。
 */

import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { useConfirm } from "../../components/ConfirmHost";
import { SelectBox } from "../../components/ui/SelectBox";
import { i18n } from "../../i18n/i18n";
import { commands, type AsrModelChoiceDto, type MediaImportOptionDto, type MediaImportOptionsDto } from "../../ipc/bindings";
import { langLabelKey, TRANSLATE_TARGET_SETTING, useSettingOptions } from "../settings/language-options";

/** 「全部」那一行在各文件取值不一时显示的空档。 */
const MIXED = "mixed";

/** 系统给的绝对路径里的文件名（Windows 的分隔符是反斜杠）。 */
export function pickedName(path: string): string {
  return path.split(/[\\/]/u).pop() ?? path;
}

/** 要逐个问的那几个音视频，带默认参数与可选的模型；`null` = 不到两个，跟随设置、不问。 */
export async function perFileOptions(paths: string[]): Promise<MediaImportOptionsDto | null> {
  if (paths.length < 2) return null;
  const found = await commands.mediaImportOptions(paths);
  return found.files.length < 2 ? null : found;
}

/** 选好的逐文件参数；`null` = 用户取消了这次导入。 */
export function useMediaImportOptions(): (paths: string[]) => Promise<MediaImportOptionDto[] | null> {
  const ask = useConfirm();
  return useCallback(
    async (paths) => {
      const perFile = await perFileOptions(paths);
      if (perFile === null) return [];
      let options = perFile.files;
      const confirmed = await ask({
        title: i18n.t("transcribe:importOptions.title", { count: options.length }),
        content: <MediaImportOptions initial={options} models={perFile.asr_models} onChange={(next) => (options = next)} />,
        confirmLabel: i18n.t("transcribe:importOptions.start"),
        destructive: false,
      });
      return confirmed ? options : null;
    },
    [ask],
  );
}

export function MediaImportOptions({
  initial,
  models,
  onChange,
}: {
  initial: MediaImportOptionDto[];
  models: AsrModelChoiceDto[];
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

  /** `target` 空串 = 不翻译；`model` 空串 = 跟随设置。 */
  function row(name: string, path: string | null, lang: string, target: string, model: string) {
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
        {models.length > 0 && (
          <SelectBox
            size="sm"
            ariaLabel={t("importOptions.modelOf", { name })}
            value={model}
            onChange={(event) => change(path, { asr_model: event.currentTarget.value || null })}
          >
            {model === MIXED && <option value={MIXED} disabled />}
            <option value="">{t("importOptions.followSettingModel")}</option>
            {models.map((choice) => (
              <option key={choice.id} value={choice.id}>
                {choice.name}
              </option>
            ))}
          </SelectBox>
        )}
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
        shared(options.map((option) => option.asr_model ?? "")),
      )}
      {options.map((option) =>
        row(
          pickedName(option.path),
          option.path,
          option.lang,
          option.translate_to ?? "",
          option.asr_model ?? "",
        ),
      )}
    </ul>
  );
}
