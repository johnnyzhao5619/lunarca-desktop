/**
 * 空库用途卡里的「做视频」（PRD-06-066、PRD-19-036）：没装「创作」就先走同一张安装确认框，
 * 装好、生效后直接打开示例项目，不停在应用页。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";

import type { AppDto } from "../../ipc/bindings";
import { useApps } from "../../hooks/use-apps";
import { openExampleProject } from "../creator/open-example";
import { useAppActions } from "./use-app-actions";

export function VideoStarter() {
  const creator = useApps().find((app) => app.id === "creator");
  return creator ? <StarterRow app={creator} /> : null;
}

function StarterRow({ app }: { app: AppDto }) {
  const { t } = useTranslation("workspace");
  const [opening, setOpening] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const open = async () => {
    setOpening(true);
    setError(null);
    setError(await openExampleProject());
    setOpening(false);
  };
  const actions = useAppActions(app, { then: { confirmLabel: t("apps.starter.confirm"), run: () => void open() } });
  const problem = actions.notice ? t(actions.notice) : error;
  return (
    <div className="luna-apps__starter">
      <span className="luna-apps__card-text">
        <span className="luna-apps__card-name">{t("apps.starter.title")}</span>
        <span className="luna-apps__card-summary">{t("apps.starter.hint")}</span>
      </span>
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        disabled={actions.busy || opening}
        onClick={actions.primary?.run}
      >
        {t("apps.starter.example")}
      </button>
      {problem ? (
        <p className="luna-apps__error" role="alert">
          {problem}
        </p>
      ) : null}
    </div>
  );
}
