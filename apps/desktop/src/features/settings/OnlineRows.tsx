/**
 * 隐私与数据页「现在会联网的」：每一样此刻是什么状态、去哪改。
 *
 * 只读已有的权威状态（算力、同步总览、设置、YouTube 连接），不在这里重判一遍；开关仍只在各自那一处。
 */
import { useContext } from "react";
import { useTranslation } from "react-i18next";
import { useComputeStatus } from "../../hooks/use-compute-status";
import { syncIsSelected, useSyncOverview } from "../../hooks/use-sync-overview";
import { useYouTube } from "../../hooks/use-youtube";
import { goTo } from "../../lib/navigate";
import { ActionRow } from "./ActionRow";
import { runsOnServer } from "./ComputeCard";
import { SettingsFieldContext } from "./settings-field-context";
import { TRANSCRIPTION_CONSENT_KEY } from "./TranscriptionConsentRow";

export function OnlineRows() {
  const { t } = useTranslation("settings");
  const controller = useContext(SettingsFieldContext);
  const compute = useComputeStatus();
  const sync = useSyncOverview();
  const youtube = useYouTube().status;
  const isOn = (key: string) => {
    const value = controller?.specs.find((spec) => spec.key === key)?.current_value;
    return value?.kind === "bool" && value.value;
  };
  // 严格本地开着时，下面每一样都已断开：说这一句就够，不再逐行重复。
  if (isOn("privacy.strict_local")) {
    return (
      <ul className="luna-settings-group__items">
        <ActionRow title={t("online.strict_local")} />
      </ul>
    );
  }

  const aiOnline = compute?.routes.some((route) => route.location === "server") ?? false;
  const transcribing =
    compute !== null &&
    runsOnServer(compute.location) &&
    compute.transcription_server_blocker === null &&
    isOn(TRANSCRIPTION_CONSENT_KEY);
  const synced =
    sync && sync.gate === "ready" && !sync.paused ? sync.vaults.filter(syncIsSelected).length : 0;

  const rows = [
    { id: "ai", on: aiOnline, route: "settings://ai/compute" },
    { id: "transcription", on: transcribing, route: `settings://ai/${TRANSCRIPTION_CONSENT_KEY}` },
    { id: "sync", on: synced > 0, route: "settings://account/sync" },
    { id: "update", on: isOn("update.check_on_launch"), route: "settings://general/update.check_on_launch" },
    // 没连过的人不必知道有这一项。
    ...(youtube?.connected ? [{ id: "youtube", on: true, route: "creator://channel" }] : []),
  ];

  return (
    <ul className="luna-settings-group__items">
      {rows.map(({ id, on, route }) => (
        <ActionRow
          key={id}
          title={t(`online.${id}.title`)}
          desc={t(on ? `online.${id}.on` : `online.${id}.off`, { count: synced })}
        >
          <button
            type="button"
            className="luna-btn luna-btn--secondary luna-btn--sm"
            aria-label={t("online.change_named", { name: t(`online.${id}.title`) })}
            onClick={() => goTo(route)}
          >
            {t("online.change")}
          </button>
        </ActionRow>
      ))}
      <ActionRow title={t("online.on_demand.title")} desc={t("online.on_demand.desc")} />
    </ul>
  );
}
