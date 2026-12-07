/**
 * 录制我的声音（PRD-22-012–019 / TDD-18 §6.6）：向导第 ① 步，也是「我的声音」页的重新录制。
 *
 * 全部状态与判定在 Rust（`voice_clone_training_*` 命令与 `voice_clone://training` 快照）：录制交给谁
 * （权益决定）、录够没有、能不能提交（及不能的原因）、提交走到哪一步、哪些记录没做成，本页只渲染
 * 快照、发命令（ADR-003）；待定状态的自动刷新也在 Rust。重新录制时提交带 `replaces` 也由 Rust 定。
 * 电平走二进制 Channel（ADR-011），已按自动增益放大、按 dB 刻度量化；合适区间由快照给出，与判据同源。
 * 接收方名称只出现在提交确认里（PRD-22-065）：确认页逐条写明接收方、用途、留存与接收方留存例外。
 */

import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Channel } from "@tauri-apps/api/core";

import { useConfirm } from "../../components/ConfirmHost";
import {
  commands,
  events,
  type FailureReason,
  type LevelZone,
  type RawBytes,
  type ScriptLineDto,
  type SubmitBlocker,
  type TrainingNotice,
  type TrainingProvider,
  type TrainingSnapshot,
  type VoiceProgress,
  type VoiceRow,
} from "../../ipc/bindings";
import { cssVariables } from "../../lib/css-variables";
import { formatInstant } from "../../lib/format-datetime";
import { goTo } from "../../lib/navigate";
import { decodeVoiceLevels, type VoiceLevel, type VoiceLevelPayload } from "../voice-input/voice-waveform";

/** 毫秒 → 秒（向下取整，界面只显示整秒）。 */
function seconds(ms: number): number {
  return Math.floor(ms / 1000);
}

/** 0..1 的刻度位置 → CSS 百分比。 */
function percent(position: number): string {
  return `${position * 100}%`;
}

/** 区间端点与电平帧同一量化（1 字节，0..=255）。 */
const METER_BYTE_MAX = 255;

const SILENT: VoiceLevel = { peak: 0, rms: 0 };

interface TrainingPanelProps {
  /** 有没有未提交的段（空间据此在离页前确认）。 */
  onDirtyChange: (dirty: boolean) => void;
  /** 重新录制（已有可用的声音）：确认框写明旧声音在新声音可用后删除（PRD-22-008）。 */
  replacing?: boolean;
}

