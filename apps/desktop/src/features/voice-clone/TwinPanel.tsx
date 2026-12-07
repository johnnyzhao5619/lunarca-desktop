/**
 * 会议分身首页（PRD-22-024–038 / 053 / 060 / 063 / 064，TDD-18 §6.8）：有可用的声音后空间首页就是这里。
 *
 * 没有本场时是「开始本场」与「连接你的助手」；本场中是当前稿（没有当前稿时是空白输入框）、新稿、常用句与
 * 模式开关，连接卡片收成一行状态。本场进行中另有一扇非激活浮窗（`TwinFloat`）放送出所需的控制。状态与
 * 判定全在 Rust，本页只渲染快照、发命令（ADR-003）。
 */

import { useTranslation } from "react-i18next";

import { useConfirm } from "../../components/ConfirmHost";
import { commands, type TwinSnapshot } from "../../ipc/bindings";
import { ConnectCard, ConnectStatusLine, useConnectWatch } from "./ConnectCard";
import { PhrasesSection, usePhrases } from "./phrases";
import { laneKey, OutputDeviceField } from "./speak-shared";
import {
  CurrentDraftEditor,
  DraftMeta,
  shouldOfferStop,
  twinNoticeKey,
  useTwinSnapshot,
  type TwinReply,
} from "./twin-shared";

export function TwinPanel({ replacing }: { replacing: boolean }) {
  const { t } = useTranslation("workspace");
  const { snapshot, apply } = useTwinSnapshot();
  useConnectWatch(apply);

  if (snapshot === null) {
    return <p className="luna-voice-clone__hint">{t("voiceClone.loading")}</p>;
  }
  return (
    <div className="luna-voice-clone__twin">
      {replacing ? <p className="luna-voice-clone__hint">{t("voiceClone.twin.replacing")}</p> : null}
      {snapshot.phase === "active" ? (
        <Session snapshot={snapshot} apply={apply} />
      ) : (
        <Idle snapshot={snapshot} apply={apply} />
      )}
    </div>
  );
}

/** 没有本场：说明、开场与开场没成的原因（含接管确认），以及「连接你的助手」。 */
function Idle({ snapshot, apply }: { snapshot: TwinSnapshot; apply: (reply: TwinReply) => void }) {
  const { t } = useTranslation("workspace");
  const confirm = useConfirm();
  const opening = snapshot.phase === "opening";
  const notice = snapshot.session.notice;

  const takeover = async () => {
    const ok = await confirm({
      title: t("voiceClone.twin.takeover.title"),
      description: t("voiceClone.twin.takeover.description"),
      confirmLabel: t("voiceClone.twin.takeover.confirm"),
    });
    if (ok) void commands.voiceCloneTwinOpen(true).then(apply);
  };

  return (
    <>
      <p className="luna-voice-clone__hint">{t("voiceClone.twin.intro")}</p>
      {notice !== null ? (
        <p className="luna-voice-clone__notice" role="status">
          {t(twinNoticeKey(notice))}
        </p>
      ) : null}
      {snapshot.problem !== null ? (
        <div className="luna-voice-clone__notice" role="alert">
          <span>{t(`voiceClone.twin.problem.${snapshot.problem.kind}`)}</span>
          {snapshot.problem.kind === "session_active" ? (
            <button type="button" className="luna-btn luna-btn--secondary" onClick={() => void takeover()}>
              {t("voiceClone.twin.takeover.confirm")}
            </button>
          ) : null}
        </div>
      ) : null}
      <div className="luna-voice-clone__actions">
        <button
          type="button"
          className="luna-btn luna-btn--primary"
          disabled={opening}
          onClick={() => void commands.voiceCloneTwinOpen(false).then(apply)}
        >
          {t(opening ? "voiceClone.twin.opening" : "voiceClone.twin.open")}
        </button>
      </div>
      <ConnectCard card={snapshot.connect} />
    </>
  );
}

/** 第一次开场：提示一次可以先说一句披露（PRD-22-053），可改后说出（作为本地稿）或跳过。 */
function DisclosureTip({ text, apply }: { text: string; apply: (reply: TwinReply) => void }) {
  const { t } = useTranslation("workspace");
  return (
    <div className="luna-voice-clone__disclosure" role="status">
      <p>{t("voiceClone.twin.disclosure.body")}</p>
      <blockquote className="luna-voice-clone__draft-text">{text}</blockquote>
      <div className="luna-voice-clone__actions">
        <button
          type="button"
          className="luna-btn luna-btn--primary luna-btn--sm"
          onClick={() => void commands.voiceCloneTwinDisclosure(true).then(apply)}
        >
          {t("voiceClone.twin.disclosure.use")}
        </button>
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void commands.voiceCloneTwinDisclosure(false).then(apply)}
        >
          {t("voiceClone.twin.disclosure.skip")}
        </button>
      </div>
    </div>
  );
}

