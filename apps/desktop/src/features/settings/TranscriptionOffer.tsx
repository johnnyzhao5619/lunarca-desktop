/**
 * 一次性「要用云端转写吗」（ADR-187 ⑤ / PRD-04-070）。
 *
 * 登录成功后的账户页与第一次录音时的录音面板挂的是这同一张卡：同一句话、同一个键、
 * 同一条应答命令。该不该出由 Rust 的 `transcription_offer` 说了算（ADR-003）；这里只前置
 * **询问**——不答就是没同意，音频不外发（ADR-038 ④）。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "../../ipc/bindings";
import { refreshComputeStatus, useComputeStatus } from "../../hooks/use-compute-status";
import { vaultErrorText } from "../../lib/vault-error";
import "./compute-card.css";

export function TranscriptionOffer() {
  const { t } = useTranslation("settings");
  const status = useComputeStatus();
  const [error, setError] = useState<string | null>(null);
  if (!status?.transcription_offer) return null;

  const answer = (useServer: boolean) => {
    setError(null);
    void commands.computeResolveTranscriptionOffer(useServer).then((result) => {
      if (result.status !== "ok") setError(vaultErrorText(result.error));
      void refreshComputeStatus();
    });
  };

  return (
    // `data-no-drag`：录音面板整窗可拖，这两个按钮得点得动。
    <div className="luna-compute-card__handover" role="note" data-no-drag>
      <p className="luna-compute-card__handover-title">{t("compute_card.transcription_offer.title")}</p>
      <p>{t("compute_card.transcription_offer.body")}</p>
      <div className="luna-compute-card__actions">
        <button type="button" className="luna-btn luna-btn--primary" onClick={() => answer(true)}>
          {t("compute_card.transcription_offer.accept")}
        </button>
        <button type="button" className="luna-btn luna-btn--secondary" onClick={() => answer(false)}>
          {t("compute_card.transcription_offer.keep")}
        </button>
      </div>
      {error ? <p role="alert">{error}</p> : null}
    </div>
  );
}
