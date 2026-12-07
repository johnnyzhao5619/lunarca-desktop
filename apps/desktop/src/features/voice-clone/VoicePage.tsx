/**
 * 「我的声音」页（PRD-22-058，TDD-18 §6.7）：从会议分身首页进入的二级页——声音状态与录制时间、试听、
 * 语速、重新录制、删除，以及数据去向（接收方、地区与留存例外）。
 *
 * 声音的状态、替换在途与否都来自 `voice_clone://state`；重新录制提交时带 `replaces` 由 Rust 定，新声音
 * 可用之前旧声音照常试听与使用；删除后 Rust 把空间切回向导（ADR-003）。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useConfirm } from "../../components/ConfirmHost";
import { commands, type VoiceCloneStateChanged } from "../../ipc/bindings";
import { formatInstant } from "../../lib/format-datetime";
import { PreviewPanel, usePreview } from "./preview";
import { ProgressCard, TrainingPanel } from "./TrainingPanel";

export function VoicePage({
  state,
  onDirtyChange,
}: {
  state: VoiceCloneStateChanged;
  onDirtyChange: (dirty: boolean) => void;
}) {
  const { t, i18n } = useTranslation("workspace");
  const confirm = useConfirm();
  const preview = usePreview();
  const [rerecording, setRerecording] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const voice = state.voice;
  const replacement = state.replacement;

  if (voice === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>;
  }

  const trackDirty = (next: boolean) => {
    setDirty(next);
    onDirtyChange(next);
  };

  const cancelRerecord = async () => {
    if (dirty) {
      const ok = await confirm({
        title: t("voiceClone.record.leave.title"),
        description: t("voiceClone.record.leave.description"),
        confirmLabel: t("voiceClone.record.leave.confirm"),
      });
      if (!ok) return;
      void commands.voiceCloneTrainingClear();
      trackDirty(false);
    }
    setRerecording(false);
  };

  const remove = async () => {
    const ok = await confirm({
      title: t("voiceClone.voice.delete.title"),
      description: t("voiceClone.voice.delete.description"),
      confirmLabel: t("voiceClone.voice.delete.confirm"),
    });
    if (!ok) return;
    setDeleting(true);
    setDeleteError(null);
    const reply = await commands.voiceCloneVoiceDelete(voice.id);
    setDeleting(false);
    if (reply.status === "error") {
      setDeleteError(reply.error === "voice_unavailable" ? "still_processing" : "failed");
    }
  };

  const recorded = formatInstant(voice.created_at, i18n.language);
  const provider = voice.provider;

  return (
    <div className="luna-voice-clone__voice">
      <section className="luna-voice-clone__facts" aria-label={t("voiceClone.voice.state_label")}>
        <p>
          <strong>{t(`voiceClone.record.card.title.${voice.progress.kind}`)}</strong>
        </p>
        {recorded !== "" ? (
          <p className="luna-voice-clone__hint">{t("voiceClone.voice.recorded_at", { time: recorded })}</p>
        ) : null}
        {replacement !== null ? (
          <div className="luna-voice-clone__notice" role="status">
            <p>{t("voiceClone.voice.replacing")}</p>
            <ProgressCard
              progress={replacement.progress}
              samplesKept={false}
              onRecheck={() => void commands.voiceCloneTrainingRefresh()}
            />
          </div>
        ) : null}
      </section>

      {rerecording ? (
        <section className="luna-voice-clone__rerecord" aria-labelledby="luna-voice-clone-rerecord">
          <h3 id="luna-voice-clone-rerecord" className="luna-voice-clone__section-title">
            {t("voiceClone.voice.rerecord.title")}
          </h3>
          <p className="luna-voice-clone__hint">{t("voiceClone.voice.rerecord.body")}</p>
          <TrainingPanel onDirtyChange={trackDirty} replacing />
          <div className="luna-voice-clone__actions">
            <button type="button" className="luna-btn luna-btn--secondary" onClick={() => void cancelRerecord()}>
              {t("voiceClone.voice.rerecord.cancel")}
            </button>
          </div>
        </section>
      ) : (
        <>
          <PreviewPanel snapshot={preview.snapshot} apply={preview.apply} />
          <div className="luna-voice-clone__actions">
            <button
              type="button"
              className="luna-btn luna-btn--secondary"
              disabled={replacement !== null}
              onClick={() => setRerecording(true)}
            >
              {t("voiceClone.voice.rerecord.action")}
            </button>
            <button
              type="button"
              className="luna-btn luna-btn--danger-subtle"
              disabled={deleting}
              onClick={() => void remove()}
            >
              {t(deleting ? "voiceClone.voice.delete.deleting" : "voiceClone.voice.delete.action")}
            </button>
          </div>
          {replacement !== null ? (
            <p className="luna-voice-clone__hint">{t("voiceClone.voice.rerecord.one_at_a_time")}</p>
          ) : null}
          {deleteError !== null ? (
            <p className="luna-voice-clone__notice" role="alert">
              {t(`voiceClone.voice.delete.error.${deleteError}`)}
            </p>
          ) : null}
        </>
      )}

      <section className="luna-voice-clone__destination" aria-labelledby="luna-voice-clone-destination">
        <h3 id="luna-voice-clone-destination" className="luna-voice-clone__section-title">
          {t("voiceClone.voice.destination.title")}
        </h3>
        <ul className="luna-voice-clone__list">
          <li>
            {t(`voiceClone.voice.destination.recipient.${provider}`, {
              defaultValue: t("voiceClone.voice.destination.recipient.other", { name: provider }),
            })}
          </li>
          <li>{t("voiceClone.voice.destination.sentences")}</li>
          <li>{t("voiceClone.record.confirm.exception")}</li>
        </ul>
      </section>
    </div>
  );
}