export function TrainingPanel({ onDirtyChange, replacing = false }: TrainingPanelProps) {
  const { t } = useTranslation("workspace");
  const confirm = useConfirm();
  const [snapshot, setSnapshot] = useState<TrainingSnapshot | null>(null);
  const [level, setLevel] = useState<VoiceLevel>(SILENT);
  const [removing, setRemoving] = useState<string | null>(null);
  const live = useRef(true);

  const apply = (reply: { status: "ok"; data: TrainingSnapshot } | { status: "error"; error: string }) => {
    if (live.current && reply.status === "ok") setSnapshot(reply.data);
  };

  useEffect(() => {
    live.current = true;
    void commands.voiceCloneTrainingState().then(apply);
    // 重新进入：按操作 ID 恢复云端状态、刷新本人声线（不恢复样本）。
    void commands.voiceCloneTrainingRefresh().then(apply);
    // 页开着时有待定状态由 Rust 退避自动刷新，结果经事件送达；离页即停。
    void commands.voiceCloneTrainingWatch(true);
    const unlisten = events.voiceCloneTraining.listen((event) => {
      if (live.current) setSnapshot(event.payload);
    });
    return () => {
      live.current = false;
      void commands.voiceCloneTrainingWatch(false);
      void unlisten.then((dispose) => dispose());
    };
  }, []);

  const dirty = (snapshot?.lines ?? []).some((line) => line.take !== null);
  useEffect(() => {
    onDirtyChange(dirty);
  }, [dirty, onDirtyChange]);

  if (snapshot === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>;
  }

  const recording = snapshot.recording !== null;
  const submitting = snapshot.status_card?.progress.kind === "submitting";

  const record = (index: number) => {
    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = (frame) => {
      const frames = decodeVoiceLevels(frame as VoiceLevelPayload);
      const last = frames[frames.length - 1];
      if (last) setLevel(last);
    };
    setLevel(SILENT);
    void commands
      .voiceCloneTrainingRecordStart(index, channel as unknown as Channel<RawBytes>)
      .then(apply);
  };

  const recheck = () => void commands.voiceCloneTrainingRefresh().then(apply);

  const removeFailed = async (voice: VoiceRow) => {
    const ok = await confirm({
      title: t("voiceClone.record.voices.remove_title"),
      description: t("voiceClone.record.voices.remove_description"),
      confirmLabel: t("voiceClone.record.voices.remove"),
    });
    if (!ok) return;
    setRemoving(voice.id);
    void commands.voiceCloneTrainingRemoveFailed(voice.id).then((reply) => {
      setRemoving(null);
      apply(reply);
    });
  };

  const submit = async () => {
    const provider = snapshot.provider;
    if (provider === null) return;
    const ok = await confirm({
      title: t(replacing ? "voiceClone.record.confirm.title_replace" : "voiceClone.record.confirm.title"),
      content: (
        <ul className="luna-voice-clone__list">
          <li>{t("voiceClone.record.confirm.purpose")}</li>
          <li>{t(`voiceClone.record.confirm.recipient.${provider}`)}</li>
          <li>{t("voiceClone.record.confirm.retention")}</li>
          <li>{t("voiceClone.record.confirm.exception")}</li>
          {replacing ? <li>{t("voiceClone.record.confirm.replace")}</li> : null}
        </ul>
      ),
      confirmLabel: t("voiceClone.record.confirm.submit"),
      destructive: false,
    });
    if (!ok) return;
    void commands.voiceCloneTrainingSubmit(t("voiceClone.record.submit.label_default"), provider).then(apply);
  };

  return (
    <div className="luna-voice-clone__train">
      <p className="luna-voice-clone__hint">{t("voiceClone.record.consent")}</p>
      <Recipient provider={snapshot.provider} />
      <Progress snapshot={snapshot} />
      {snapshot.notice !== null && snapshot.notice.kind !== "remove_failed" ? <Notice notice={snapshot.notice} /> : null}
      {recording ? <LevelMeter level={level} zone={snapshot.level_zone} /> : null}
      <ol className="luna-voice-clone__lines">
        {snapshot.lines.map((line, index) => (
          <Line
            key={index}
            line={line}
            index={index}
            recordingThis={snapshot.recording === index}
            recordingOther={recording && snapshot.recording !== index}
            previewing={snapshot.previewing === index}
            busy={submitting}
            onRecord={() => record(index)}
            onStop={() => void commands.voiceCloneTrainingRecordStop().then(apply)}
            onPreview={() => void commands.voiceCloneTrainingPreview(index).then(apply)}
            onPreviewStop={() => void commands.voiceCloneTrainingPreviewStop().then(apply)}
            onDiscard={() => void commands.voiceCloneTrainingDiscard(index).then(apply)}
            onKeep={(keep) => void commands.voiceCloneTrainingKeepClipped(index, keep).then(apply)}
          />
        ))}
      </ol>
      <div className="luna-voice-clone__submit">
        <button
          type="button"
          className="luna-btn luna-btn--primary"
          disabled={!snapshot.can_submit}
          onClick={() => void submit()}
        >
          {submitting ? t("voiceClone.record.submit.submitting") : t("voiceClone.record.submit.button")}
        </button>
        {snapshot.submit_blocker !== null ? <BlockerReason blocker={snapshot.submit_blocker} /> : null}
      </div>
      {snapshot.status_card !== null ? (
        <ProgressCard
          progress={snapshot.status_card.progress}
          samplesKept={snapshot.status_card.samples_kept}
          onRecheck={recheck}
        />
      ) : null}
      <FailedRecords snapshot={snapshot} removing={removing} onRemove={(voice) => void removeFailed(voice)} />
    </div>
  );
}

/**
 * 输入电平（Rust 已按实时估计的自动增益放大）：条长 = RMS，细线 = 峰值，底色带 = 合适区间（下沿是
 * 增益用满仍够不着的离麦太远线，上沿是削波线）。三者都已是 Rust 给的刻度位置，这里只按位置画。
 */
function LevelMeter({ level, zone }: { level: VoiceLevel; zone: LevelZone }) {
  const { t } = useTranslation("workspace");
  return (
    <div className="luna-voice-clone__meter-group">
      <div
        className="luna-voice-clone__meter"
        role="meter"
        aria-label={t("voiceClone.record.line.level")}
        aria-valuemin={0}
        aria-valuemax={1}
        aria-valuenow={level.rms}
        style={cssVariables({
          "--meter-zone-start": percent(zone.low / METER_BYTE_MAX),
          "--meter-zone-end": percent(zone.high / METER_BYTE_MAX),
          "--meter-level": percent(level.rms),
          "--meter-peak": percent(level.peak),
        })}
      >
        <span className="luna-voice-clone__meter-zone" />
        <span className="luna-voice-clone__meter-level" />
        <span className="luna-voice-clone__meter-peak" />
      </div>
      <p className="luna-voice-clone__meter-legend">{t("voiceClone.record.line.level_zone")}</p>
    </div>
  );
}

