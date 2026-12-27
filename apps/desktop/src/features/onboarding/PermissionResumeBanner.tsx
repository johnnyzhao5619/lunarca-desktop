import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type TaskPermissionTarget } from "../../ipc/bindings";

function openFeature(target: TaskPermissionTarget) {
  switch (target) {
    case "recording":
    case "system_audio_recording":
      return commands.recordingShowAudioPreparation();
    case "voice_input":
      return commands.voiceInputShowHud("current");
    case "replace_translation":
    case "screenshot_translation":
      return commands.popupShowInput("");
  }
}

export function PermissionResumeBanner() {
  const { t } = useTranslation("onboarding");
  const [target, setTarget] = useState<TaskPermissionTarget | null>(null);
  const [failed, setFailed] = useState(false);
  const busy = useRef(false);

  useEffect(() => {
    let current = true;
    void commands.pendingTaskPermissionRecovery().then((pending) => {
      if (current) setTarget(pending);
    }).catch(() => {});
    return () => { current = false; };
  }, []);

  if (!target) return null;
  const selected = target;
  const title = t(`permission_resume.${selected}`);

  async function handle(resume: boolean) {
    if (busy.current) return;
    busy.current = true;
    setFailed(false);
    try {
      if (resume) {
        const result = await openFeature(selected);
        if (result.status === "error") {
          setFailed(true);
          return;
        }
      }
      await commands.clearTaskPermissionRecovery(selected);
      setTarget(null);
    } catch {
      setFailed(true);
    } finally {
      busy.current = false;
    }
  }

  return (
    <section className="luna-permission-resume" aria-label={title}>
      <strong>{title}</strong>
      {failed && <span role="alert">{t("permission_resume.failed")}</span>}
      <div className="luna-permission-resume__actions">
        <button type="button" className="luna-btn luna-btn--secondary" onClick={() => void handle(false)}>
          {t("permission_resume.dismiss")}
        </button>
        <button type="button" className="luna-btn luna-btn--primary" onClick={() => void handle(true)}>
          {t("permission_resume.open")}
        </button>
      </div>
    </section>
  );
}
