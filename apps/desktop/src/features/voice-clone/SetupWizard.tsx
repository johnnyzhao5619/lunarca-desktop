/**
 * 设置向导（PRD-22-057，TDD-18 §6.7）：没有可用的声音时空间就是这四步——① 录制我的声音 → ② 等待处理
 * → ③ 试听 → ④ 连接你的助手（可跳过）。
 *
 * 停在哪一步、为什么回到第一步都由 Rust 判定（`voice_clone://state` 的 `setup_step` / `setup_reason`），
 * 本页只按快照渲染；试听与连接两步的「下一步」「跳过」记进本账户的向导进度（ADR-003）。
 */

import { useEffect } from "react";
import { useTranslation } from "react-i18next";

import { commands, type SetupReason, type SetupStep, type VoiceCloneStateChanged } from "../../ipc/bindings";
import { ConnectCard, useConnectWatch } from "./ConnectCard";
import { PreviewPanel, usePreview } from "./preview";
import { failureText, ProgressCard, TrainingPanel } from "./TrainingPanel";
import { useTwinSnapshot } from "./twin-shared";

const STEPS: readonly SetupStep[] = ["record", "waiting", "preview", "connect"];

export function SetupWizard({
  state,
  onDirtyChange,
}: {
  state: VoiceCloneStateChanged;
  /** 录制步有没有未提交的段（离开空间前据此确认）。 */
  onDirtyChange: (dirty: boolean) => void;
}) {
  const { t } = useTranslation("workspace");
  const step = state.setup_step ?? "record";
  const index = STEPS.indexOf(step);

  return (
    <div className="luna-voice-clone__setup">
      <ol className="luna-voice-clone__steps" aria-label={t("voiceClone.setup.steps")}>
        {STEPS.map((id, i) => (
          <li
            key={id}
            className="luna-voice-clone__step"
            aria-current={id === step ? "step" : undefined}
            data-done={i < index ? "true" : undefined}
          >
            {t("voiceClone.setup.step_label", { number: i + 1, name: t(`voiceClone.setup.step.${id}`) })}
          </li>
        ))}
      </ol>
      <h2 className="luna-voice-clone__page-title">{t(`voiceClone.setup.${step}.title`)}</h2>
      <p className="luna-voice-clone__hint">{t(`voiceClone.setup.${step}.body`)}</p>
      {step === "record" ? (
        <>
          {state.setup_reason !== null ? <SetupReasonNotice reason={state.setup_reason} /> : null}
          <TrainingPanel onDirtyChange={onDirtyChange} />
        </>
      ) : step === "waiting" ? (
        <WaitingStep state={state} />
      ) : step === "preview" ? (
        <PreviewStep />
      ) : (
        <ConnectStep />
      )}
    </div>
  );
}

/** 声音曾经可用、后来失效：第一步先说原因（PRD-22-057）。 */
function SetupReasonNotice({ reason }: { reason: SetupReason }) {
  const { t } = useTranslation("workspace");
  return (
    <div className="luna-voice-clone__notice" role="alert">
      <p>{t(`voiceClone.setup.reason.${reason.kind}`)}</p>
      {reason.kind === "failed" ? <p>{failureText(t, reason.reason)}</p> : null}
    </div>
  );
}

/** ② 等待处理（含本人验证）：进度来自当前声音；页开着时 Rust 自动刷新，也可重新查询。 */
function WaitingStep({ state }: { state: VoiceCloneStateChanged }) {
  const { t } = useTranslation("workspace");
  useEffect(() => {
    void commands.voiceCloneTrainingWatch(true);
    return () => {
      void commands.voiceCloneTrainingWatch(false);
    };
  }, []);
  if (state.voice === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>;
  }
  return (
    <ProgressCard
      progress={state.voice.progress}
      samplesKept={false}
      onRecheck={() => void commands.voiceCloneTrainingRefresh()}
    />
  );
}

/** ③ 试听：听过觉得可以就进下一步。 */
function PreviewStep() {
  const { t } = useTranslation("workspace");
  const preview = usePreview();
  return (
    <>
      <PreviewPanel snapshot={preview.snapshot} apply={preview.apply} />
      <div className="luna-voice-clone__actions">
        <button
          type="button"
          className="luna-btn luna-btn--primary"
          onClick={() => void commands.voiceCloneSetupComplete("preview")}
        >
          {t("voiceClone.setup.preview.next")}
        </button>
      </div>
    </>
  );
}

/** ④ 连接你的助手（可跳过）：连上一个就是「完成」，一个都没有是「跳过」，之后都不再出现。 */
function ConnectStep() {
  const { t } = useTranslation("workspace");
  const { snapshot, apply } = useTwinSnapshot();
  useConnectWatch(apply);
  const card = snapshot?.connect ?? null;
  const anyConnected = card?.assistants.some((row) => row.status !== "never") ?? false;
  return (
    <>
      <ConnectCard card={card} />
      <div className="luna-voice-clone__actions">
        <button
          type="button"
          className={anyConnected ? "luna-btn luna-btn--primary" : "luna-btn luna-btn--secondary"}
          onClick={() => void commands.voiceCloneSetupComplete("connect")}
        >
          {t(anyConnected ? "voiceClone.setup.connect.done" : "voiceClone.setup.connect.skip")}
        </button>
      </div>
    </>
  );
}
