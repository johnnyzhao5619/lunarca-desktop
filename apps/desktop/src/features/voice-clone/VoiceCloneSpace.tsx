/**
 * 语音克隆空间（PRD-22-002 / 057，TDD-18 §6.2 / §6.7）：活动栏「语音克隆」那一格。
 *
 * 可用性与不可用的原因、向导还是首页，全由 Rust 合成（`voice_clone_state` 与 `voice_clone://state`），
 * 本页只按快照渲染：不可用时只显示那一个原因与它的动作；没有可用的声音时是设置向导；有了就是会议分身
 * 首页，「我的声音」与「说过的话」是它的二级页（ADR-003）。
 */

import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { ChevronLeftIcon } from "@lunarca/editor-core/Icon";
import { useConfirm } from "../../components/ConfirmHost";
import { commands, events, type VoiceCloneAvailability, type VoiceCloneStateChanged } from "../../ipc/bindings";
import { goTo } from "../../lib/navigate";
import { HistoryPage } from "./HistoryPage";
import { SetupWizard } from "./SetupWizard";
import { TwinPanel } from "./TwinPanel";
import { VoicePage } from "./VoicePage";

/** 首页与它的两个二级页。 */
type Page = "home" | "voice" | "history";

/** 不可用的原因 → 那个原因的可执行动作（一条路由；没有可做的为 `null`）。 */
const REASON_ROUTE: Record<Exclude<VoiceCloneAvailability, "available">, string | null> = {
  app_disabled: "apps://voice_clone",
  signed_out: "settings://account",
  account_erasing: "settings://account/deletion",
  no_entitlement: "settings://account/billing",
  organization_server: "settings://account",
  service_not_ready: null,
  strict_local: "settings://privacy/privacy.strict_local",
};

export function VoiceCloneSpace() {
  const { t } = useTranslation("workspace");
  const [state, setState] = useState<VoiceCloneStateChanged | null>(null);
  const [page, setPage] = useState<Page>("home");
  /** 录制中有没有未提交的段（向导第一步或「我的声音」页的重新录制）。 */
  const [recordingDirty, setRecordingDirty] = useState(false);
  const confirm = useConfirm();

  useEffect(() => {
    let live = true;
    void commands.voiceCloneState().then((reply) => {
      if (live && reply.status === "ok") setState(reply.data);
    });
    const unlisten = events.voiceCloneState.listen((event) => {
      setState(event.payload);
    });
    return () => {
      live = false;
      void unlisten.then((dispose) => dispose());
    };
  }, []);

  // 回到向导（删除了声音、声音失效）时二级页随之作废。
  const surface = state?.surface ?? null;
  useEffect(() => {
    if (surface !== "home") setPage("home");
  }, [surface]);

  // 离开有未提交录音的页：先确认，确认后由 Rust 清空样本并释放麦克风（PRD-22-018）。
  const go = useCallback(
    (next: Page) => {
      if (!recordingDirty) {
        setPage(next);
        return;
      }
      void confirm({
        title: t("voiceClone.record.leave.title"),
        description: t("voiceClone.record.leave.description"),
        confirmLabel: t("voiceClone.record.leave.confirm"),
      }).then((ok) => {
        if (!ok) return;
        void commands.voiceCloneTrainingClear();
        setRecordingDirty(false);
        setPage(next);
      });
    },
    [confirm, recordingDirty, t],
  );

  const availability = state?.availability ?? null;
  const subpage = surface === "home" && page !== "home" ? page : null;

  return (
    <section className="luna-voice-clone" aria-labelledby="luna-voice-clone-title">
      <header className="luna-main-header">
        <div className="luna-main-header__title">
          <h1 id="luna-voice-clone-title">{t("voiceClone.title")}</h1>
        </div>
        {surface === "home" && availability === "available" && subpage === null ? (
          <div className="luna-main-header__actions">
            <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={() => go("voice")}>
              {t("voiceClone.voice.title")}
            </button>
            <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={() => go("history")}>
              {t("voiceClone.history.title")}
            </button>
          </div>
        ) : null}
      </header>
      <div className="luna-voice-clone__body">
        {state === null || availability === null ? (
          <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>
        ) : availability !== "available" ? (
          <ReasonPage reason={availability} />
        ) : surface === null ? (
          <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>
        ) : surface === "setup" ? (
          <SetupWizard state={state} onDirtyChange={setRecordingDirty} />
        ) : subpage !== null ? (
          <>
            <div className="luna-voice-clone__subpage-head">
              <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={() => go("home")}>
                <ChevronLeftIcon size={13} />
                <span>{t("voiceClone.twin.title")}</span>
              </button>
              <h2 className="luna-voice-clone__page-title">{t(`voiceClone.${subpage}.title`)}</h2>
            </div>
            {subpage === "voice" ? (
              <VoicePage state={state} onDirtyChange={setRecordingDirty} />
            ) : (
              <HistoryPage />
            )}
          </>
        ) : (
          <TwinPanel replacing={state.replacement !== null} />
        )}
      </div>
    </section>
  );
}

/** 不可用：只说这一个原因，给它的那一个动作。 */
function ReasonPage({ reason }: { reason: Exclude<VoiceCloneAvailability, "available"> }) {
  const { t } = useTranslation("workspace");
  const route = REASON_ROUTE[reason];
  return (
    <div className="luna-voice-clone__reason" role="status">
      <h2>{t(`voiceClone.reason.${reason}.title`)}</h2>
      <p>{t(`voiceClone.reason.${reason}.body`)}</p>
      {route !== null ? (
        <button type="button" className="luna-btn luna-btn--primary" onClick={() => goTo(route)}>
          {t(`voiceClone.reason.${reason}.action`)}
        </button>
      ) : null}
    </div>
  );
}
