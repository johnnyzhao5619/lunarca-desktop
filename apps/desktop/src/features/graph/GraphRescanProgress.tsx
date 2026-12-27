/** 补齐标签在跑时的一条进度与取消（PRD-06-035b）：知识库侧栏顶上唯一一处，在哪个分区都看得到。 */

import { useTranslation } from "react-i18next";
import type { GraphController } from "./use-graph-controller";

export function GraphRescanProgress({ controller }: { controller: GraphController }) {
  const { t } = useTranslation("workspace");
  const { rescanProgress: progress, cancelRescan } = controller;
  if (progress === null) return null;
  const { scope, done, total, failed } = progress;
  return (
    <div className="luna-rescan-progress" role="status" aria-live="polite">
      <span>
        {scope === null
          ? t("graph.rescanRunning", { done, total })
          : t("graph.rescanRunningScoped", { folder: scope, done, total })}
      </span>
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        title={t("graph.rescanCancelHint")}
        onClick={cancelRescan}
      >
        {t("graph.rescanCancel")}
      </button>
      <progress className="luna-progress" max={total} value={done} />
      {failed > 0 && (
        <p className="luna-field-error">{t("graph.rescanFailed", { count: failed })}</p>
      )}
    </div>
  );
}
