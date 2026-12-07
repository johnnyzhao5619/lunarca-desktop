/**
 * 「说过的话」页（PRD-22-042 / 043，TDD-18 §6.5）：试听与会议分身每次实际播出的音频，逐条重播（不联网、
 * 不计量）、保存为音频文件（不在录音中时）或删除；保留条数在这里设（PRD-22-004，入口在应用自己的空间）。
 *
 * 列表、重播、保存与滚动删除都在 Rust（经试听那一路，`voice_clone://preview`）；正文按纯文本显示。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useConfirm } from "../../components/ConfirmHost";
import { SelectBox } from "../../components/ui/SelectBox";
import { commands, type HistoryEntry } from "../../ipc/bindings";
import { formatInstant } from "../../lib/format-datetime";
import { usePreview, type PreviewReply } from "./preview";
import { OutputDeviceField, speakNoticeKey } from "./speak-shared";

const KEEP_KEY = "voice_clone.history_keep";

/** 保留条数的可选值（`0` = 全部保留）；超过 Rust 给的上限的不列。 */
const KEEP_CHOICES = [0, 20, 50, 100, 200, 500, 1000] as const;

/** 毫秒 → 「m:ss」。 */
function duration(ms: number): string {
  const total = Math.round(ms / 1000);
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  return `${minutes}:${String(seconds).padStart(2, "0")}`;
}

export function HistoryPage() {
  const { t } = useTranslation("workspace");
  const { snapshot, apply } = usePreview();
  /** 最近点了重播的那一条（快照只说在重播，不说是哪条）。 */
  const [played, setPlayed] = useState<string | null>(null);

  if (snapshot === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>;
  }

  const refresh = () => void commands.voiceClonePreviewState().then(apply);
  const choices = KEEP_CHOICES.filter((n) => n <= snapshot.history_keep_max);

  return (
    <div className="luna-voice-clone__history">
      <p className="luna-voice-clone__hint">{t("voiceClone.history.intro")}</p>
      <label className="luna-voice-clone__field">
        <span>{t("voiceClone.history.keep")}</span>
        <SelectBox
          ariaLabel={t("voiceClone.history.keep")}
          value={String(snapshot.history_keep)}
          onChange={(event) =>
            void commands
              .setSetting(KEEP_KEY, { kind: "int", value: Number(event.currentTarget.value) })
              .then(refresh)
          }
        >
          {choices.map((n) => (
            <option key={n} value={String(n)}>
              {n === 0 ? t("voiceClone.history.keep_all") : t("voiceClone.history.keep_count", { count: n })}
            </option>
          ))}
        </SelectBox>
      </label>
      {snapshot.notice !== null ? (
        <p className="luna-voice-clone__notice" role="alert">
          {t(speakNoticeKey(snapshot.notice))}
        </p>
      ) : null}
      {snapshot.saved_path !== null ? (
        <p className="luna-voice-clone__hint" role="status">
          {t("voiceClone.history.saved", { path: snapshot.saved_path })}
        </p>
      ) : null}
      {snapshot.recording ? <p className="luna-voice-clone__hint">{t("voiceClone.history.no_save_recording")}</p> : null}
      {snapshot.history.length === 0 ? (
        <p className="luna-voice-clone__hint">{t("voiceClone.history.empty")}</p>
      ) : (
        <ul className="luna-voice-clone__drafts">
          {snapshot.history.map((entry) => (
            <HistoryRow
              key={entry.id}
              entry={entry}
              playing={snapshot.speaking && snapshot.playing_local && played === entry.id}
              canSave={snapshot.can_save}
              apply={apply}
              onPlay={() => setPlayed(entry.id)}
            />
          ))}
        </ul>
      )}
      <OutputDeviceField
        selected={snapshot.output_device}
        devices={snapshot.output_devices}
        disabled={snapshot.speaking}
        onChanged={refresh}
      />
    </div>
  );
}

function HistoryRow({
  entry,
  playing,
  canSave,
  apply,
  onPlay,
}: {
  entry: HistoryEntry;
  /** 此刻在重播的就是这一条。 */
  playing: boolean;
  canSave: boolean;
  apply: (reply: PreviewReply) => void;
  onPlay: () => void;
}) {
  const { t, i18n } = useTranslation("workspace");
  const confirm = useConfirm();
  const facts = [
    formatInstant(entry.created_at, i18n.language),
    t(`voiceClone.history.source.${entry.source}`),
    t("voiceClone.history.speed", { speed: (entry.speed_percent / 100).toFixed(2) }),
    duration(entry.duration_ms),
  ].join(" · ");

  const remove = async () => {
    const ok = await confirm({
      title: t("voiceClone.history.delete_title"),
      description: t("voiceClone.history.delete_description"),
      confirmLabel: t("voiceClone.history.delete"),
    });
    if (ok) void commands.voiceCloneHistoryDelete(entry.id).then(apply);
  };

  return (
    <li className="luna-voice-clone__draft">
      <div>
        <p className="luna-voice-clone__draft-text">{entry.text}</p>
        <p className="luna-voice-clone__draft-meta">{facts}</p>
        {entry.complete ? null : <p className="luna-voice-clone__draft-meta">{t("voiceClone.history.incomplete")}</p>}
      </div>
      {playing ? (
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void commands.voiceClonePreviewStop().then(apply)}
        >
          {t("voiceClone.history.stop")}
        </button>
      ) : (
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => {
            onPlay();
            void commands.voiceCloneHistoryPlay(entry.id).then(apply);
          }}
        >
          {t("voiceClone.history.play")}
        </button>
      )}
      {canSave ? (
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void commands.voiceCloneHistorySave(entry.id).then(apply)}
        >
          {t("voiceClone.history.save")}
        </button>
      ) : null}
      <button type="button" className="luna-btn luna-btn--danger-subtle luna-btn--sm" onClick={() => void remove()}>
        {t("voiceClone.history.delete")}
      </button>
    </li>
  );
}
