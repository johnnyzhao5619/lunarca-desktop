/** 录音 HUD 与字幕窗共用的那一条横幅（PRD-04-003）：一句结论、译文停了的恢复办法，原因点开看。 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { goTo } from "../../lib/navigate";
import { recordingBanners, type RecordingBanner, type RecordingBannerInput } from "./recording-banner";

export interface RecordingBannerBarProps extends RecordingBannerInput {
  /** 译文停了之后接着译。 */
  onRetryTranslate: () => void;
}

export function RecordingBannerBar({ onRetryTranslate, ...input }: RecordingBannerBarProps) {
  const { t } = useTranslation("recording");
  const [open, setOpen] = useState(false);
  const banners = recordingBanners(input);
  const [banner] = banners;
  if (!banner) return null;
  const reasonOf = ({ reason }: RecordingBanner) =>
    t(`banner.reason.${reason}`, { defaultValue: t("banner.reason.generic") });
  const recovery = {
    download_model: { label: t("banner.recovery.download_model"), run: () => goTo("settings://ai/models") },
    sign_in: { label: t("common:failure.action.sign_in"), run: () => goTo("settings://account") },
    retry: { label: t("common:action.retry"), run: onRetryTranslate },
    none: null,
  }[banner.recovery ?? "none"];
  return (
    <aside className="luna-rec-hud__banner" role="status" data-tier={banner.tier}>
      <span className="luna-rec-hud__flat-marker" aria-hidden="true" />
      <span>{t(`banner.${banner.headline}`)}</span>
      {recovery && (
        <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={recovery.run}>
          {recovery.label}
        </button>
      )}
      <button
        type="button"
        className="luna-rec-hud__banner-why"
        aria-expanded={open}
        onClick={() => setOpen((current) => !current)}
      >
        {t("banner.why")}
      </button>
      {open && (
        <ul className="luna-rec-hud__banner-reasons">
          {banners.map((item) => (
            <li key={`${item.headline}-${item.reason}`}>{reasonOf(item)}</li>
          ))}
          {banner.recovery === "download_model" && <li>{t("banner.resumes")}</li>}
          {banner.recovery === "none" && <li>{t("banner.notThisSession")}</li>}
          {banners.every((item) => item.catchesUp) && <li>{t("banner.catchesUp")}</li>}
        </ul>
      )}
    </aside>
  );
}
