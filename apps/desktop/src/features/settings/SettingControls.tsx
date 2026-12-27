/**
 * 设置控件族：按注册表下发的**控件契约**（`SettingSpecDto.control`）分发渲染。
 *
 * 关键约定（ADR-003）：选项集合、取值范围、步长、单位、路径语义全部来自 Rust；本文件
 * 只负责「长什么样、怎么交互」。此前这里靠 `settingOptions(key)` 在前端硬编码了 20 余个
 * 键的选项表，与后端校验各说各话——那份表已删除。
 */

import { useEffect, useRef, useState } from "react";
import { useSettingDraft } from "./use-setting-draft";
import { cssVariables } from "../../lib/css-variables";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { SelectBox } from "../../components/ui/SelectBox";
import { useTranslation } from "react-i18next";
import {
  commands,
  type AudioInputDeviceDto,
  type SettingControlDto,
  type SettingSpecDto,
  type TextPreviewDto,
  type SettingValueDto,
} from "../../ipc/bindings";
import {
  FileIcon,
  FolderIcon,
} from "@lunarca/editor-core/Icon";
import { displayKey, DOUBLE_TAP_PREFIX, parseShortcutValue } from "@lunarca/editor-core/shortcut-display";
import { isModifierKey, isReservedEditingCombo, mainKeyOf } from "../../lib/shortcut-keys";
import { isImeKeyEvent } from "@lunarca/editor-core/ime-key-event";

/** 成功时返回 Rust 已归一化的权威值；失败为 null。 */
export type SetValue = (key: string, value: SettingValueDto) => Promise<SettingValueDto | null>;

export interface ControlProps {
  spec: SettingSpecDto;
  setValue: SetValue;
  /** 该项当前的写入错误（若有）——控件据此进入错误态（描边 + aria-invalid）。 */
  invalid?: boolean;
  /**
   * 清掉这一行的写入错误。用户重新开始录制时必须清：上一句判语讲的是一个没被采纳、界面上
   * 也看不到的组合，留在屏幕上就成了对着当前这个值的一句假话。
   */
  clearError?: () => void;
}

/** 字符串取值（非字符串型返回空串——类型由 Rust 保证，此处只做防御性读取）。 */
export function strValue(spec: SettingSpecDto | undefined): string {
  return spec?.current_value.kind === "str" ? spec.current_value.value : "";
}

function intValue(spec: SettingSpecDto): number {
  return spec.current_value.kind === "int" ? spec.current_value.value : 0;
}

/** 开关：原生 checkbox 的语义 + 可上手的开关观感（role=switch，键盘可达）。 */
function ToggleControl({ spec, setValue, invalid }: ControlProps) {
  const { t } = useTranslation("settings");
  const checked = spec.current_value.kind === "bool" && spec.current_value.value;
  return (
    <button
      type="button"
      role="switch"
      aria-label={t(spec.i18n_key)}
      aria-invalid={invalid}
      aria-checked={checked}
      className="luna-switch"
      onClick={() => {
        void setValue(spec.key, { kind: "bool", value: !checked });
      }}
    >
      <span className="luna-switch__track" aria-hidden="true">
        <span className="luna-switch__thumb" />
      </span>
    </button>
  );
}

/**
 * 选项标签解析：优先该项专属文案（`option.<key>.<value>`），回落语言表（`editor-core:lang.*`），
 * 再回落原始取值。语言型设置无需再维护一张"哪些键是语言"的名单（此前那张表本身就是债）。
 */
function useOptionLabel(spec: SettingSpecDto) {
  const { t } = useTranslation("settings");
  return (option: string): string => {
    const specific = t(`option.${spec.key}.${option}`, { defaultValue: "" });
    if (specific) return specific;
    const lang = t(`editor-core:lang.${option}`, { defaultValue: "" });
    return lang || option;
  };
}

/** 分段控件里此刻选不了的选项 → 差哪一步（置灰并悬停说明）。 */
export type BlockedOptions = Partial<Record<string, string>>;

