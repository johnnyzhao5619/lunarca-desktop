/**
 * 功能视图清单的**文件夹能力**（PRD-07-062）：一处实现，速记 / 录音 / 转写 / AI 对话共用。
 *
 * **零新增数据模型**：文件夹就是 Vault 里的目录，动作全部落在既有命令上
 * （`vault_create_dir` / `vault_rename` / `vault_move_into` / `vault_delete`）——与笔记文件树
 * 用的是同一批命令，不为"功能视图里的文件夹"另造一套。归档目录由 Rust 的 `note_type_archive_dir` 给
 * （设置驱动、非法值回退默认，ADR-003：前端不去读那几个设置键各拼一遍）。
 */

import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type NoteTypeDto } from "../../ipc/bindings";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { folderChoices, groupByFolder, type FolderedItem } from "../../lib/note-folder-tree";
import { afterEditorsSaved } from "../../lib/editor-save-guard";
import { announceRelocation, deleteNotes } from "../undo/undo-receipt";
import { vaultErrorText } from "../../lib/vault-error";
import type { NoteMoveTo } from "../editor/note-file-entries";

export interface NoteFolders {
  /** 新建文件夹与「移出文件夹」的落点（Vault 相对）；`undefined` = 尚未取到，此时列表保持平铺。 */
  rootDir: string | undefined;
  /** 清单收的其余类型各自的归档目录：显示时同样裁掉前缀。 */
  extraRoots: readonly string[];
  /**
   * 归档目录下**真实存在的**子目录（Vault 相对，含空目录）。
   *
   * 没有它，清单里的文件夹就只是从条目路径折出来的影子：新建的空目录永远不出现
   * （真机 2026-09-08 上报「录音和转写中创建文件夹，都无法显示创建的文件夹」）。
   */
  dirs: readonly string[];
  createFolder: (name: string) => void;
  renameFolder: (path: string, name: string) => void;
  deleteFolder: (path: string) => void;
  /** 供 `noteMenuItems` 的 `moveTo` 用；`undefined` = 归档目录未就绪。 */
  moveTo: NoteMoveTo | undefined;
  /** 把一批条目移进某个目录（拖拽落到分节标题上；与「移动到 ▸」同一条命令）。 */
  moveInto: (targetDir: string, paths: readonly string[]) => void;
}

export interface NoteFoldersOptions {
  noteType: NoteTypeDto;
  /** 同一份清单里的另一种类型（「录音」里的转写稿）；它的归档目录也算根，新建仍落 `noteType` 那边。 */
  alsoOf?: NoteTypeDto;
  /**
   * 该类型的全部条目——移动目标只取**此刻已存在**的文件夹。
   * 取 `FolderedItem`（只要 `path`）而非某个具体 DTO：会话历史与笔记清单的行数据不同型，
   * 而"从路径折出文件夹"只需要路径这一个字段。
   */
  items: readonly FolderedItem[];
  onStatus: (message: string) => void;
  /** 落盘成功后刷新清单。 */
  onChanged: () => void;
}

