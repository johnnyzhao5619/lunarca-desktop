/**
 * 隐私与数据页「占用空间」（PRD-09-026 / TDD-12 §11）：这台电脑上各类数据占多少、能清哪几样。
 *
 * - 笔记库是用户的，只报不删；能清的是可重建缓存、回收站与本机模型；
 * - 「重置应用」= 备份旧配置 + 设备级设置回默认 + 清应用缓存，之后重启；不碰笔记库与模型。
 * 全部事实与动作都在 Rust；这里只渲染 DTO 与派发命令（ADR-003）。
 */

import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { InlineDetails } from "../../components/ui/InlineDetails";
import { PathValue } from "../../components/ui/PathDetails";
import { useConfirm } from "../../components/ConfirmHost";
import { commands, type FootprintEntryDto } from "../../ipc/bindings";
import { formatBytes } from "@lunarca/editor-core/format-bytes";
import { useAfterYouTube, useYouTubeLeaveNote } from "../../hooks/use-youtube";
import { goTo } from "../../lib/navigate";
import { vaultErrorText } from "../../lib/vault-error";
import { ActionRow } from "./ActionRow";
import { isRestartBlockCode } from "./restart-block-codes";
import { Loading } from "../../components/ui/Loading";

type ClearAction = "vault_cache" | "vault_trash" | "models";

const CLEAR_ACTIONS: Partial<Record<string, ClearAction>> = {
  vault_cache: "vault_cache",
  vault_trash: "vault_trash",
  models: "models",
};

export function DataFootprintPanel() {
  const { t, i18n } = useTranslation("settings");
  const ask = useConfirm();
  const afterYouTube = useAfterYouTube();
  const youtubeNote = useYouTubeLeaveNote();
  const [entries, setEntries] = useState<FootprintEntryDto[] | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  // 行级反馈：清除动作的结果就写在那一行的按钮旁——写在面板底部离得太远，真机上看起来
  // 像"点了没反应"（2026-09-06）。
  const [rowFeedback, setRowFeedback] = useState<{ id: string; text: string } | null>(null);

  const refresh = useCallback(async () => {
    const result = await commands.dataFootprint();
    setEntries(result.status === "ok" ? result.data.entries : null);
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function runClear(action: ClearAction) {
    const ok = await ask({
      title: t(`footprint.confirm.${action}_title`),
      description: t(`footprint.confirm.${action}`),
      confirmLabel: t(`footprint.confirm.${action}_action`),
      cancelLabel: t("footprint.cancel"),
    });
    if (!ok) {
      return;
    }
    setBusy(action);
    setFeedback(null);
    setRowFeedback(null);
    const say = (text: string) => setRowFeedback({ id: action, text });
    try {
      switch (action) {
        case "vault_cache": {
          const result = await commands.clearVaultCache();
          say(result.status === "ok" ? t("footprint.done.vault_cache") : vaultErrorText(result.error));
          break;
        }
        case "vault_trash": {
          const result = await commands.purge(null);
          say(result.status === "ok" ? t("footprint.done.vault_trash") : vaultErrorText(result.error));
          break;
        }
        case "models": {
          const result = await commands.clearAllLocalModels();
          say(
            result.status === "ok"
              ? t("footprint.done.models", { count: result.data })
              : vaultErrorText(result.error),
          );
          break;
        }
      }
    } finally {
      setBusy(null);
      void refresh();
    }
  }

  async function resetApp() {
    const ok = await ask({
      title: t("footprint.confirm.reset_title"),
      description: t("footprint.confirm.reset"),
      content: youtubeNote,
      confirmLabel: t("footprint.confirm.reset_action"),
      cancelLabel: t("footprint.cancel"),
    });
    if (!ok) {
      return;
    }
    setBusy("reset");
    // 成功时 Rust 保存、重置后直接重启，这里等不到返回；只有失败会回来。
    const result = await afterYouTube(() => commands.resetApp());
    if (result === "cancelled") {
      setBusy(null);
    } else if (result.status === "error") {
      setBusy(null);
      setFeedback(
        isRestartBlockCode(result.error)
          ? t(`footprint.reset_blocked.${result.error}`)
          : vaultErrorText(result.error),
      );
    }
  }

  const size = (item: FootprintEntryDto) =>
    [
      item.bytes === null ? null : formatBytes(item.bytes, i18n.language),
      item.count === null ? null : t("footprint.count", { count: item.count }),
    ]
      .filter(Boolean)
      .join(" · ") || "—";

  return (
    <>
      {entries === null ? (
        <Loading />
      ) : (
        <ul className="luna-settings-group__items">
          {/* 只列有东西可做或用户会问的四样；其余（设置文件、本机记录）在下面的位置清单里。 */}
          {entries
            .filter((item) => item.id === "vault" || CLEAR_ACTIONS[item.id])
            .map((item) => {
              const action = CLEAR_ACTIONS[item.id];
              return (
                <ActionRow
                  key={item.id}
                  title={t(`footprint.entry.${item.id}`)}
                  desc={size(item)}
                  below={
                    rowFeedback?.id === item.id ? (
                      <p className="luna-settings-field__desc" role="status">
                        {rowFeedback.text}
                      </p>
                    ) : null
                  }
                >
                  {item.id === "models" ? (
                    <button
                      type="button"
                      className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={() => goTo("settings://ai/models")}
                    >
                      {t("footprint.action.manage")}
                    </button>
                  ) : null}
                  {action && item.clearable ? (
                    <button
                      type="button"
                      className="luna-btn luna-btn--secondary luna-btn--sm"
                      disabled={busy !== null}
                      onClick={() => void runClear(action)}
                    >
                      {t(`footprint.action.${action}`)}
                    </button>
                  ) : null}
                </ActionRow>
              );
            })}
          <ActionRow
            title={t("footprint.reset_title")}
            desc={t("footprint.reset_desc")}
            below={
              feedback ? (
                <p className="luna-field-error" role="alert">
                  {feedback}
                </p>
              ) : null
            }
          >
            <button
              type="button"
              className="luna-btn luna-btn--danger luna-btn--sm"
              disabled={busy !== null}
              onClick={() => void resetApp()}
            >
              {t("footprint.action.reset")}
            </button>
          </ActionRow>
        </ul>
      )}
      {entries?.some((item) => item.path !== null) ? (
        <InlineDetails summary={t("footprint.locations")}>
          {entries.map((item) =>
            item.path ? (
              <div key={item.id}>
                <strong>{t(`footprint.entry.${item.id}`)}</strong>
                <PathValue path={item.path} />
              </div>
            ) : null,
          )}
          <p>{t("footprint.uninstall_hint")}</p>
        </InlineDetails>
      ) : null}
    </>
  );
}