function SelectControl({
  spec,
  setValue,
  options,
  style,
  invalid,
  blockedOptions,
}: ControlProps & { options: string[]; style: string; blockedOptions?: BlockedOptions }) {
  const { t } = useTranslation("settings");
  const label = useOptionLabel(spec);
  const current = strValue(spec);

  // 分段与下拉是同一个契约的两种形态，选哪种由注册表 `control.style` 声明（`SelectStyle`）：
  // 中英文标签长度不同，按字数猜会让同一项在两种语言下长成两种控件。
  if (style === "segmented") {
    return (
      <SegmentedControl
        label={t(spec.i18n_key)}
        value={current}
        options={options.map((option) => ({
          value: option,
          label: label(option),
          disabledReason: blockedOptions?.[option],
        }))}
        invalid={invalid}
        onChange={(value) => void setValue(spec.key, { kind: "str", value })}
      />
    );
  }

  return (
    <SelectBox
      className="luna-settings-field__select"
      ariaLabel={t(spec.i18n_key)}
      value={current}
      aria-invalid={invalid}
      onChange={(event) => {
        void setValue(spec.key, { kind: "str", value: event.target.value });
      }}
    >
      {options.map((option) => (
        <option key={option} value={option}>
          {label(option)}
        </option>
      ))}
    </SelectBox>
  );
}

/** 单位后缀（i18n；`none` 不显示）。 */
function useUnitLabel() {
  const { t } = useTranslation("settings");
  return (unit: string, count?: number): string => (unit === "none" ? "" : t(`unit.${unit}`, { count, defaultValue: "" }));
}

/** 整数：滑块（连续量）或步进器（精确计数），范围/步长/单位全由注册表声明。 */
function NumberControl({
  spec,
  setValue,
  invalid,
  min,
  max,
  step,
  unit,
  style,
}: ControlProps & {
  min: number;
  max: number;
  step: number;
  unit: string;
  style: string;
}) {
  const { t } = useTranslation("settings");
  const labelUnit = useUnitLabel();
  const current = intValue(spec);
  const { draft, setDraft, adopt, version } = useSettingDraft(current);
  const unitLabel = labelUnit(unit, draft);
  const commit = async () => {
    if (draft === current) return;
    const submittedVersion = version.current;
    const saved = await setValue(spec.key, { kind: "int", value: draft });
    if (saved?.kind === "int") adopt(saved.value, submittedVersion);
  };

  if (style === "slider") {
    return (
      <div className="luna-settings-number">
        <input
          type="range"
          aria-label={t(spec.i18n_key)}
          className="luna-range luna-settings-number__slider"
          min={min}
          max={max}
          step={step}
          value={draft}
          aria-valuetext={`${draft}${unitLabel}`}
          aria-invalid={invalid}
          style={cssVariables({
            "--range-fill": `${max > min ? ((draft - min) / (max - min)) * 100 : 0}%`,
          })}
          onChange={(event) => {
            setDraft(Number(event.target.value));
          }}
          // 拖动过程中只更新本地草稿，松手/键盘确认才落盘（避免一次拖拽写几十次配置文件）。
          onPointerUp={() => {
            void commit();
          }}
          onKeyUp={() => {
            void commit();
          }}
          onBlur={() => {
            void commit();
          }}
        />
        <output className="luna-settings-number__value">
          {draft}
          {unitLabel}
        </output>
      </div>
    );
  }

  return (
    <div className="luna-number-stepper">
      <input
        type="number"
        aria-label={t(spec.i18n_key)}
        className="luna-number-stepper__input"
        min={min}
        max={max}
        step={step}
        value={draft}
        aria-invalid={invalid}
        onChange={(event) => {
          setDraft(Number(event.target.value));
        }}
        onBlur={() => {
          // **不在前端把越界值夹回范围内**：什么值合法是注册表声明、Rust 裁决的事
          // （ADR-003）。此前这里 `clampToStep(draft, min, max, step)` 一钳，用户输的
          // 9999 就静默变成 200 落盘——既没人告诉他上限是多少，也让 Rust 那条完整的
          // `OutOfRange → SETTING_RANGE → error.range` 链**永远走不到**（红边与那句
          // 判语是死代码，真机 2026-09-10 复现）。照原样送出去，越界由行内红字如实说。
          void commit();
        }}
        onKeyDown={(event) => {
          if (event.key === "Enter" && !isImeKeyEvent(event)) {
            event.currentTarget.blur();
          }
        }}
      />
      {unitLabel ? <span className="luna-number-stepper__unit">{unitLabel}</span> : null}
    </div>
  );
}

