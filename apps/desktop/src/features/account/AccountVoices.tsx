import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { useConfirm } from "../../components/ConfirmHost";
import { commands, type CloudError, type VoiceDto } from "../../ipc/cloud-bindings";
import { errorText } from "../../lib/cloud-error";

/** 状态文案的键：删除中优先，否则按当前云端声线；还没有云端声线为 `no_cloud`。 */
function statusKey(voice: VoiceDto): string {
  if (voice.deleting) return "deleting";
  return voice.cloud?.state ?? "no_cloud";
}

/**
 * 账户页的「我的声音」（PRD-22-008）：列出本人的声音，可请接收方删除。
 *
 * 不依赖语音克隆应用是否安装——没装或已卸载也能进来清理；登录与联网约束由 Rust 命令给出
 * （严格本地在发请求前拦截，以错误码返回）。
 */
export function AccountVoices() {
  const { t } = useTranslation("cloud");
  const ask = useConfirm();
  const mounted = useRef(false);
  const [voices, setVoices] = useState<VoiceDto[] | null>(null);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<CloudError | null>(null);
  /** 删除被拒、因为创建结果还在核对（409 `voice_unavailable`）：说明稍后再删，不当成通用错误。 */
  const [stillCreating, setStillCreating] = useState<string | null>(null);

  const load = useCallback(async () => {
    setBusy(true);
    const result = await commands.accountVoices();
    if (!mounted.current) return;
    if (result.status === "ok") {
      setVoices(result.data);
      setError(null);
    } else {
      setError(result.error);
    }
    setBusy(false);
  }, []);

  useEffect(() => {
    mounted.current = true;
    void load();
    return () => { mounted.current = false; };
  }, [load]);

  async function remove(voice: VoiceDto) {
    if (busy) return;
    if (!await ask({
      title: t("voices.delete_title"),
      description: t("voices.delete_description"),
      confirmLabel: t("voices.delete"),
    })) return;
    setBusy(true);
    setStillCreating(null);
    const result = await commands.accountDeleteVoice(voice.id);
    if (!mounted.current) return;
    if (
      result.status === "error"
      && result.error.code === "server"
      && result.error.status === 409
      && result.error.error_code === "voice_unavailable"
    ) {
      setStillCreating(voice.id);
      setBusy(false);
      return;
    }
    if (result.status === "ok") {
      // 重新取列表：删完即撤销的条目由 Rust 从列表里去掉，这里不按状态自己判断。
      await load();
      return;
    }
    setError(result.error);
    setBusy(false);
  }

  return (
    <div aria-busy={busy}>
      <div className="luna-settings-panel__row">
        <span className="luna-settings-panel__row-title">{t("voices.title")}</span>
        <button
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          disabled={busy}
          onClick={() => void load()}
        >
          {t("voices.refresh")}
        </button>
      </div>
      {voices === null ? (
        error ? null : <p className="luna-empty" role="status">{t("voices.loading")}</p>
      ) : voices.length === 0 ? (
        <p className="luna-empty">{t("voices.empty")}</p>
      ) : (
        <ul className="luna-settings-panel__rows">
          {voices.map((voice) => (
            <li key={voice.id} className="luna-settings-panel__row">
              <div className="luna-settings-panel__row-label">
                <span className="luna-settings-panel__row-title">{voice.label}</span>
                <p className="luna-settings-panel__row-desc">
                  {[
                    t(`workspace:voiceClone.voice.status.${statusKey(voice)}.label`),
                    t(`workspace:voiceClone.voice.status.${statusKey(voice)}.next`),
                  ].join(" · ")}
                </p>
              </div>
              <div className="luna-settings-panel__actions">
                {voice.deleting ? null : (
                  <button
                    type="button"
                    className="luna-btn luna-btn--danger-subtle luna-btn--sm"
                    disabled={busy}
                    onClick={() => void remove(voice)}
                  >
                    {t("voices.delete")}
                  </button>
                )}
              </div>
            </li>
          ))}
        </ul>
      )}
      {stillCreating ? (
        <p className="luna-settings-panel__row-desc" role="status">
          {t("voices.delete_still_creating")}
        </p>
      ) : null}
      {error ? <p className="luna-field-error" role="alert">{errorText(error, t)}</p> : null}
    </div>
  );
}
