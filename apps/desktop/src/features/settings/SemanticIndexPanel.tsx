/**
 * 语义索引（PRD-16-028/029、ADR-027）：平时由后台自己补建，只有要用户决定时才打开这一屏——没下载
 * 模型、建索引要把正文发到服务端、或可以改由本机生成（ADR-187 ⑦）。
 *
 * 全量建库是十分钟级的任务：给篇数与预计时长、可取消，结束发通知。在云端建还写明约要多少额度
 * （PRD-13-040 ②；问不到就不写，不挡路）。判定与代价都由 Rust 下发。
 */

import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  commands,
  events,
  type EmbedPreflightDto,
  type EmbedProgress,
  type UsageEstimateDto,
} from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";
import { goTo } from "../../lib/navigate";
import { estimateLine, estimateNeed } from "../../lib/task-estimate";
import { useConfirm } from "../../components/ConfirmHost";

/** 把秒数说成人话（「约 12 分钟」比「731 秒」可决策）：返回 i18n key 与它的计数。 */
function etaKey(seconds: number): { key: string; count: number } {
  if (seconds < 60) return { key: "semantic.etaSeconds", count: seconds };
  if (seconds < 3600) return { key: "semantic.etaMinutes", count: Math.round(seconds / 60) };
  return { key: "semantic.etaHours", count: Math.round((seconds / 3600) * 10) / 10 };
}

export function SemanticIndexPanel() {
  const { t, i18n } = useTranslation("settings");
  const [state, setState] = useState<EmbedPreflightDto | null>(null);
  const [progress, setProgress] = useState<EmbedProgress | null>(null);
  const [estimate, setEstimate] = useState<UsageEstimateDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const confirm = useConfirm();

  const refresh = useCallback(async () => {
    const [preflight, running] = await Promise.all([
      commands.embedPreflight(),
      commands.embedRebuildStatus(),
    ]);
    if (preflight.status === "ok") setState(preflight.data);
    else setError(vaultErrorText(preflight.error));
    setProgress(running.status === "ok" ? running.data : null);
  }, []);

  useEffect(() => {
    void refresh();
    // 进度是流、快照是状态：重挂载靠 `embedRebuildStatus` 恢复，运行期靠事件推进。
    const unlisten = events.embedProgress.listen((event) => {
      setProgress(event.payload.finished ? null : event.payload);
      if (event.payload.finished) void refresh();
    });
    return () => {
      void unlisten.then((dispose) => dispose());
    };
  }, [refresh]);

  // 要不要花云端额度由 Rust 判：在本机建、或云端那一套用不上，都答 `null`。
  const pending = state && !state.running ? state.pending : 0;
  useEffect(() => {
    setEstimate(null);
    if (pending === 0) return;
    let live = true;
    void commands.taskEstimate({ kind: "build_index" }).then(
      (answer) => { if (live) setEstimate(answer); },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [pending]);

  /** 约要多少额度；够就说从哪里扣，不够就另起一行说原因。 */
  const quotaLines = () => {
    if (!estimate) return [];
    const { outcome } = estimate;
    return outcome.state === "insufficient"
      ? [estimateNeed(estimate, t, i18n.language), t(`cloud:estimate.short.${outcome.reason}.title`)]
      : [estimateLine(estimate, t, i18n.language)];
  };

  const run = (command: Promise<{ status: "ok" } | { status: "error"; error: string }>) => {
    setError(null);
    void command.then((result) => {
      if (result.status === "error") setError(vaultErrorText(result.error));
      void refresh();
    });
  };

  const etaText = (seconds: number) => {
    const eta = etaKey(seconds);
    return t(eta.key, { count: eta.count });
  };

  const body = () => {
    if (state === null) return null;
    if (!state.available) {
      // 「没装」与「引擎不可用」是两件事：把「没跑」说成「没装」会引导用户去重装已装好的模型。
      const missing = state.readiness === "not_installed" && state.model.length > 0;
      const reason = missing ? "semantic.missingModel" : `semantic.blocked.${state.readiness}`;
      return (
        <>
          <p>{t(reason, { model: state.model })}</p>
          <p className="luna-settings-panel__hint">
            {t(missing ? "semantic.missingWhy" : `semantic.blocked.${state.readiness}_hint`)}
          </p>
          <div className="luna-settings-panel__actions">
            <button
              type="button"
              className="luna-btn luna-btn--primary"
              onClick={() =>
                goTo(state.readiness === "server_unavailable" ? "settings://account" : "settings://ai/models")
              }
            >
              {t(
                missing
                  ? "semantic.openModels"
                  : state.readiness === "server_unavailable"
                    ? "semantic.openAccount"
                    : "semantic.openAi",
              )}
            </button>
          </div>
        </>
      );
    }
    if (progress !== null || state.running) {
      return (
        <div className="luna-semantic-index__progress" role="status">
          <progress className="luna-progress" value={progress?.done} max={progress?.total} />
          {progress ? (
            <span>
              {t("semantic.progress", { done: progress.done, total: progress.total })}
              {progress.failed > 0 ? t("semantic.progressFailed", { count: progress.failed }) : null}
            </span>
          ) : null}
          <button
            type="button"
            className="luna-btn luna-btn--secondary"
            onClick={() => void commands.embedRebuildCancel()}
          >
            {t("semantic.cancel")}
          </button>
        </div>
      );
    }
    const switchCost = state.switch_to_local;
    return (
      <>
        <p>
          {state.server_blocked
            ? t("semantic.serverBlocked")
            : state.pending > 0
              ? t("semantic.standardPending", { count: state.pending })
              : t("semantic.standardReady")}
        </p>
        {state.pending > 0 && !state.server_blocked ? (
          <div className="luna-settings-panel__actions">
            <button
              type="button"
              className="luna-btn luna-btn--primary"
              onClick={() => run(commands.embedRebuildStart())}
            >
              {t("semantic.build", { count: state.pending })}
            </button>
            {/* 数据去向与代价摆在按钮旁：上传正文的事不能点了才知道。 */}
            <span className="luna-settings-panel__hint">
              {[
                state.server_hosted ? t("semantic.serverHint") : "",
                t("semantic.eta", { eta: etaText(state.eta_seconds) }),
              ]
                .filter(Boolean)
                .join(" ")}
            </span>
            {quotaLines().map((line) => line && <span key={line} className="luna-settings-panel__hint">{line}</span>)}
          </div>
        ) : null}
        {switchCost ? (
          <div className="luna-settings-panel__actions">
            <button
              type="button"
              className="luna-btn luna-btn--secondary"
              onClick={() => {
                void confirm({
                  title: t("semantic.switchToLocalTitle"),
                  description: t("semantic.switchToLocalBody", {
                    notes: switchCost.notes,
                    eta: etaText(switchCost.eta_seconds),
                  }),
                  confirmLabel: t("semantic.switchToLocalConfirm"),
                  destructive: false,
                }).then((ok) => {
                  if (ok) run(commands.embedSwitchToLocal());
                });
              }}
            >
              {t("semantic.switchToLocal")}
            </button>
            {state.server_blocked ? null : (
              <span className="luna-settings-panel__hint">{t("semantic.switchToLocalHint")}</span>
            )}
          </div>
        ) : null}
      </>
    );
  };

  return (
    <>
      {body()}
      {error ? (
        <p className="luna-field-error" role="alert">
          {error}
        </p>
      ) : null}
    </>
  );
}
