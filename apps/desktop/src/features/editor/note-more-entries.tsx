/**
 * 编辑器「⋯」里对**这一篇**做的五件事（PRD-06-014）：移动、书签、在提词器中打开、就这篇提问、删除。
 *
 * 移动、书签、删除跟文件树与清单的右键是同一条（`note-file-entries.tsx`）；这里只把候选文件夹、书签
 * 状态与提词器开没开取来，把做完之后的事交回宿主。
 */

import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { MessageIcon, ScrollTextIcon } from "@lunarca/editor-core/Icon";
import { useAppEnabled } from "../../hooks/use-apps";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { commands } from "../../ipc/bindings";
import type { ContextMenuEntry } from "../../lib/context-menu";
import { afterEditorsSaved } from "../../lib/editor-save-guard";
import { folderChoices, groupByFolder } from "../../lib/note-folder-tree";
import { vaultErrorText } from "../../lib/vault-error";
import { openInTeleprompter } from "../teleprompter/teleprompter-actions";
import { announceRelocation } from "../undo/undo-receipt";
import { bookmarkEntry, deleteEntry, moveToEntry, useVaultBookmarks } from "./note-file-entries";

export interface NoteMoreOptions {
  /** `null` = 还没落盘，或这扇窗里不给（另一个笔记库）：一条都没有。 */
  path: string | null;
  /** 能不能移动：项目的主页、研究与脚本跟着项目走。 */
  movable: boolean;
  onStatus: (message: string) => void;
  /** 已经搬到 `to`。 */
  onMoved: (to: string, from: string) => void;
  /** 已经删掉。宿主没有接住它的地方就不给，也就没有「删除」。 */
  onDeleted?: () => void;
}

export interface NoteMoreEntries {
  /** 整理这个文件：移动、书签。 */
  file: ContextMenuEntry[];
  /** 拿它去别处用：提词器、提问。 */
  open: ContextMenuEntry[];
  remove: ContextMenuEntry[];
}

export function useNoteMoreEntries({ path, movable, onStatus, onMoved, onDeleted }: NoteMoreOptions): NoteMoreEntries {
  const { t } = useTranslation(["common", "workspace", "editor"]);
  const bookmarks = useVaultBookmarks();
  const teleprompter = useAppEnabled("teleprompter");
  const canMove = path !== null && movable;

  // 菜单一点就要弹出来，文件夹得先取好；库里有变化再取一次。
  const [dirs, setDirs] = useState<readonly string[]>([]);
  const loadDirs = useCallback(() => {
    void commands.vaultListDirs("").then((result) => {
      if (result.status === "ok") setDirs(result.data);
    });
  }, []);
  useEffect(() => {
    if (canMove) loadDirs();
  }, [canMove, loadDirs]);
  useVaultReload(loadDirs, { enabled: canMove });
  const choices = useMemo(() => folderChoices(groupByFolder([], "", dirs), ""), [dirs]);

  if (path === null) return { file: [], open: [], remove: [] };

  async function move(from: string, targetDir: string) {
    const result = await afterEditorsSaved(
      () => commands.vaultMoveInto([from], targetDir),
      () => ({ status: "error" as const, error: t("common:saveBlocksMove") }),
    );
    if (result.status === "error") return onStatus(vaultErrorText(result.error));
    const { moved, failed, receipt } = result.data;
    announceRelocation(receipt);
    if (failed.length > 0) onStatus(vaultErrorText(failed[0].error));
    for (const entry of moved) onMoved(entry.to, entry.from);
  }

  const isNote = path.toLowerCase().endsWith(".md");
  return {
    file: [
      movable &&
        moveToEntry(
          { choices, rootLabel: t("common:menu.folderRoot"), onMove: (dir) => void move(path, dir) },
          [path],
          t,
        ),
      bookmarkEntry(bookmarks, path, t, onStatus),
    ],
    open: [
      isNote &&
        teleprompter && {
          kind: "action",
          id: "teleprompter",
          label: t("editor:more.teleprompter"),
          icon: <ScrollTextIcon size={13} />,
          onSelect: () => {
            void openInTeleprompter(path).then((error) => {
              if (error !== null) onStatus(error);
            });
          },
        },
      isNote && {
        kind: "action",
        id: "askAboutNote",
        label: t("editor:more.ask"),
        icon: <MessageIcon size={13} />,
        onSelect: () => void commands.chatAskAboutNote(path),
      },
    ],
    remove: [onDeleted && deleteEntry([path], t, onStatus, onDeleted)],
  };
}
