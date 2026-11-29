import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type PermissionKind, type PermissionStatus, type TaskPermissionTarget } from "../../ipc/bindings";

type RecoverablePermission = Extract<PermissionKind, "microphone" | "accessibility" | "screen_recording">;

export function PermissionRecovery({ kind, resumeTarget, showReady = true, onRefresh }: {
  kind: RecoverablePermission;
  resumeTarget?: TaskPermissionTarget;
  showReady?: boolean;
  onRefresh?: () => void;
}) {
  const { t } = useTranslation("onboarding");
  const [status, setStatus] = useState<PermissionStatus | null>(null);
  const [revision, setRevision] = useState(0);
  const [requestPending, setRequestPending] = useState(false);

  useEffect(() => {
    let current = true;
    let checkNumber = 0;
    const check = () => {
      const number = ++checkNumber;
      void commands.checkPermission(kind).then((report) => {
        if (!current || number !== checkNumber) return;
        setStatus(report.status);
        if (report.status === "granted" && resumeTarget) {
          void commands.clearTaskPermissionRecovery(resumeTarget);
        }
      }).catch(() => {});
    };
    check();
    window.addEventListener("focus", check);
    return () => {
      current = false;
      window.removeEventListener("focus", check);
    };
  }, [kind, resumeTarget, revision]);

  async function requestAccess() {
    setRequestPending(true);
    try {
      await commands.requestPermission(kind);
    } finally {
      setRequestPending(false);
      recheck();
    }
  }

  function recheck() {
    setRevision((current) => current + 1);
    onRefresh?.();
  }

  const openSettings = () => resumeTarget
    ? commands.openTaskPermissionSettings(resumeTarget)
    : commands.openPermissionSettings(kind);

  if (!status || status === "unsupported" || (!showReady && status === "granted")) return null;
  return (
    <div className="luna-permission-recovery" role="group" aria-label={t(`permission_recovery.${kind}.settings`)} data-no-drag>
      <p role="status">
        {t(status === "granted" ? "permission_recovery.ready" : `permission_recovery.${kind}.purpose`)}
      </p>
      {status !== "granted" && (
        <div className="luna-permission-recovery__actions">
          {status === "not_determined" && kind === "microphone" && (
            <button type="button" className="luna-btn luna-btn--secondary"
              disabled={requestPending}
              onClick={() => void requestAccess().catch(() => {})}>
              {t("permission_recovery.request_microphone")}
            </button>
          )}
          <button type="button" className="luna-btn luna-btn--secondary"
            onClick={() => void openSettings()}>
            {t(`permission_recovery.${kind}.settings`)}
          </button>
          {onRefresh && status === "denied" && (
            <button type="button" className="luna-btn luna-btn--secondary" onClick={recheck}>
              {t("permission_recovery.recheck")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
