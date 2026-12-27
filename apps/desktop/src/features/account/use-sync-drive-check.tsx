/**
 * 库（或要下载到的文件夹）在别的同步盘里时，开启 Lunarca 同步之前的风险说明（ADR-148 ⑨）。
 *
 * 在不在、是哪个盘由 Rust 判定（`sync_drive_of`），没带确认的请求 Rust 也会拒绝；这里只负责说清楚
 * 并收下那一次勾选。账户页开启、改为同步到当前账户、下载云端库的四个入口都走这里。
 */

import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { useConfirmChoice } from "../../components/ConfirmHost";
import { commands } from "../../ipc/bindings";

/** `clear` = 不在同步盘里；`accepted` = 看过说明、仍要继续；`change` = 换一个文件夹（只有下载有）。 */
export type SyncDriveAnswer = "clear" | "accepted" | "change" | "cancelled";

/** 给了 `vault` = 开启这个库的同步；不给 = 把云端库下载到 `path`。 */
export type SyncDriveCheck = (
  path: string,
  vault?: { name: string; display_path: string },
) => Promise<SyncDriveAnswer>;

export function useSyncDriveCheck(): SyncDriveCheck {
  const { t } = useTranslation("cloud");
  const choose = useConfirmChoice();
  return useCallback(
    async (path, vault) => {
      const drive = await commands.syncDriveOf(path);
      if (drive === null) return "clear";
      const choice = await choose({
        title: t(vault ? "sync.drive_risk.title" : "sync.drive_risk.title_folder", { drive }),
        content: (
          <div className="cloud-sync__body">
            <p className="cloud-sync__path" title={path}>
              {vault?.display_path ?? path}
            </p>
            <ul className="cloud-sync__points">
              <li>{t("sync.drive_risk.point_conflict")}</li>
              <li>{t("sync.drive_risk.point_overwrite")}</li>
            </ul>
            <p className="cloud-sync__notice" data-tone="warning">
              {vault
                ? t("sync.drive_risk.advice", { drive, name: vault.name })
                : t("sync.drive_risk.advice_folder", { drive })}
            </p>
          </div>
        ),
        acknowledge: t("sync.drive_risk.accept"),
        confirmLabel: t("sync.drive_risk.continue"),
        alternateLabel: vault ? "" : t("sync.drive_risk.change_folder"),
        destructive: false,
      });
      if (choice === null) return "cancelled";
      return choice === "alternate" ? "change" : "accepted";
    },
    [choose, t],
  );
}