export function useNoteFolders(options: NoteFoldersOptions): NoteFolders {
  const { noteType, alsoOf, items, onStatus, onChanged } = options;
  const { t } = useTranslation("common");
  const [roots, setRoots] = useState<readonly string[]>([]);
  const rootDir: string | undefined = roots[0];
  const extraRoots = useMemo(() => roots.slice(1), [roots]);
  const [dirs, setDirs] = useState<readonly string[]>([]);
  /** 归档目录重取代次：换了当前空间、改了归档文件夹的名字，都经 `vault://changed` 到这里。 */
  const [rootsRevision, setRootsRevision] = useState(0);
  /** 目录重取代次：本地增删改后自增。 */
  const [dirsRevision, setDirsRevision] = useState(0);

  useEffect(() => {
    let cancelled = false;
    const types = alsoOf === undefined ? [noteType] : [noteType, alsoOf];
    void Promise.all(types.map((type) => commands.noteTypeArchiveDir(type))).then((results) => {
      if (!cancelled) {
        const found = results.flatMap((result) => (result.status === "ok" ? [result.data] : []));
        const next = found.length === types.length ? [...new Set(found)] : [];
        setRoots((prev) => (prev.join("\n") === next.join("\n") ? prev : next));
      }
    });
    return () => {
      cancelled = true;
    };
  }, [noteType, alsoOf, rootsRevision]);

  /** 其他空间里的同类文件夹（PRD-07-062）：还没建的也给，移过去时才建。 */
  const [elsewhere, setElsewhere] = useState<readonly string[]>([]);
  useEffect(() => {
    let cancelled = false;
    void commands.noteTypeDirsElsewhere(noteType).then((dirs) => {
      if (!cancelled) setElsewhere((prev) => (prev.join("\n") === dirs.join("\n") ? prev : dirs));
    });
    return () => {
      cancelled = true;
    };
  }, [noteType, rootsRevision]);

  // 真实目录表：归档目录就绪后取一次，自家增删改后重取，外部改动（Finder 里新建、
  // 别的窗口移动）经 `vault://changed` 重取——目录是磁盘事实，不靠前端记账。
  const loadDirs = useCallback(() => {
    void Promise.all(roots.map((root) => commands.vaultListDirs(root))).then((results) => {
      setDirs(results.flatMap((result) => (result.status === "ok" ? result.data : [])));
    });
  }, [roots]);

  useEffect(loadDirs, [loadDirs, dirsRevision]);
  // 外部改动（Finder 里新建、别的窗口移动）走共享重取：一次批量会逐条广播，
  // 不合并就是一次拖拽引发 N 次全量重取（`hooks/use-vault-reload.ts`）。
  const reload = useCallback(() => {
    setRootsRevision((revision) => revision + 1);
    loadDirs();
  }, [loadDirs]);
  useVaultReload(reload, { enabled: rootDir !== undefined });

  const report = useCallback(
    (result: { status: "ok" } | { status: "error"; error: string }) => {
      if (result.status === "error") {
        onStatus(vaultErrorText(result.error));
        return;
      }
      setDirsRevision((revision) => revision + 1);
      onChanged();
    },
    [onStatus, onChanged],
  );

  /**
   * 批量命令的收尾：**成败逐项都要落地**。
   *
   * 命令返回 `ok` 只说明这一批被受理了，不代表每一项都做成了（`VaultMoveResultDto` /
   * `VaultDeleteResultDto` 各自带一栏 `failed`）。只看 `status === "ok"` 就当成功，
   * 正是"拖四个成功三个、界面只字未提"那次真机故障的前端一半。
   */
  const reportBatch = useCallback(
    (
      result:
        | { status: "ok"; data: { failed: readonly { path: string; error: string }[] } }
        | { status: "error"; error: string },
    ) => {
      if (result.status === "error") {
        onStatus(vaultErrorText(result.error));
        return;
      }
      const { failed } = result.data;
      if (failed.length > 0) {
        onStatus(t("menu.batchFailed", { count: failed.length, reason: vaultErrorText(failed[0].error) }));
      }
      setDirsRevision((revision) => revision + 1);
      onChanged();
    },
    [onStatus, onChanged, t],
  );

  const createFolder = useCallback(
    (name: string) => {
      if (rootDir === undefined) {
        return;
      }
      const path = rootDir === "" ? name : `${rootDir}/${name}`;
      void commands.vaultCreateDir(path).then(report);
    },
    [rootDir, report],
  );

  const renameFolder = useCallback(
    (path: string, name: string) => {
      // 同目录拼接与非法字符拒绝归 Rust（`vault_rename`，ADR-003）——此处此前自己算
      // `父目录/新名`，与文件树的改名各拼了一遍同一段路径。
      void afterEditorsSaved(
        () => commands.vaultRename(path, name),
        () => ({ status: "error" as const, error: t("saveBlocksMove") }),
      ).then((result) => {
        if (result.status === "ok") {
          announceRelocation(result.data.receipt);
        }
        report(result);
      });
    },
    [report, t],
  );

  const deleteFolder = useCallback(
    (path: string) => {
      void deleteNotes([path], onStatus).then((deleted) => {
        if (deleted.length === 0) return;
        setDirsRevision((revision) => revision + 1);
        onChanged();
      });
    },
    [onStatus, onChanged],
  );

  // 作用对象由调用方交来（多选即整批）；落点路径归 Rust 拼。菜单与拖拽共用这一条。
  const moveInto = useCallback(
    (targetDir: string, paths: readonly string[]) => {
      void afterEditorsSaved(
        () => commands.vaultMoveInto([...paths], targetDir),
        () => ({ status: "error" as const, error: t("saveBlocksMove") }),
      ).then((result) => {
        if (result.status === "ok") {
          announceRelocation(result.data.receipt);
        }
        reportBatch(result);
      });
    },
    [reportBatch, t],
  );

  const moveTo = useMemo<NoteMoveTo | undefined>(() => {
    if (rootDir === undefined) {
      return undefined;
    }
    const [root, ...folders] = folderChoices(groupByFolder(items, rootDir, dirs, extraRoots), rootDir);
    const listed = new Set(folders.map((folder) => folder.path));
    // 有别的空间可去时，当前空间以外的都写全路径，才分得清哪个是哪个。
    const inFull = ({ path }: { path: string }) => ({ path, depth: 0, name: path });
    return {
      choices: [
        elsewhere.length > 0 ? inFull(root) : root,
        ...folders.map((folder) =>
          elsewhere.length > 0 && !folder.path.startsWith(`${rootDir}/`) ? inFull(folder) : folder,
        ),
        ...elsewhere.filter((dir) => !listed.has(dir)).map((dir) => inFull({ path: dir })),
      ],
      rootLabel: t("menu.folderRoot"),
      onMove: moveInto,
    };
  }, [rootDir, extraRoots, dirs, elsewhere, items, t, moveInto]);

  return { rootDir, extraRoots, dirs, createFolder, renameFolder, deleteFolder, moveTo, moveInto };
}
