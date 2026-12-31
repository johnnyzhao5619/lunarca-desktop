/**
 * 一份库的冲突清单（PRD-13-046、ADR-148 ②）：还没处理的冲突副本，与还撤得回的自动合并。
 *
 * 副本逐篇打开，对比与「保留哪份」在笔记顶部的横幅里做；附件没有横幅，用默认应用打开看。没打开的库只说有几个。数据全在同步总览里，
 * 处理完随下一份总览消失。
 */

import { useTranslation } from "react-i18next";
import { InlineDetails } from "../../components/ui/InlineDetails";
import { commands, type VaultSyncDto } from "../../ipc/bindings";
import { formatDateTime } from "../../lib/format-datetime";
import { goTo } from "../../lib/navigate";

const isNote = (path: string) => /\.md$/i.test(path);
const noteName = (path: string) => (path.split("/").pop() ?? path).replace(/\.md$/i, "");

export function SyncConflicts({ vault, onUndo }: {
  vault: VaultSyncDto;
  onUndo: (fileId: string) => void;
}) {
  const { t, i18n } = useTranslation("cloud");
  const { t: tCommon } = useTranslation("common");
  const { conflict_copies: copies, auto_merges: merges, is_open: open } = vault;

  const openButton = (path: string) => (
    <button
      type="button"
      className="luna-btn luna-btn--secondary luna-btn--sm"
      onClick={() => (isNote(path) ? goTo(`notes://${path}`) : void commands.openVaultPath(path))}
    >
      {tCommon("action.open")}
    </button>
  );

  return (
    <>
      {copies.length > 0 ? (
        <p className="cloud-sync__notice" data-tone="muted" role="status">
          {t("sync.conflict_copies", { count: copies.length })}
        </p>
      ) : null}
      {open && copies.length > 0 ? (
        <ul className="cloud-sync__conflicts">
          {copies.map((path) => (
            <li key={path}>
              <span title={path}>{noteName(path)}</span>
              {openButton(path)}
            </li>
          ))}
        </ul>
      ) : null}
      {open && merges.length > 0 ? (
        <InlineDetails summary={t("sync.auto_merged", { count: merges.length })}>
          <ul className="cloud-sync__conflicts">
            {merges.map((merge) => (
              <li key={merge.file_id}>
                <span title={merge.path}>{noteName(merge.path)}</span>
                <time>{formatDateTime(merge.at_ms ?? 0, i18n.language)}</time>
                {openButton(merge.path)}
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary luna-btn--sm"
                  onClick={() => onUndo(merge.file_id)}
                >
                  {t("sync.undo_merge")}
                </button>
              </li>
            ))}
          </ul>
        </InlineDetails>
      ) : null}
    </>
  );
}