/**
 * 文本设置的实时预览（注册表声明 `control.preview`，2026-10-08 C47）：边输入边问 Rust
 * 「这份模板会渲染成什么」，同一个渲染函数也是导出时用的那一个。预览是只读的——
 * 不写设置、不替用户校验；模板不合法时不显示预览，原因由写入那条路径就地说。
 */
function TextPreview({ preview, draft }: { preview: TextPreviewDto; draft: string }) {
  const { t } = useTranslation("settings");
  const [rendered, setRendered] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    switch (preview) {
      case "export_filename":
        void commands
          .previewExportFilename(draft, t("export.preview_sample_name"))
          .then((result) => {
            if (active) setRendered(result);
          });
        break;
    }
    return () => {
      active = false;
    };
  }, [preview, draft, t]);
  if (rendered === null) return null;
  return (
    <p className="luna-settings-field__preview" aria-live="polite">
      {t("export.preview", { name: rendered })}
    </p>
  );
}

function TextControl({ spec, setValue, invalid }: ControlProps) {
  const { t } = useTranslation("settings");
  const current = strValue(spec);
  const { draft, setDraft, adopt, version } = useSettingDraft(current);
  const preview = spec.control.kind === "text" ? spec.control.preview : null;
  const multiline = spec.control.kind === "text" && spec.control.multiline;
  const commit = () => {
    if (draft === current) return;
    const submittedVersion = version.current;
    void setValue(spec.key, { kind: "str", value: draft }).then((saved) => {
      if (saved?.kind === "str") adopt(saved.value, submittedVersion);
    });
  };
  // 一段话（注册表声明 `multiline`）：多行框，回车就是换行，离开时保存；字数上限由 Rust 判。
  if (multiline) {
    return (
      <textarea
        aria-label={t(spec.i18n_key)}
        className="luna-settings-field__textarea"
        rows={4}
        value={draft}
        aria-invalid={invalid}
        onChange={(event) => {
          setDraft(event.target.value);
        }}
        onBlur={commit}
      />
    );
  }
  const input = (
    <input
      type="text"
      aria-label={t(spec.i18n_key)}
      className="luna-settings-field__input"
      value={draft}
      aria-invalid={invalid}
      onChange={(event) => {
        setDraft(event.target.value);
      }}
      onBlur={() => {
        if (draft === current) return;
        const submittedVersion = version.current;
        void setValue(spec.key, { kind: "str", value: draft }).then((saved) => {
          // 只回显 Rust 返回的事实。尤其当规范化结果等于编辑前的 current 时，父组件的
          // `[current]` 不会变化，不能只靠 effect 把省略协议的草稿改回完整 URL。
          if (saved?.kind === "str") adopt(saved.value, submittedVersion);
        });
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter" && !isImeKeyEvent(event)) {
          event.currentTarget.blur();
        }
      }}
    />
  );
  if (preview === null) return input;
  return (
    <div className="luna-settings-text">
      {input}
      <TextPreview preview={preview} draft={draft} />
    </div>
  );
}

/**
 * 路径四态：
 * - `vault_root`：换库要**重新绑定**（建目录/挂媒体服务/装监听/重扫索引），故走 `select_vault`，
 *   而不是往设置里写一个字符串（那会留下"路径改了库没换"的半吊子状态）。
 * - `absolute_dir`：系统目录选择器 + 「用默认位置」清空。
 * - `absolute_file`：系统**文件**选择器（外部工具可执行文件）+ 「自动查找」清空。
 *   与 `absolute_dir` 分立是因为原生对话框不同类——目录选择器里选不中一个可执行文件。
 * - `vault_relative_dir`：库内相对路径文本框（绝对路径/`..` 由 Rust 拒绝并就地提示）。
 */
