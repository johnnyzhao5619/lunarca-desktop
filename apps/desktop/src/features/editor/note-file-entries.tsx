/**
 * 对一个文件做的那几条菜单项：移动、删除、书签。文件树与清单的右键（`workspace/note-menu.tsx`）和
 * 编辑器的「⋯」（`note-more-entries.tsx`）用的是同一份。
 */

import { useCallback, useEffect, useState } from "react";
import { BookmarkIcon, FolderIcon, TrashIcon } from "@lunarca/editor-core/Icon";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { commands, events, type VaultBookmarkDto } from "../../ipc/bindings";
import type { ContextMenuEntry } from "../../lib/context-menu";
import { allInDir } from "../../lib/note-folder-tree";
import { vaultErrorText } from "../../lib/vault-error";
import { deleteNotes } from "../undo/undo-receipt";

type Translate = (key: string, params?: Record<string, unknown>) => string;

/** 「移动到 ▸」的候选与落点。 */
export interface NoteMoveTo {
  choices: readonly { path: string; depth: number; name: string }[];
  rootLabel: string;
  /** 把**这些**对象移进该目录（多选即整批，落点路径由 Rust 拼）。 */
  onMove: (targetDir: string, paths: readonly string[]) => void;
}

/** 「移动到 ▸」。 */
export function moveToEntry(moveTo: NoteMoveTo, targets: readonly string[], t: Translate): ContextMenuEntry {
  return {
    kind: "submenu",
    id: "moveTo",
    label: t("common:menu.moveTo"),
    icon: <FolderIcon size={13} />,
    items: moveTo.choices.map((choice) => ({
      kind: "action" as const,
      id: `moveTo:${choice.path}`,
      // 缩进用全角空格：子菜单里没有层级线，靠缩进才看得出 A/子 是 A 的下一层。
      label: `${"　".repeat(choice.depth)}${choice.name || moveTo.rootLabel}`,
      // 整批已经在这个目录里 → 置灰而不是发一条什么都不改的命令。
      disabled: allInDir(targets, choice.path),
      onSelect: () => moveTo.onMove(choice.path, targets),
    })),
  };
}

/** 「删除」：不先问，做完给撤销；`onDeleted` 只在真的删掉了才调。 */
export function deleteEntry(
  targets: readonly string[],
  t: Translate,
  onStatus: (message: string) => void,
  onDeleted: (deleted: readonly string[]) => void,
): ContextMenuEntry {
  return {
    kind: "action",
    id: "delete",
    label: targets.length > 1 ? t("common:menu.deleteSelected", { count: targets.length }) : t("common:menu.delete"),
    icon: <TrashIcon size={13} />,
    danger: true,
    onSelect: () => {
      void deleteNotes(targets, onStatus).then((deleted) => {
        if (deleted.length > 0) onDeleted(deleted);
      });
    },
  };
}

export interface VaultBookmarks {
  list: readonly VaultBookmarkDto[];
  isBookmarked: (path: string) => boolean;
  /** 设定书签态；失败返回错误码串（成功返回 `null`）。 */
  setBookmarked: (path: string, bookmarked: boolean) => Promise<string | null>;
}

/** 书签：挂载、切库与库有任何变化时重取（被删的条目要从列表里消失，还原后要回来）。 */
export function useVaultBookmarks(): VaultBookmarks {
  const [list, setList] = useState<readonly VaultBookmarkDto[]>([]);
  const load = useCallback(() => {
    void commands.bookmarks().then((result) => {
      setList(result.status === "ok" ? result.data : []);
    });
  }, []);
  useEffect(() => {
    load();
    const unlisten = events.vaultSwitched.listen(load);
    return () => {
      void unlisten.then((dispose) => dispose());
    };
  }, [load]);
  useVaultReload(load);
  const setBookmarked = useCallback(async (path: string, bookmarked: boolean) => {
    const result = await commands.setBookmark(path, bookmarked);
    if (result.status === "error") {
      return result.error;
    }
    setList(result.data);
    return null;
  }, []);
  return {
    list,
    isBookmarked: (path) => list.some((bookmark) => bookmark.path === path),
    setBookmarked,
  };
}

/** 「添加 / 移除书签」。 */
export function bookmarkEntry(
  bookmarks: VaultBookmarks,
  path: string,
  t: Translate,
  onStatus: (message: string) => void,
): ContextMenuEntry {
  const bookmarked = bookmarks.isBookmarked(path);
  return {
    kind: "action",
    id: "toggleBookmark",
    label: bookmarked ? t("workspace:bookmarks.remove") : t("workspace:bookmarks.add"),
    icon: <BookmarkIcon size={13} />,
    onSelect: () => {
      void bookmarks.setBookmarked(path, !bookmarked).then((error) => {
        if (error !== null) onStatus(vaultErrorText(error));
      });
    },
  };
}
