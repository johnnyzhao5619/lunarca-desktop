/**
 * 隐私与数据页「系统权限」（PRD-09-022）：Lunarca 要的三样各允没允许；没允许的一按去开。
 * 只有 Mac 有——别的系统不按应用管这三样。
 */
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { commands, type PermissionStatus } from "../../ipc/bindings";
import { ActionRow } from "./ActionRow";

const KINDS = ["microphone", "accessibility", "screen_recording"] as const;
type Kind = (typeof KINDS)[number];

export function PermissionRows() {
  const { t } = useTranslation("settings");
  const [statuses, setStatuses] = useState<Partial<Record<Kind, PermissionStatus>>>({});

  useEffect(() => {
    let current = true;
    const check = () => {
      for (const kind of KINDS) {
        void commands
          .checkPermission(kind)
          .then((report) => current && setStatuses((known) => ({ ...known, [kind]: report.status })))
          .catch(() => {});
      }
    };
    check();
    // 去系统设置里改完，回来就换。
    window.addEventListener("focus", check);
    return () => {
      current = false;
      window.removeEventListener("focus", check);
    };
  }, []);

  /** 拒绝过麦克风的，系统不再弹框，只能去设置里改；其余由 Rust 先登记进名单再打开那一页。 */
  const open = (kind: Kind) =>
    void (kind === "microphone" && statuses.microphone === "denied"
      ? commands.openPermissionSettings(kind)
      : commands.requestPermission(kind));

  return (
    <ul className="luna-settings-group__items">
      {KINDS.map((kind) => {
        const title = t(`permissions.${kind}.title`);
        const status = statuses[kind];
        return (
          <ActionRow key={kind} title={title} desc={t(`permissions.${kind}.desc`)}>
            {status === "granted" ? (
              <span className="luna-settings-panel__row-value">{t("permissions.granted")}</span>
            ) : status ? (
              <button
                type="button"
                className="luna-btn luna-btn--secondary luna-btn--sm"
                aria-label={t("permissions.open_named", { name: title })}
                onClick={() => open(kind)}
              >
                {t("shortcuts.grant_accessibility")}
              </button>
            ) : null}
          </ActionRow>
        );
      })}
    </ul>
  );
}