function PathControl({
  spec,
  setValue,
  invalid,
  pathKind,
  onVaultChanged,
}: ControlProps & { pathKind: string; onVaultChanged: () => void }) {
  const { t } = useTranslation("settings");
  const current = strValue(spec);

  if (pathKind === "vault_relative_dir") {
    return <TextControl spec={spec} setValue={setValue} invalid={invalid} />;
  }

  const browse = async () => {
    // 文件类走文件选择器：可执行文件在目录选择器里根本选不中。
    const picked =
      pathKind === "absolute_file" ? await commands.pickFile() : await commands.pickFolder(null);
    if (picked.status !== "ok" || !picked.data) return;
    if (pathKind === "vault_root") {
      const bound = await commands.selectVault(picked.data);
      if (bound.status === "ok") {
        onVaultChanged();
      }
      return;
    }
    await setValue(spec.key, { kind: "str", value: picked.data });
  };

  return (
    <div className="luna-settings-path">
      <span
        className="luna-settings-path__value"
        title={current || undefined}
        aria-invalid={invalid}
      >
        {current || t("path.unset")}
      </span>
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-settings-path__browse"
        onClick={() => {
          void browse();
        }}
      >
        {pathKind === "absolute_file" ? <FileIcon size={14} /> : <FolderIcon size={14} />}
        <span>{t("path.browse")}</span>
      </button>
      {(pathKind === "absolute_dir" || pathKind === "absolute_file") && current ? (
        <button
          type="button"
          className="luna-settings-field__reset"
          onClick={() => {
            void setValue(spec.key, { kind: "str", value: "" });
          }}
        >
          {/* 清空的含义随语义变：目录 = 回到默认位置，工具文件 = 回到自动查找。 */}
          {pathKind === "absolute_file" ? t("path.auto_detect") : t("path.use_default")}
        </button>
      ) : null}
    </div>
  );
}

/** 音频输入设备：候选来自系统枚举（空 = 跟随系统默认，PRD-09-040）。 */
function AudioInputDeviceControl({ spec, setValue }: ControlProps) {
  const { t } = useTranslation("settings");
  const [devices, setDevices] = useState<AudioInputDeviceDto[]>([]);
  const current = strValue(spec);

  useEffect(() => {
    void commands.listAudioInputDevices().then(setDevices);
  }, []);

  const known = devices.some((device) => device.name === current);

  return (
    <SelectBox
      className="luna-settings-field__select"
      ariaLabel={t(spec.i18n_key)}
      value={current}
      onChange={(event) => {
        void setValue(spec.key, { kind: "str", value: event.target.value });
      }}
    >
      <option value="">{t("recording.input_device_default")}</option>
      {/* 设备已拔出但设置仍指向它：保留该项并如实显示，不静默改写用户的选择。 */}
      {!known && current ? <option value={current}>{current}</option> : null}
      {devices.map((device) => (
        <option key={device.name} value={device.name}>
          {device.name}
        </option>
      ))}
    </SelectBox>
  );
}

/**
 * 快捷键控件：录制器 + 触发方式（按一次 / 双击）。
 *
 * 触发方式在录制时才出现，对任意快捷键都可选（全局键由 Rust 事件 tap 判双击，应用内键由命令
 * 注册表判）。已绑定的键点一下就改；未绑定时先选好、录到键后一并写入，不必写两次、重注册两次。
 * 保留编辑键（⌘C 等）只能双击，「按一次」禁用并说明理由。
 *
 * 录制约定与 macOS 系统设置 / Raycast 一致：Esc 取消并保留旧值，Delete / Backspace 清除，
 * 点到别处取消。录制期间全局键整体收起（`set_shortcut_capture`），出路全走 effect 清理。
 */
