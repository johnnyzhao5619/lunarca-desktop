/**
 * 「连接 YouTube 频道」（PRD-19-048）：先说清读什么、不做什么，再到系统浏览器里授权；账号下有几个
 * 频道时问一句。拒绝、取消或关掉都当没连过——撤销与清理在 Rust。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";

import { commands, type YouTubeChannelRef, type YouTubeConnect, type YouTubeProblem } from "../../ipc/bindings";
import { useDialogBehavior } from "../../hooks/use-dialog-behavior";
import { ExternalLink } from "../../components/ui/ExternalLink";
import { GOOGLE_PRIVACY_URL, LUNARCA_PRIVACY_URL, YOUTUBE_TERMS_URL } from "./youtube-links";
import { settleYouTube } from "../../hooks/use-youtube";
import { formatDayTime } from "../../lib/format-datetime";

type Step =
  | { at: "intro"; problem: YouTubeProblem | null }
  | { at: "waiting" }
  | { at: "choose"; channels: YouTubeChannelRef[]; picked: string; busy: boolean }
  | { at: "no_channel" };

const chooseStep = (channels: YouTubeChannelRef[]): Step => ({
  at: "choose",
  channels,
  picked: channels[0]?.id ?? "",
  busy: false,
});

export interface YouTubeConnectDialogProps {
  /** 数字到期删掉之后重新认频道：直接从「连接哪个频道？」开始。 */
  channels?: YouTubeChannelRef[];
  onConnected: () => void;
  onClose: () => void;
}

export function YouTubeConnectDialog({ channels, onConnected, onClose }: YouTubeConnectDialogProps) {
  const { t, i18n } = useTranslation("workspace");
  const [step, setStep] = useState<Step>(() => (channels ? chooseStep(channels) : { at: "intro", problem: null }));
  /** 关掉之后才回来的结果不再理会。 */
  const open = useRef(true);
  useEffect(() => {
    open.current = true;
    return () => {
      open.current = false;
    };
  }, []);

  const close = useCallback(() => {
    void commands.youtubeCancelConnect();
    onClose();
  }, [onClose]);
  const continueRef = useRef<HTMLButtonElement>(null);
  const dialogRef = useDialogBehavior<HTMLDivElement>({ onClose: close, initialFocusRef: continueRef });

  const settle = async (request: ReturnType<typeof commands.youtubeConnect>) => {
    const reply = await request;
    if (!open.current) return;
    const outcome: YouTubeConnect = reply.status === "ok" ? reply.data : { kind: "failed", problem: { kind: "failed" } };
    switch (outcome.kind) {
      case "connected":
        await settleYouTube();
        onConnected();
        return;
      case "choose":
        setStep(chooseStep(outcome.channels));
        return;
      case "no_channel":
        setStep({ at: "no_channel" });
        return;
      case "cancelled":
        onClose();
        return;
      case "failed":
        // 重新认频道不走授权：回到「我的频道」，那里还有「选频道…」。
        if (channels) onClose();
        else setStep({ at: "intro", problem: outcome.problem });
    }
  };

  const connect = () => {
    setStep({ at: "waiting" });
    void settle(commands.youtubeConnect());
  };

  const titles = {
    intro: t("creator.youtube.connect.title"),
    waiting: t("creator.youtube.connect.waiting"),
    choose: t("creator.youtube.connect.choose"),
    no_channel: t("creator.youtube.connect.noChannel"),
  };

  const cancel = (
    <button type="button" className="luna-btn luna-btn--secondary" onClick={close}>
      {t("common:action.cancel")}
    </button>
  );

  return createPortal(
    <div className="luna-overlay" role="presentation">
      {/* 每一步是一张新卡：上一步的按钮没了，焦点要重新落进来。 */}
      <div
        key={step.at}
        ref={dialogRef}
        className="luna-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="youtube-connect-title"
      >
        <header className="luna-dialog__header">
          <h3 id="youtube-connect-title">{titles[step.at]}</h3>
          {step.at === "waiting" ? (
            <p>
              <span className="luna-spinner" aria-hidden="true" /> {t("creator.youtube.connect.waitingHint")}
            </p>
          ) : null}
        </header>
        {step.at === "intro" ? (
          <>
            {step.problem ? (
              <p className="luna-field-error" role="alert">
                {step.problem.kind === "quota"
                  ? t("creator.youtube.problem.quota", {
                      when: formatDayTime(step.problem.resumes_ms, Date.now(), i18n.language),
                    })
                  : t("creator.youtube.connect.failed")}
              </p>
            ) : null}
            <ul className="luna-youtube__promises">
              <li>{t("creator.youtube.connect.reads")}</li>
              <li>{t("creator.youtube.connect.untouched")}</li>
              <li>{t("creator.youtube.connect.stays")}</li>
            </ul>
            <p className="luna-creator-page__hint">{t("creator.youtube.connect.consent")}</p>
            <div className="luna-youtube__links">
              <ExternalLink href={YOUTUBE_TERMS_URL} label={t("creator.youtube.terms")} />
              <ExternalLink href={GOOGLE_PRIVACY_URL} label={t("creator.youtube.connect.googlePrivacy")} />
              <ExternalLink href={LUNARCA_PRIVACY_URL} label={t("creator.youtube.privacy")} />
            </div>
            <div className="luna-dialog__actions">
              {cancel}
              <button ref={continueRef} type="button" className="luna-btn luna-btn--primary" onClick={connect}>
                {t("creator.youtube.connect.continue")}
              </button>
            </div>
          </>
        ) : null}
        {step.at === "waiting" ? (
          <div className="luna-dialog__actions">
            {cancel}
            <button
              type="button"
              className="luna-btn luna-btn--secondary"
              onClick={() => void commands.youtubeReopenBrowser()}
            >
              {t("creator.youtube.connect.reopen")}
            </button>
          </div>
        ) : null}
        {step.at === "choose" ? (
          <>
            <div className="luna-youtube__choices" role="radiogroup" aria-labelledby="youtube-connect-title">
              {step.channels.map((channel) => (
                <label key={channel.id}>
                  <input
                    type="radio"
                    name="youtube-channel"
                    checked={step.picked === channel.id}
                    onChange={() => setStep({ ...step, picked: channel.id })}
                  />
                  <span>{channel.title}</span>
                </label>
              ))}
            </div>
            <div className="luna-dialog__actions">
              {cancel}
              <button
                type="button"
                className="luna-btn luna-btn--primary"
                disabled={step.busy}
                aria-busy={step.busy}
                onClick={() => {
                  setStep({ ...step, busy: true });
                  void settle(commands.youtubeChooseChannel(step.picked));
                }}
              >
                {t("creator.youtube.connect.pick")}
              </button>
            </div>
          </>
        ) : null}
        {step.at === "no_channel" ? (
          <div className="luna-dialog__actions">
            <button type="button" className="luna-btn luna-btn--secondary" onClick={close}>
              {t("common:action.close")}
            </button>
            <button type="button" className="luna-btn luna-btn--primary" onClick={connect}>
              {t("creator.youtube.connect.otherAccount")}
            </button>
          </div>
        ) : null}
      </div>
    </div>,
    document.body,
  );
}
