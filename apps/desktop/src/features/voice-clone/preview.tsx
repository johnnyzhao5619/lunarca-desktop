/**
 * 试听（PRD-22-020 / 056，TDD-18 §6.7）：向导第 ③ 步与「我的声音」页共用，「说过的话」页也经这里打开
 * 同一路发声。
 *
 * 会话的建立与关闭、命中历史的免费重播、语速与设备判定都在 Rust（`voice_clone_preview_*` 与
 * `voice_clone://preview`）；这里只渲染快照、发命令（ADR-003）。不显示时延、不做对比（TDD-18 §6.7）。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Channel } from "@tauri-apps/api/core";

import { commands, events, type PreviewSnapshot, type RawBytes } from "../../ipc/bindings";
import { laneKey, OutputDeviceField, speakNoticeKey } from "./speak-shared";

export type PreviewReply = { status: "ok"; data: PreviewSnapshot } | { status: "error"; error: string };

const SPEED_KEY = "voice_clone.speed";

/**
 * 打开试听：挂载时建会话（Rust 按当前声音握手），卸载时关。一页只调一次（同一页里的试听区与
 * 「说过的话」共用这一路）。
 */
export function usePreview() {
  const [snapshot, setSnapshot] = useState<PreviewSnapshot | null>(null);
  const live = useRef(true);
  const apply = useCallback((reply: PreviewReply) => {
    if (live.current && reply.status === "ok") setSnapshot(reply.data);
  }, []);
  useEffect(() => {
    live.current = true;
    // 电平帧只在播放期间有；本页不画电平，收下即弃。
    const levels = new Channel<ArrayBuffer>();
    void commands.voiceClonePreviewEnter(levels as unknown as Channel<RawBytes>).then(apply);
    const unlisten = events.voiceClonePreview.listen((event) => {
      if (live.current) setSnapshot(event.payload);
    });
    return () => {
      live.current = false;
      void commands.voiceClonePreviewLeave();
      void unlisten.then((dispose) => dispose());
    };
  }, [apply]);
  return { snapshot, apply };
}

/** 语速显示为倍数（百分比 → 「1.05×」）。 */
function speedLabel(percent: number): string {
  return `${(percent / 100).toFixed(2).replace(/0$/, "")}×`;
}

/** 试听区：一句示例（可改，不保存）、「试听」「停止」、语速与输出设备。 */
export function PreviewPanel({
  snapshot,
  apply,
}: {
  snapshot: PreviewSnapshot | null;
  apply: (reply: PreviewReply) => void;
}) {
  const { t } = useTranslation("workspace");
  /** 用户改过的句子；没改过时用快照里的示例句。 */
  const [edited, setEdited] = useState<string | null>(null);

  if (snapshot === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>;
  }
  const text = edited ?? snapshot.sample;
  const speaking = snapshot.speaking;
  const lane = laneKey(snapshot.lane);
  const speed = snapshot.speed;

  return (
    <section className="luna-voice-clone__preview" aria-labelledby="luna-voice-clone-preview-title">
      <h3 id="luna-voice-clone-preview-title" className="luna-voice-clone__section-title">
        {t("voiceClone.preview.title")}
      </h3>
      <label className="luna-voice-clone__field">
        <span>{t("voiceClone.preview.sentence")}</span>
        <textarea
          className="luna-input"
          rows={2}
          value={text}
          onChange={(event) => setEdited(event.currentTarget.value)}
        />
      </label>
      <p className="luna-voice-clone__hint">{t("voiceClone.preview.sentence_note")}</p>
      <div className="luna-voice-clone__actions">
        {speaking ? (
          <button
            type="button"
            className="luna-btn luna-btn--secondary"
            onClick={() => void commands.voiceClonePreviewStop().then(apply)}
          >
            {t("voiceClone.preview.stop")}
          </button>
        ) : (
          <button
            type="button"
            className="luna-btn luna-btn--primary"
            disabled={snapshot.voice === null || text.trim() === ""}
            onClick={() => void commands.voiceClonePreviewSay(text).then(apply)}
          >
            {t("voiceClone.preview.play")}
          </button>
        )}
        {speaking ? (
          <span className="luna-voice-clone__playing" role="status">
            {t(snapshot.playing_local ? "voiceClone.preview.playing_saved" : "voiceClone.preview.playing")}
          </span>
        ) : lane !== null ? (
          <span className="luna-voice-clone__hint" role="status">
            {t(lane)}
          </span>
        ) : null}
      </div>
      {snapshot.problem !== null ? (
        <p className="luna-voice-clone__notice" role="alert">
          {t(`voiceClone.preview.problem.${snapshot.problem}`)}
        </p>
      ) : null}
      {snapshot.notice !== null ? (
        <p className="luna-voice-clone__notice" role="alert">
          {t(speakNoticeKey(snapshot.notice))}
        </p>
      ) : null}
      {snapshot.voice?.supports_speed ? (
        <label className="luna-voice-clone__field">
          <span>{t("voiceClone.preview.speed", { speed: speedLabel(speed.percent) })}</span>
          <input
            type="range"
            min={speed.min}
            max={speed.max}
            step={speed.step}
            value={speed.percent}
            aria-valuetext={speedLabel(speed.percent)}
            onChange={(event) =>
              void commands
                .setSetting(SPEED_KEY, { kind: "int", value: Number(event.currentTarget.value) })
                .then(() => commands.voiceClonePreviewState())
                .then(apply)
            }
          />
        </label>
      ) : null}
      <OutputDeviceField
        selected={snapshot.output_device}
        devices={snapshot.output_devices}
        disabled={speaking}
        onChanged={() => void commands.voiceClonePreviewState().then(apply)}
      />
      {snapshot.recording_mix === "acoustic" ? (
        <p className="luna-voice-clone__notice" role="status">
          {t("voiceClone.speak.recording.acoustic")}
        </p>
      ) : null}
    </section>
  );
}