function ShortcutControl({ spec, setValue, invalid, clearError }: ControlProps) {
  const { t } = useTranslation("settings");
  const value = strValue(spec);
  const parsed = parseShortcutValue(value);
  const bound = parsed.parts.length > 0;
  const reserved = bound && isReservedEditingCombo(parsed.parts);
  const [pendingDoubleTap, setPendingDoubleTap] = useState(false);
  const doubleTap = bound ? parsed.doubleTap || reserved : pendingDoubleTap;
  const [isRecording, setIsRecording] = useState(false);
  /** 上一下按的是个认不出的键（死键 / 输入法处理中）——录制继续，只是换一句提示。 */
  const [unknownKey, setUnknownKey] = useState(false);
  const containerRef = useRef<HTMLDivElement>(null);
  const [recordingKeys, setRecordingKeys] = useState<{
    meta: boolean;
    ctrl: boolean;
    alt: boolean;
    shift: boolean;
    key: string;
  }>({ meta: false, ctrl: false, alt: false, shift: false, key: "" });

  useEffect(() => {
    if (!isRecording) return;

    // 录制期间先把全局键整体收起来：系统级热键与事件 tap 都不经过 webview，不收起的话
    // 按到已被占用的组合会当场唤起占用者。装回去挂在本 effect 的清理上，每条出路都会走到。
    void commands.setShortcutCapture(true);

    const handleKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      const key = e.key;
      const noModifiers = !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey;
      if (noModifiers && key === "Escape") {
        setIsRecording(false);
        return;
      }
      if (noModifiers && (key === "Backspace" || key === "Delete")) {
        void setValue(spec.key, { kind: "str", value: "" });
        setIsRecording(false);
        return;
      }

      const isModifier = isModifierKey(key);
      // 认不出的键（死键、输入法处理中的键、异形键盘的私有键）当场说认不出，不写进设置。
      const keyName = isModifier ? "" : (mainKeyOf(e) ?? "");
      if (!isModifier && !keyName) {
        setUnknownKey(true);
        return;
      }
      setUnknownKey(false);

      const state = {
        meta: e.metaKey,
        ctrl: e.ctrlKey,
        alt: e.altKey,
        shift: e.shiftKey,
        key: keyName,
      };
      setRecordingKeys(state);

      if (keyName) {
        const parts: string[] = [];
        if (state.meta || state.ctrl) parts.push("cmd_or_ctrl");
        if (state.shift) parts.push("shift");
        if (state.alt) parts.push("alt");
        parts.push(keyName);

        const combo = parts.join("+");
        const useDoubleTap = doubleTap || isReservedEditingCombo(parts);
        void setValue(spec.key, {
          kind: "str",
          value: useDoubleTap ? `${DOUBLE_TAP_PREFIX}${combo}` : combo,
        });
        setIsRecording(false);
      }
    };

    const handleClickOutside = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setIsRecording(false);
      }
    };

    window.addEventListener("keydown", handleKeyDown, true);
    window.addEventListener("mousedown", handleClickOutside);
    return () => {
      window.removeEventListener("keydown", handleKeyDown, true);
      window.removeEventListener("mousedown", handleClickOutside);
      void commands.setShortcutCapture(false);
    };
  }, [isRecording, spec.key, setValue, doubleTap]);

  const startRecording = () => {
    setUnknownKey(false);
    clearError?.();
    setRecordingKeys({
      meta: false,
      ctrl: false,
      alt: false,
      shift: false,
      key: "",
    });
    setIsRecording(true);
  };

  const selectMode = (next: boolean) => {
    if (next === doubleTap) return;
    if (!bound) {
      setPendingDoubleTap(next);
      return;
    }
    if (reserved && !next) return;
    const combo = parsed.parts.join("+");
    void setValue(spec.key, {
      kind: "str",
      value: next ? `${DOUBLE_TAP_PREFIX}${combo}` : combo,
    });
    setIsRecording(false);
  };

  const recordingParts: string[] = [];
  if (recordingKeys.meta || recordingKeys.ctrl) recordingParts.push("cmd_or_ctrl");
  if (recordingKeys.shift) recordingParts.push("shift");
  if (recordingKeys.alt) recordingParts.push("alt");
  if (recordingKeys.key) recordingParts.push(recordingKeys.key);
  const shownParts = isRecording ? recordingParts : parsed.parts;

  const modeOptions: Array<{ doubleTap: boolean; label: string; hint?: string }> = [
    {
      doubleTap: false,
      label: t("shortcuts.mode_single"),
      hint: reserved ? t("shortcuts.double_tap_locked") : undefined,
    },
    { doubleTap: true, label: t("shortcuts.mode_double"), hint: t("shortcuts.mode_double_hint") },
  ];

  return (
    <div className="luna-shortcut-control" ref={containerRef}>
      <div
        className="luna-shortcut-recorder"
        data-recording={isRecording || undefined}
        data-invalid={invalid}
        role="button"
        aria-label={t(spec.i18n_key)}
        tabIndex={isRecording ? -1 : 0}
        aria-live="polite"
        onClick={isRecording ? undefined : startRecording}
        onKeyDown={(e) => {
          if (!isRecording && (e.key === "Enter" || e.key === " ")) {
            e.preventDefault();
            startRecording();
          }
        }}
        title={isRecording ? t("shortcuts.recording_tip") : t("shortcuts.click_to_record")}
      >
        {shownParts.length > 0 ? (
          <div className="luna-shortcut-recorder__keys">
            {shownParts.map((part, idx) => (
              <kbd key={idx}>{displayKey(part)}</kbd>
            ))}
            {!isRecording && doubleTap ? (
              <span className="luna-shortcut-recorder__times" aria-label={t("shortcuts.mode_double")}>
                ×2
              </span>
            ) : null}
          </div>
        ) : isRecording ? (
          <span className="luna-shortcut-recorder__placeholder">
            {unknownKey ? t("shortcuts.unsupported_key") : t("shortcuts.press_keys")}
          </span>
        ) : (
          // 未绑定也是**一枚键帽**，不是一句斜体灰字：同一列里两种长相时，用户读到的
          // 不是"这一格是空的"，而是"这一行和别的行不是一个东西"（真机症状 ⑤）。
          // 虚线描边 + 常规字重把它与真键区分开，形状、行高与左缘则与真键完全一致。
          <kbd className="luna-shortcut-recorder__empty">{t("shortcuts.unbound")}</kbd>
        )}
      </div>
      {/* 触发方式只在改键时出现：平时那枚键帽上的 ×2 已经说清是不是双击。 */}
      {isRecording ? <div
        className="luna-segmented-control luna-shortcut-control__mode"
        role="radiogroup"
        aria-label={t("shortcuts.trigger_mode")}
      >
        {modeOptions.map((option) => {
          const selected = option.doubleTap === doubleTap;
          const disabled = reserved && !option.doubleTap;
          return (
            <button
              key={String(option.doubleTap)}
              type="button"
              role="radio"
              aria-checked={selected}
              tabIndex={selected ? 0 : -1}
              className="luna-segmented-control__item"
              data-active={selected}
              disabled={disabled}
              title={option.hint}
              onClick={() => selectMode(option.doubleTap)}
            >
              {option.label}
            </button>
          );
        })}
      </div> : null}
    </div>
  );
}

