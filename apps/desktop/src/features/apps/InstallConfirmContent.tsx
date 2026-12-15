/**
 * 安装 / 修复确认框的正文（ADR-168 ③，对标 Chrome「添加扩展程序」）：「它可以：」逐条权限，
 * 要下载的东西合成一行写总大小与来源，本机已有的说一句「直接使用」。不点名组件——名字、版本与
 * 许可证在「开源组件与许可证」页（ADR-168 ⑤）。修复不重列权限（装的时候已经确认过）。应用声明的
 * 可选项逐项给一个默认勾选的复选框，取消勾选的交回 `app_install`。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { AppPermissionDto } from "../../ipc/bindings";

export interface InstallConfirmContentProps {
  permissions: readonly AppPermissionDto[];
  /** 清单声明的另列条目（外发与保存的数据、接收方、供应商留存例外；i18n 键）。 */
  notes: readonly string[];
  /** 要下载的总大小（已格式化）；不用下载为 `null`。 */
  downloadSize: string | null;
  /** 有组件用的是本机已有的那一份。 */
  usesExisting: boolean;
  /** 可以取消勾选的项（文案已译好）；默认全部勾选。 */
  options: readonly { id: string; label: string }[];
  onOption: (id: string, on: boolean) => void;
}

export function InstallConfirmContent({
  permissions,
  notes,
  downloadSize,
  usesExisting,
  options,
  onOption,
}: InstallConfirmContentProps) {
  const { t } = useTranslation("workspace");
  const [off, setOff] = useState<readonly string[]>([]);
  return (
    <div className="luna-apps__confirm">
      {permissions.length > 0 ? (
        <>
          <p className="luna-apps__confirm-lead">{t("apps.install.canLead")}</p>
          <ul className="luna-apps__confirm-list" aria-label={t("apps.install.canLead")}>
            {permissions.map((kind) => (
              <li key={kind}>{t(`apps.can.${kind}`)}</li>
            ))}
          </ul>
        </>
      ) : null}
      {notes.map((note) => (
        <p key={note}>{t(note)}</p>
      ))}
      {downloadSize !== null ? <p>{t("apps.install.downloads", { size: downloadSize })}</p> : null}
      {usesExisting ? <p>{t("apps.install.usesExisting")}</p> : null}
      {options.map((option) => (
        <label key={option.id} className="luna-apps__confirm-option">
          <input
            type="checkbox"
            checked={!off.includes(option.id)}
            onChange={(event) => {
              const on = event.currentTarget.checked;
              setOff((current) => (on ? current.filter((id) => id !== option.id) : [...current, option.id]));
              onOption(option.id, on);
            }}
          />
          <span>{option.label}</span>
        </label>
      ))}
      <p className="luna-apps__note">{t("apps.install.note")}</p>
    </div>
  );
}