/** 提交按钮旁的「为什么还不能提交」：原因与秒数都由 Rust 给出。 */
function BlockerReason({ blocker }: { blocker: SubmitBlocker }) {
  const { t } = useTranslation("workspace");
  let text: string;
  switch (blocker.kind) {
    case "need_more_speech":
      text = t("voiceClone.record.submit.blocked.need_more_speech", { seconds: blocker.missing_seconds });
      break;
    case "over_limit":
      text = t("voiceClone.record.submit.blocked.over_limit", { seconds: blocker.excess_seconds });
      break;
    case "need_continuous_speech":
      text = t("voiceClone.record.submit.blocked.need_continuous_speech", { seconds: blocker.seconds });
      break;
    default:
      text = t(`voiceClone.record.submit.blocked.${blocker.kind}`);
  }
  return (
    <p className="luna-voice-clone__blocker" role="status">
      {text}
    </p>
  );
}

/**
 * 录制要求由权益里的接收方决定（不让用户挑）：这里只说时长与审核要求，接收方名称留给提交确认
 * （PRD-22-065）；暂停录制时说明暂停与下一步。
 */
function Recipient({ provider }: { provider: TrainingProvider | null }) {
  const { t } = useTranslation("workspace");
  if (provider === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.record.paused")}</p>;
  }
  return <p className="luna-voice-clone__hint">{t(`voiceClone.record.requirement.${provider}`)}</p>;
}

function Progress({ snapshot }: { snapshot: TrainingSnapshot }) {
  const { t } = useTranslation("workspace");
  const progress = snapshot.progress;
  if (progress === null) return null;
  return (
    <div className="luna-voice-clone__progress" role="status">
      <p>
        {t("voiceClone.record.progress", {
          recorded: seconds(progress.voiced_ms),
          min: seconds(progress.requirements.min_voiced_ms),
        })}
      </p>
      {progress.over_limit ? (
        <p className="luna-voice-clone__warning">
          {t("voiceClone.record.over_limit", { max: seconds(progress.requirements.max_total_ms) })}
        </p>
      ) : null}
    </div>
  );
}

interface LineProps {
  line: ScriptLineDto;
  index: number;
  recordingThis: boolean;
  recordingOther: boolean;
  previewing: boolean;
  busy: boolean;
  onRecord: () => void;
  onStop: () => void;
  onPreview: () => void;
  onPreviewStop: () => void;
  onDiscard: () => void;
  onKeep: (keep: boolean) => void;
}

function Line({
  line,
  index,
  recordingThis,
  recordingOther,
  previewing,
  busy,
  onRecord,
  onStop,
  onPreview,
  onPreviewStop,
  onDiscard,
  onKeep,
}: LineProps) {
  const { t } = useTranslation("workspace");
  const take = line.take;
  const clipped = take?.hints.includes("clipped") ?? false;
  return (
    <li className="luna-voice-clone__line" aria-label={t("voiceClone.record.line.name", { number: index + 1 })}>
      <p className="luna-voice-clone__script">{line.text}</p>
      {recordingThis ? <p role="status">{t("voiceClone.record.line.recording")}</p> : null}
      {take !== null ? (
        <div className="luna-voice-clone__take">
          <span>
            {t("voiceClone.record.line.recorded", {
              seconds: seconds(take.duration_ms),
              voiced: seconds(take.voiced_ms),
            })}
          </span>
          {take.gain_db > 0 ? <span>{t("voiceClone.record.line.gain", { db: take.gain_db })}</span> : null}
          {take.too_short ? <span className="luna-voice-clone__warning">{t("voiceClone.record.line.too_short")}</span> : null}
          {take.hints.map((hint) => (
            <span key={hint} className="luna-voice-clone__warning">
              {t(`voiceClone.record.hint.${hint}`)}
            </span>
          ))}
          {clipped ? (
            <button type="button" className="luna-btn luna-btn--secondary" onClick={() => onKeep(!take.keep_clipped)}>
              {take.keep_clipped ? t("voiceClone.record.line.undo_keep") : t("voiceClone.record.line.keep_clipped")}
            </button>
          ) : null}
        </div>
      ) : null}
      <div className="luna-voice-clone__actions">
        {recordingThis ? (
          <button type="button" className="luna-btn luna-btn--primary" onClick={onStop}>
            {t("voiceClone.record.line.stop")}
          </button>
        ) : (
          <button type="button" className="luna-btn luna-btn--secondary" disabled={recordingOther || busy} onClick={onRecord}>
            {take !== null ? t("voiceClone.record.line.rerecord") : t("voiceClone.record.line.record")}
          </button>
        )}
        {take !== null && !recordingThis ? (
          <>
            {previewing ? (
              <button type="button" className="luna-btn luna-btn--secondary" onClick={onPreviewStop}>
                {t("voiceClone.record.line.preview_stop")}
              </button>
            ) : (
              <button type="button" className="luna-btn luna-btn--secondary" disabled={recordingOther} onClick={onPreview}>
                {t("voiceClone.record.line.preview")}
              </button>
            )}
            <button type="button" className="luna-btn luna-btn--secondary" disabled={busy} onClick={onDiscard}>
              {t("voiceClone.record.line.discard")}
            </button>
          </>
        ) : null}
      </div>
    </li>
  );
}