/** 控件分发：`control.kind` 是唯一判据（不再按 key 名硬编码分支）。 */
export function SettingControl({
  spec,
  setValue,
  invalid,
  clearError,
  onVaultChanged,
  blockedOptions,
}: ControlProps & { onVaultChanged: () => void; blockedOptions?: BlockedOptions }) {
  const control: SettingControlDto = spec.control;
  switch (control.kind) {
    case "toggle":
      return <ToggleControl spec={spec} setValue={setValue} invalid={invalid} />;
    case "select":
      return (
        <SelectControl
          spec={spec}
          setValue={setValue}
          invalid={invalid}
          options={control.options}
          style={control.style}
          blockedOptions={blockedOptions}
        />
      );
    case "number":
      return (
        <NumberControl
          spec={spec}
          setValue={setValue}
          invalid={invalid}
          min={control.min}
          max={control.max}
          step={control.step}
          unit={control.unit}
          style={control.style}
        />
      );
    case "path":
      return (
        <PathControl
          spec={spec}
          setValue={setValue}
          invalid={invalid}
          pathKind={control.path_kind}
          onVaultChanged={onVaultChanged}
        />
      );
    case "shortcut":
      return (
        <ShortcutControl
          spec={spec}
          setValue={setValue}
          invalid={invalid}
          clearError={clearError}
        />
      );
    case "model_assignment":
      // 模型分配槽由「AI 引擎 / 模型」面板独占（唯一写入口 `assign_model`），注册表把它们
      // 标为面板承载 → 不会渲染成设置行。契约仍要求穷尽处理这一支。
      return null;
    case "audio_input_device":
      return <AudioInputDeviceControl spec={spec} setValue={setValue} invalid={invalid} />;
    case "text":
      return <TextControl spec={spec} setValue={setValue} invalid={invalid} />;
    default:
      return null;
  }
}