/** 本场进行中。 */
function Session({ snapshot, apply }: { snapshot: TwinSnapshot; apply: (reply: TwinReply) => void }) {
  const { t } = useTranslation("workspace");
  const phrases = usePhrases();
  const session = snapshot.session;
  const current = session.current;
  const speaking = current?.state === "speaking";
  const lane = laneKey(session.lane);
  const savable = current !== null && !session.slot_free && current.text.trim() !== "";

  return (
    <>
      {snapshot.disclosure_tip !== null ? <DisclosureTip text={snapshot.disclosure_tip} apply={apply} /> : null}
      <ModeBar snapshot={snapshot} apply={apply} />
      {session.mode === "semi_auto" ? <p className="luna-voice-clone__hint">{t("voiceClone.twin.auto_note")}</p> : null}
      <div className="luna-voice-clone__actions">
        {lane !== null ? <span className="luna-voice-clone__hint">{t(lane)}</span> : null}
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void commands.voiceCloneTwinPanel(!snapshot.panel).then(apply)}
        >
          {t(snapshot.panel ? "voiceClone.twin.action.hide_panel" : "voiceClone.twin.action.show_panel")}
        </button>
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void commands.voiceCloneTwinEnd().then(apply)}
        >
          {t("voiceClone.twin.end")}
        </button>
      </div>
      <ConnectStatusLine card={snapshot.connect} />
      {!session.connected ? (
        <p className="luna-voice-clone__warning" role="status">
          {t("voiceClone.twin.disconnected")}
        </p>
      ) : null}
      {session.notice !== null ? (
        <p className="luna-voice-clone__notice" role="alert">
          {t(twinNoticeKey(session.notice))}
        </p>
      ) : null}
      <section className="luna-voice-clone__twin-current" aria-labelledby="luna-voice-clone-twin-current">
        <h3 id="luna-voice-clone-twin-current">{t("voiceClone.twin.current.label")}</h3>
        {current !== null ? (
          <>
            <CurrentDraftEditor
              key={current.draft_id}
              draft={current}
              blank={session.slot_free}
              apply={apply}
              rows={4}
            />
            {session.slot_free ? null : <DraftMeta draft={current} />}
            {speaking ? (
              <p className="luna-voice-clone__playing" role="status">
                {t("voiceClone.twin.speaking")}
              </p>
            ) : null}
          </>
        ) : null}
        <div className="luna-voice-clone__actions">
          {shouldOfferStop(snapshot) ? (
            <button
              type="button"
              className="luna-btn luna-btn--secondary"
              onClick={() => void commands.voiceCloneTwinStop().then(apply)}
            >
              {t("voiceClone.twin.action.stop")}
            </button>
          ) : null}
          {savable ? (
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              onClick={() => void commands.voiceClonePhrasesAdd(current.text).then(phrases.apply)}
            >
              {t("voiceClone.twin.action.save_phrase")}
            </button>
          ) : null}
        </div>
        {session.last !== null ? (
          <p className="luna-voice-clone__hint">
            {t("voiceClone.twin.last", { state: t(`voiceClone.twin.state.${session.last.state}`) })}
          </p>
        ) : null}
      </section>
      <section className="luna-voice-clone__twin-drafts" aria-labelledby="luna-voice-clone-twin-drafts">
        <h3 id="luna-voice-clone-twin-drafts">{t("voiceClone.twin.drafts.title", { count: session.drafts.length })}</h3>
        {session.drafts.length === 0 ? (
          <p className="luna-voice-clone__hint">{t("voiceClone.twin.drafts.empty")}</p>
        ) : (
          <ul className="luna-voice-clone__drafts">
            {session.drafts.map((draft) => (
              <li key={draft.draft_id} className="luna-voice-clone__draft">
                <div>
                  <p className="luna-voice-clone__draft-text">{draft.text}</p>
                  <DraftMeta draft={draft} />
                </div>
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  disabled={!session.slot_free}
                  onClick={() => void commands.voiceCloneTwinSelect(draft.draft_id).then(apply)}
                >
                  {t("voiceClone.twin.action.pick")}
                </button>
              </li>
            ))}
          </ul>
        )}
        {session.slot_free || session.drafts.length === 0 ? null : (
          <p className="luna-voice-clone__hint">{t("voiceClone.twin.drafts.pick_when_free")}</p>
        )}
        {session.ignored > 0 ? (
          <p className="luna-voice-clone__hint">{t("voiceClone.twin.ignored", { count: session.ignored })}</p>
        ) : null}
      </section>
      <PhrasesSection canFill={session.slot_free} applyTwin={apply} phrases={phrases} />
      <OutputDeviceField
        selected={snapshot.output_device}
        devices={snapshot.output_devices}
        disabled={speaking}
        onChanged={() => void commands.voiceCloneTwinState().then(apply)}
      />
      {snapshot.recording_mix === "acoustic" ? (
        <p className="luna-voice-clone__notice" role="status">
          {t("voiceClone.speak.recording.acoustic")}
        </p>
      ) : null}
      <p className="luna-voice-clone__hint">{t("voiceClone.twin.history_note")}</p>
    </>
  );
}

/** 半自动 / 自动：自动期间醒目地显示「自动播放中」（PRD-22-031）。 */
export function ModeBar({ snapshot, apply }: { snapshot: TwinSnapshot; apply: (reply: TwinReply) => void }) {
  const { t } = useTranslation("workspace");
  const mode = snapshot.session.mode;
  return (
    <div className="luna-voice-clone__mode" data-mode={mode} role="status">
      <span className="luna-voice-clone__mode-label">{t(`voiceClone.twin.mode.${mode}`)}</span>
      {snapshot.session.tts_paused && mode === "auto" ? (
        <span className="luna-voice-clone__hint">{t("voiceClone.twin.tts_paused")}</span>
      ) : null}
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        disabled={mode === "arming"}
        onClick={() => void commands.voiceCloneTwinSetAuto(mode === "semi_auto").then(apply)}
      >
        {t(mode === "semi_auto" ? "voiceClone.twin.action.auto" : "voiceClone.twin.action.semi")}
      </button>
    </div>
  );
}