/** 已知的拒绝码各有文案；其余按通用文案带码显示。 */
const KNOWN_REJECTIONS = [
  "voice_limit_reached",
  "workspace_voice_limit_reached",
  "provider_operations_exhausted",
  "capability_not_allowed",
  "account_frozen",
  "account_erasing",
  "idempotency_key_reused",
] as const;

function Notice({ notice }: { notice: TrainingNotice }) {
  const { t } = useTranslation("workspace");
  switch (notice.kind) {
    case "mic_permission_denied":
      return (
        <div className="luna-voice-clone__notice" role="alert">
          <p>{t("voiceClone.record.notice.mic_permission_denied")}</p>
          <button type="button" className="luna-btn luna-btn--secondary" onClick={() => void commands.openPermissionSettings("microphone")}>
            {t("voiceClone.record.notice.open_settings")}
          </button>
        </div>
      );
    case "mic_busy":
      return (
        <p className="luna-voice-clone__notice" role="alert">
          {t(`voiceClone.record.notice.mic_busy.${notice.holder}`)}
        </p>
      );
    case "submit_rejected": {
      const known = (KNOWN_REJECTIONS as readonly string[]).includes(notice.code);
      return (
        <div className="luna-voice-clone__notice" role="alert">
          <p>
            {known
              ? t(`voiceClone.record.notice.rejected.${notice.code}`)
              : t("voiceClone.record.notice.rejected.other", { code: notice.code })}
          </p>
          <p>{t("voiceClone.record.notice.samples_kept")}</p>
          {notice.code === "voice_limit_reached" ? (
            <button type="button" className="luna-btn luna-btn--secondary" onClick={() => goTo("settings://account")}>
              {t("voiceClone.record.notice.manage_voices")}
            </button>
          ) : null}
        </div>
      );
    }
    case "remove_failed":
      return (
        <p className="luna-voice-clone__notice" role="alert">
          {notice.code === null
            ? t("voiceClone.record.notice.remove_failed.generic")
            : notice.code === "voice_unavailable"
              ? t("voiceClone.record.notice.remove_failed.voice_unavailable")
              : t("voiceClone.record.notice.remove_failed.other", { code: notice.code })}
        </p>
      );
    default:
      return (
        <p className="luna-voice-clone__notice" role="alert">
          {t(`voiceClone.record.notice.${notice.kind}`)}
        </p>
      );
  }
}

/** 「没做成」的原因与下一步：只有样本问题才说重录，其余说明不是样本的问题。 */
export function failureText(t: (key: string, options?: Record<string, unknown>) => string, reason: FailureReason): string {
  switch (reason.kind) {
    case "operator":
      return t("voiceClone.record.card.failed.operator", { code: reason.code });
    case "generic":
      return reason.code === null
        ? t("voiceClone.record.card.failed.generic")
        : t("voiceClone.record.card.failed.generic_with_code", { code: reason.code });
    default:
      return t(`voiceClone.record.card.failed.${reason.kind}`);
  }
}

/**
 * 声音的处理进度（PRD-22-005/017）：录制页提交后的状态卡与向导「等待处理」共用。时刻由 Rust 给出
 * （Unix 秒），这里只做本地化格式。待定状态由 Rust 自动刷新，「重新查询」随时可点。
 */
