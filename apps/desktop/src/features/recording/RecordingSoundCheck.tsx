import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { PermissionRecovery } from "../../components/ui/PermissionRecovery";
import { commands, type PermissionStatus, type SoundCheckOutcome, type SystemAudioPreparation } from "../../ipc/bindings";

type SoundCheckTrack = "microphone" | "system";

export function RecordingSoundCheck({ microphone, systemAudio, onBusy, onRefresh }: {
  microphone?: PermissionStatus;
  systemAudio?: SystemAudioPreparation;
  onBusy: (busy: boolean) => void;
  onRefresh: () => void;
}) {
  const { t } = useTranslation("recording");
  const [active, setActive] = useState<SoundCheckTrack | null>(null);
  const [results, setResults] = useState<Partial<Record<SoundCheckTrack, SoundCheckOutcome>>>({});
  const running = useRef(false);

  useEffect(() => () => {
    if (running.current) void commands.recordingCancelSoundCheck();
  }, []);

  async function check(track: SoundCheckTrack) {
    if (running.current) return;
    running.current = true;
    setActive(track);
    onBusy(true);
    try {
      const result = await commands.recordingCheckSound(track === "system");
      const outcome = result.status === "ok" ? result.data : "unavailable";
      setResults((current) => ({ ...current, [track]: outcome }));
      onRefresh();
    } catch {
      setResults((current) => ({ ...current, [track]: "unavailable" }));
    } finally {
      running.current = false;
      setActive(null);
      onBusy(false);
    }
  }

  const tracks: SoundCheckTrack[] = systemAudio === "unsupported" ? ["microphone"] : ["microphone", "system"];
  const microphoneNeedsPermission = microphone === "denied" || microphone === "not_determined";
  return (
    <div id="recording-sound-check" className="luna-rec-hud__sound-check-panel" role="group" aria-label={t("sound_check.title")}>
      <p className="luna-rec-hud__sound-check-description">{t("sound_check.description")}</p>
      {systemAudio === "needs_check" && (
        <p className="luna-rec-hud__sound-check-description">{t("sound_check.system_test_hint")}</p>
      )}
      {tracks.map((track) => (
        <div key={track} className="luna-rec-hud__sound-check-row">
          <button type="button" className="luna-btn luna-btn--secondary"
            disabled={active !== null || (track === "microphone" && microphoneNeedsPermission)}
            onClick={() => void check(track)}>
            {t(`sound_check.${track}`)}
          </button>
          <span className="luna-rec-hud__sound-check-status" role="status">
            {active === track
              ? t(`sound_check.listening_${track}`)
              : results[track] && t(`sound_check.result.${results[track]}`)}
          </span>
        </div>
      ))}
      {active === null &&
        <PermissionRecovery kind="microphone" resumeTarget="recording" showReady={false} onRefresh={onRefresh} />}
      {active && (
        <div className="luna-rec-hud__sound-check-row">
          <button type="button" className="luna-btn luna-btn--secondary"
          onClick={() => void commands.recordingCancelSoundCheck()}>
            {t("sound_check.stop")}
          </button>
        </div>
      )}
      {active === null && tracks.includes("system") &&
        (results.system === "unavailable" || results.system === "no_signal") && (
          <div className="luna-rec-hud__sound-check-row">
            <button type="button" className="luna-btn luna-btn--secondary"
              onClick={() => void commands.openTaskPermissionSettings("system_audio_recording")}>
              {t("sound_check.system_settings")}
            </button>
          </div>
        )}
    </div>
  );
}
