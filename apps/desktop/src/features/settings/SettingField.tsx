import { useContext, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { commands, type SettingSpecDto } from "../../ipc/bindings";
import { ArrowClockwiseIcon, CheckIcon, ClockIcon, CopyIcon } from "@lunarca/editor-core/Icon";
import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { useContextMenu } from "../../components/ContextMenuHost";
import { buildMenu, separator } from "../../lib/context-menu";
import { SettingControl, type BlockedOptions, type SetValue } from "./SettingControls";
import { settingErrorText, settingRange, shortcutDiagnosticKey, shortcutDiagnosticNeedsAccessibility } from "./settings-errors";
import { SettingsFieldContext } from "./settings-field-context";
import type { SettingsController } from "./use-settings-controller";
import { goTo } from "../../lib/navigate";

/**
 * 一行设置：名称、控件，以及确有必要时常显的一句说明（注册表里没有说明文案的就没有这一句）。
 * `desc` 由面板按运行时状态给，替换注册表那一句。
 */
export function SettingField({
  spec,
  controller,
  showPage,
  setValue,
  desc,
  disabled,
  blockedOptions,
  panel = false,
}: {
  spec: SettingSpecDto;
  controller?: SettingsController;
  setValue?: SetValue;
  desc?: string;
  disabled?: boolean;
  blockedOptions?: BlockedOptions;
  panel?: boolean;
  /** 搜索结果里标注该项属于哪一页（否则命中一堆同名开关分不清出处）。 */
  showPage?: boolean;
}) {
  const { t } = useTranslation("settings");
  const contextMenu = useContextMenu();
  const inheritedController = useContext(SettingsFieldContext);
  const feedback = controller ?? inheritedController;
  const error = feedback?.errors[spec.key];
  const pending = feedback?.pendingKeys[spec.key] ?? false;
  const diagnostic = feedback?.diagnostics[spec.key];
  const { modified } = spec;
  const description = desc ?? t(spec.desc_i18n_key, { defaultValue: "" });

  const errorText = error ? settingErrorText(error, t, settingRange(spec)) : null;

  /**
   * 设置行右键（PRD-07-059）：恢复默认 + 把 key/值抄走。
   */
  function openFieldMenu(event: ReactMouseEvent) {
    contextMenu.open(
      event,
      buildMenu([
        {
          kind: "action",
          id: "reset",
          label: t("action.reset"),
          icon: <ArrowClockwiseIcon size={13} />,
          disabled: !modified || !feedback || !spec.resettable || pending,
          onSelect: () => {
            void feedback?.reset(spec.key);
          },
        },
        separator("copy"),
        {
          kind: "action",
          id: "copyKey",
          label: t("action.copy_key"),
          icon: <CopyIcon size={13} />,
          onSelect: () => {
            void commands.popupCopy(spec.key);
          },
        },
        {
          kind: "action",
          id: "copyValue",
          label: t("action.copy_value"),
          icon: <CopyIcon size={13} />,
          onSelect: () => {
            void commands.popupCopy(String(spec.current_value.value));
          },
        },
      ]),
    );
  }

  // 有序列表需要整行宽度，行尾动作仍保留在首行。
  const conflictRoute = spec.shortcut_conflict?.route ?? null;
  const Root = panel ? "fieldset" : "li";
  return (
    <Root
      className={panel ? "luna-settings-field luna-settings-field--group" : "luna-settings-field"}
      disabled={panel ? disabled : undefined}
      data-disabled={disabled}
      data-setting-key={spec.key}
      tabIndex={-1}
      onContextMenu={openFieldMenu}
    >
      <div className="luna-settings-field__label">
        <span className="luna-settings-field__title">
          {t(spec.i18n_key)}
          {showPage && spec.page ? (
            <span className="luna-settings-field__chip">{t(`group.${spec.page}`)}</span>
          ) : null}
          {spec.requires_restart ? (
            <span className="luna-settings-field__restart">{t("action.restart_required")}</span>
          ) : null}
        </span>
        {description ? <p className="luna-settings-field__desc">{description}</p> : null}
        {diagnostic ? (
          <p className="luna-settings-field__warning">
            {t(shortcutDiagnosticKey(diagnostic.code))}
            {shortcutDiagnosticNeedsAccessibility(diagnostic.code) ? (
              <button
                type="button"
                className="luna-btn luna-btn--secondary luna-settings-field__warning-action"
                onClick={() => {
                  void commands.requestPermission("accessibility");
                }}
              >
                {t("shortcuts.grant_accessibility")}
              </button>
            ) : null}
            {diagnostic.fallback ? (
              <span>{t("shortcuts.fallback", { shortcut: formatShortcut(diagnostic.fallback) })}</span>
            ) : null}
          </p>
        ) : null}
        {/* 早已存在的撞键（W3b）：改键时的冲突当场被拒，这里说的是升级加了新默认键、或配置
            是手改的情形。判定在 Rust（与改键同一判据），前端只把那一项的 key 翻成名字。 */}
        {spec.shortcut_conflict ? (
          <p className="luna-settings-field__warning">
            {t("shortcuts.existing_conflict", {
              other: t(spec.shortcut_conflict.key, { defaultValue: spec.shortcut_conflict.key }),
            })}
            {conflictRoute ? (
              <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                onClick={() => goTo(conflictRoute)}>
                {t("shortcuts.view_conflict")}
              </button>
            ) : null}
          </p>
        ) : null}
        {errorText ? (
          <p className="luna-field-error" role="alert">
            {errorText}
          </p>
        ) : null}
      </div>
      <fieldset className="luna-settings-field__control" disabled={pending || disabled} aria-busy={pending}>
        <SettingControl
          key={feedback?.resetEpochs[spec.key] ?? 0}
          spec={spec}
          setValue={setValue ?? feedback!.setValue}
          invalid={Boolean(error)}
          blockedOptions={blockedOptions}
          clearError={() => feedback?.clearError(spec.key)}
          onVaultChanged={() => {
            void feedback?.refresh();
          }}
        />
      </fieldset>
      <div className="luna-settings-field__action">
        {pending ? <span className="luna-settings-field__saved" data-state="pending" role="status" title={t("action.saving")}>
          <ClockIcon size={16} /><span className="luna-visually-hidden">{t("action.saving")}</span>
        </span> : feedback?.savedKeys[spec.key] ? (
          <span className="luna-settings-field__saved" role="status" title={t("action.saved")}>
            <CheckIcon size={16} />
          </span>
        ) : modified && feedback && spec.resettable ? (
          <button
            type="button"
            className="luna-settings-field__reset"
            title={t("action.reset_hint")}
            aria-label={t("action.reset")}
            disabled={pending || disabled || !spec.resettable}
            onClick={() => {
              void feedback?.reset(spec.key);
            }}
          >
            <ArrowClockwiseIcon size={16} />
          </button>
        ) : null}
      </div>
    </Root>
  );
}