export function ProgressCard({
  progress,
  samplesKept,
  onRecheck,
}: {
  progress: VoiceProgress;
  samplesKept: boolean;
  onRecheck: () => void;
}) {
  const { t, i18n } = useTranslation("workspace");
  const time = (secs: number | null) => formatInstant(secs, i18n.language);
  const pending = progress.kind === "processing" || progress.kind === "unknown" || progress.kind === "pending_verification";
  const body = progress.kind === "failed" ? failureText(t, progress.reason) : t(`voiceClone.record.card.body.${progress.kind}`);
  return (
    <section className="luna-voice-clone__card" data-progress={progress.kind} role="status" aria-live="polite">
      <h3 className="luna-voice-clone__card-title">{t(`voiceClone.record.card.title.${progress.kind}`)}</h3>
      <p>{body}</p>
      {progress.kind === "unknown" ? (
        <ul className="luna-voice-clone__card-facts">
          {progress.submitted_at !== null ? (
            <li>{t("voiceClone.record.card.unknown.sent", { time: time(progress.submitted_at) })}</li>
          ) : null}
          {progress.settle_after !== null ? (
            <li>{t("voiceClone.record.card.unknown.settle", { time: time(progress.settle_after) })}</li>
          ) : null}
          {progress.manual_after !== null ? (
            <li>{t("voiceClone.record.card.unknown.manual", { time: time(progress.manual_after) })}</li>
          ) : (
            <li>{t("voiceClone.record.card.unknown.manual_unknown")}</li>
          )}
        </ul>
      ) : null}
      {progress.kind === "failed" && samplesKept ? <p>{t("voiceClone.record.card.samples_kept")}</p> : null}
      {pending ? <p className="luna-voice-clone__card-note">{t("voiceClone.record.card.auto_refresh")}</p> : null}
      <div className="luna-voice-clone__actions">
        {progress.kind !== "submitting" ? (
          <button type="button" className="luna-btn luna-btn--secondary" onClick={onRecheck}>
            {t("voiceClone.record.submission.recheck")}
          </button>
        ) : null}
      </div>
    </section>
  );
}

/** 一条没做成的记录：提交时间 · 状态与原因（同一账户只有一个声音，不再显示名字与接收方）。 */
function FailedLine({ voice }: { voice: VoiceRow }) {
  const { t, i18n } = useTranslation("workspace");
  const created = formatInstant(voice.created_at, i18n.language);
  const progress = voice.progress;
  return (
    <>
      {created !== "" ? `${created} · ` : null}
      {t(`voiceClone.record.card.title.${progress.kind}`)}
      {progress.kind === "failed" ? (
        <span className="luna-voice-clone__hint">{failureText(t, progress.reason)}</span>
      ) : null}
    </>
  );
}

/** 没做成的记录：默认折叠，可以移除（不占名额，越积越多只会挡住有用的条目）。 */
function FailedRecords({
  snapshot,
  removing,
  onRemove,
}: {
  snapshot: TrainingSnapshot;
  /** 正在等移除结果的那一条（按钮显示「正在移除…」并锁住，免得以为点了没反应）。 */
  removing: string | null;
  onRemove: (voice: VoiceRow) => void;
}) {
  const { t } = useTranslation("workspace");
  if (snapshot.failed_voices.length === 0) return null;
  return (
    <details className="luna-voice-clone__failed">
      <summary>{t("voiceClone.record.voices.failed_summary", { count: snapshot.failed_voices.length })}</summary>
      <p className="luna-voice-clone__hint">{t("voiceClone.record.voices.failed_note")}</p>
      <ul className="luna-voice-clone__list">
        {snapshot.failed_voices.map((voice) => (
          <li key={voice.id} className="luna-voice-clone__failed-row">
            <div>
              <FailedLine voice={voice} />
              {/* 移除没成功的提示写在那一条下面：放在页顶或列表上方，看不出是哪条、也像点了没反应。 */}
              {snapshot.notice?.kind === "remove_failed" && snapshot.notice.voice_id === voice.id ? (
                <Notice notice={snapshot.notice} />
              ) : null}
            </div>
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              disabled={removing !== null}
              onClick={() => onRemove(voice)}
            >
              {removing === voice.id ? t("voiceClone.record.voices.removing") : t("voiceClone.record.voices.remove")}
            </button>
          </li>
        ))}
      </ul>
    </details>
  );
}
