/**
 * 关于与更新（PRD-09-051，TDD-13 §5；客户端分发 D2）：当前版本、检查更新、发布说明、下载并安装。
 *
 * 判定全在 Rust：严格本地拦不拦、验签、下载安装与重启都不在前端（ADR-003）。这里只发命令、按返回的
 * 结果与稳定错误码显示文字。检查更新是 opt-in 联网：缺省仅手动，要不要启动时检查由同页「自动检查更新」决定。
 */
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { commands, type AppReleaseDto } from "../../ipc/bindings";
import { ActionRow } from "./ActionRow";
import { RESTART_BLOCK_CODES } from "./restart-block-codes";

/** Rust 侧会回的稳定错误码（按小写比对）；不在其中的一律显示「没有完成」。 */
export const RELEASE_ERROR_CODES = [
  "strict_local_blocked",
  "update_unavailable",
  "update_check_failed",
  "no_pending_update",
  "update_install_failed",
  ...RESTART_BLOCK_CODES,
] as const;

type ReleaseErrorCode = (typeof RELEASE_ERROR_CODES)[number] | "unknown";

type Phase =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "latest" }
  | { kind: "available"; release: AppReleaseDto }
  | { kind: "installing"; release: AppReleaseDto }
  | { kind: "error"; code: ReleaseErrorCode; release: AppReleaseDto | null };

export function releaseErrorCode(raw: unknown): ReleaseErrorCode {
  const code = String(raw).toLowerCase();
  return (RELEASE_ERROR_CODES as readonly string[]).includes(code)
    ? (code as ReleaseErrorCode)
    : "unknown";
}

export function AppReleasePanel() {
  const { t } = useTranslation("settings");
  const [version, setVersion] = useState<string | null>(null);
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  useEffect(() => {
    let disposed = false;
    void commands
      .appInfo()
      .then((info) => {
        if (!disposed) setVersion(info.version);
      })
      .catch(() => {
        // 应用正在退出时 IPC 可能已不可用；只读信息取不到就不显示版本号。
      });
    return () => {
      disposed = true;
    };
  }, []);

  const check = async () => {
    setPhase({ kind: "checking" });
    const result = await commands.appReleaseCheck();
    if (result.status === "error") {
      setPhase({ kind: "error", code: releaseErrorCode(result.error), release: null });
    } else if (result.data === null) {
      setPhase({ kind: "latest" });
    } else {
      setPhase({ kind: "available", release: result.data });
    }
  };

  const install = async (release: AppReleaseDto) => {
    setPhase({ kind: "installing", release });
    // 成功时 Rust 保存、装好就重启应用，这里等不到返回；只有失败会回来，这一版留着可以再点一次。
    const result = await commands.appReleaseInstall();
    if (result.status === "error") {
      setPhase({ kind: "error", code: releaseErrorCode(result.error), release });
    }
  };

  const busy = phase.kind === "checking" || phase.kind === "installing";
  const release =
    phase.kind === "available" || phase.kind === "installing" || phase.kind === "error" ? phase.release : null;

  return (
    <ul className="luna-settings-group__items">
      <ActionRow
        title={
          version === null ? (
            t("app_release.name")
          ) : (
            // 版本号可点：反馈问题时要的是这一串。
            <button
              type="button"
              className="luna-settings-about__version"
              title={t("app_release.copy_version")}
              onClick={() => void commands.popupCopy(version)}
            >
              {t("app_release.version", { version })}
            </button>
          )
        }
        below={
          <>
            {phase.kind === "latest" ? (
              <p className="luna-settings-field__desc" role="status">
                {t("app_release.up_to_date")}
              </p>
            ) : null}
            {phase.kind === "error" ? (
              <p className="luna-field-error" role="alert">
                {t(`app_release.error.${phase.code}`)}
              </p>
            ) : null}
            {release !== null ? (
              <div className="luna-settings-field__desc">
                <p>{t("app_release.available", { version: release.version })}</p>
                {(release.notes ?? "")
                  .split("\n")
                  .filter((line) => line.trim() !== "")
                  .map((line, index) => (
                    <p key={index}>{line}</p>
                  ))}
              </div>
            ) : null}
          </>
        }
      >
        {release !== null ? (
          <button
            type="button"
            className="luna-btn luna-btn--primary"
            disabled={busy}
            onClick={() => void install(release)}
          >
            {phase.kind === "installing" ? t("app_release.installing") : t("app_release.install")}
          </button>
        ) : (
          <button
            type="button"
            className="luna-btn luna-btn--secondary"
            disabled={busy}
            onClick={() => void check()}
          >
            {phase.kind === "checking" ? t("app_release.checking") : t("app_release.check")}
          </button>
        )}
      </ActionRow>
    </ul>
  );
}
