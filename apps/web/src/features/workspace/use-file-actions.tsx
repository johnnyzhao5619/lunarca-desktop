/**
 * 文件与文件夹的操作（PRD-21-022 / 023）：改名、移动、复制一份、删除。改名与移动会连带改写指向它们的链接
 * （Worker 的 `relocate`）：弹窗里报进度，没做完的逐个列出、可以接着做；做着的时候拦住关页面。
 */

import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { EditorMenuEntry } from "@lunarca/editor-core/editor-host";
import { saveErrorText } from "../../lib/error-message";
import { displayName } from "../../lib/display-name";
import type { ReportProgress } from "../../lib/progress";
import type { BatchFailure, BatchStage, FileSummary, TreeNode, Undeletion, WrittenFile } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { useDialogs } from "../dialog/DialogHost";
import { deleteAllowed } from "../editor/editor-mode";
import type { SessionRegistry } from "../editor/session-registry";
import type { DeletionReceipt } from "./DeleteReceipt";

/** 要操作的一个文件，或一个文件夹（`file_id` 为空）。 */
export interface ActionTarget {
  file_id: string | null;
  path: string;
  name: string;
}

interface FileActionsOptions {
  client: WorkerClient;
  registry: SessionRegistry;
  vaultId: string | null;
  tree: readonly TreeNode[];
  readOnly: string | null;
  onNotice(text: string | null): void;
  onOpen(file: FileSummary): void;
  /** 删掉了这些；正开着的那篇也在里面时回它的 `file_id`，撤销后好重新打开。 */
  onDeleted(fileIds: readonly string[]): string | null;
  /** 撤销把删之前开着的那篇拿回来了。 */
  onRestored(file: WrittenFile): void;
  onNewNote(dir: string): void;
}

export function codeOf(error: unknown): { code: string; param?: number } {
  return error instanceof WorkerError ? { code: error.code, param: error.param } : { code: "internal" };
}

/** 树里全部文件夹的路径（「移到…」的下拉框；排序与树同一份由 WASM 给的顺序）。 */
function foldersOf(nodes: readonly TreeNode[]): string[] {
  return nodes.flatMap((node) => (node.is_dir ? [node.path, ...foldersOf(node.children)] : []));
}

/** 去掉已经在某个选中文件夹里的：搬或删那个文件夹时它们跟着走。 */
function outermost(targets: readonly ActionTarget[]): ActionTarget[] {
  return targets.filter((item) => !targets.some((other) => other.file_id === null && item.path.startsWith(`${other.path}/`)));
}

function filesOf(nodes: readonly TreeNode[]): string[] {
  return nodes.flatMap((node) => (node.is_dir ? filesOf(node.children) : node.file_id === null ? [] : [node.file_id]));
}

function folderAt(nodes: readonly TreeNode[], path: string): TreeNode | null {
  for (const node of nodes) {
    if (!node.is_dir) continue;
    if (node.path === path) return node;
    if (path.startsWith(`${node.path}/`)) return folderAt(node.children, path);
  }
  return null;
}

const parentOf = (path: string) => path.split("/").slice(0, -1).join("/");

export function useFileActions(options: FileActionsOptions) {
  const { client, registry, tree, readOnly, onNotice } = options;
  const { t, i18n } = useTranslation("web");
  const dialogs = useDialogs();
  /** 一批写入正在做：这时关页面会留下没改完的链接。 */
  const busy = useRef(false);
  /** Worker 一次只收一批：后来的排在后面。 */
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const [shown, setShown] = useState<{ vaultId: string | null; receipt: DeletionReceipt } | null>(null);
  /** 底部那条只说最近一次删除或撤销。 */
  const latest = useRef(0);
  const currentVault = useRef(options.vaultId);
  currentVault.current = options.vaultId;

  const reason = (error: unknown) => {
    const { code, param } = codeOf(error);
    return saveErrorText(t, code, param, i18n.language);
  };

  /** 跑一批写入：等前一批做完，先把打开着的笔记存上，途中把进度交给弹窗。 */
  function batch<T>(report: ReportProgress, run: () => Promise<T>): Promise<T> {
    const turn = queue.current.then(() => runBatch(report, run));
    queue.current = turn.catch(() => {});
    return turn;
  }

  async function runBatch<T>(report: ReportProgress, run: () => Promise<T>): Promise<T> {
    const labels: Record<BatchStage, (done: number, total: number) => string> = {
      index: (done, total) => t("note.batch.index", { done, total }),
      move: (done, total) => t("note.batch.move", { done, total }),
      relink: (done, total) => t("note.batch.relink", { done, total }),
      delete: (done, total) => t("note.batch.delete", { done, total }),
      restore: (done, total) => t("note.batch.restore", { done, total }),
    };
    const stop = client.onEvent((event) => {
      if (event.event !== "batch_progress") return;
      report({
        label: labels[event.stage](event.done, event.total),
        done: event.done,
        total: event.total,
        // 还没动任何文件，随时可以不做了。
        onCancel: event.stage === "index" ? () => void client.call("cancel_fulltext", {}).catch(() => {}) : undefined,
      });
    });
    busy.current = true;
    try {
      await registry.flushAll();
      return await run();
    } finally {
      busy.current = false;
      stop();
    }
  }

  /** 没做完的逐个列出，用户可以接着做，直到都做完（回 `true`）或不做了。 */
  async function finish(failed: readonly BatchFailure[], again: (left: readonly BatchFailure[]) => Promise<readonly BatchFailure[]>) {
    let left = failed;
    while (left.length > 0) {
      const listed = left;
      const retried = await dialogs.confirm({
        title: t("note.batch.failed", { count: listed.length }),
        content: (
          <ul className="luna-web-list luna-web-dialog__list">
            {listed.map((item) => (
              <li key={`${item.file_id}:${item.path}`}>
                <span className="luna-web-list__name">{item.path}</span>
                <span className="luna-web-list__path">{saveErrorText(t, item.code, undefined, i18n.language)}</span>
              </li>
            ))}
          </ul>
        ),
        confirmLabel: t("common.retry"),
        destructive: false,
        onSubmit: async (report) => {
          try {
            left = await batch(report, () => again(listed));
            return null;
          } catch (error) {
            return reason(error);
          }
        },
      });
      if (!retried) return false;
    }
    return true;
  }

  function retryRelocation() {
    return client.call("relocate_retry", {}).then((result) => result.failed);
  }

  /** 改名的那一步（弹窗与大标题共用）：回字段旁的错误，或记下没做完的。 */
  function relocate(target: ActionTarget, name: string, report: ReportProgress, settle: (failed: readonly BatchFailure[]) => void) {
    return batch(report, async () => {
      const to =
        target.file_id === null
          ? await client.call("child_path", { dir: parentOf(target.path), name })
          : await client.call("renamed_path", { path: target.path, name });
      if (to === target.path) return;
      const result =
        target.file_id === null
          ? await client.call("move_folder", { from: target.path, to })
          : await client.call("relocate", { moves: [{ file_id: target.file_id, path: to }] });
      settle(result.failed);
    }).then(
      () => null,
      (error: unknown) => reason(error),
    );
  }

  async function rename(target: ActionTarget) {
    onNotice(null);
    const folder = target.file_id === null;
    let failed: readonly BatchFailure[] = [];
    await dialogs.prompt({
      title: t("note.rename.title"),
      description: folder ? t("note.currentFolder", { path: target.path }) : t("note.currentPath", { path: target.path }),
      label: folder ? t("note.folder.label") : t("note.rename.label"),
      value: folder ? target.name : displayName(target.name),
      confirmLabel: t("note.rename.confirm"),
      onSubmit: (name, report) => relocate(target, name, report, (left) => (failed = left)),
    });
    await finish(failed, retryRelocation);
  }

  /** 在大标题上就地改名：回输入框下写的原因，成了回 `null`；没改完的链接照样逐个列出。 */
  async function renameTo(target: ActionTarget, name: string, report: ReportProgress): Promise<string | null> {
    onNotice(null);
    let failed: readonly BatchFailure[] = [];
    const problem = await relocate(target, name, report, (left) => (failed = left));
    void finish(failed, retryRelocation);
    return problem;
  }

  /** 移动一个，或选中的一批。 */
  async function move(...picked: ActionTarget[]) {
    onNotice(null);
    const targets = outermost(picked);
    const [first] = targets;
    let failed: readonly BatchFailure[] = [];
    const inside = (path: string) =>
      targets.some((target) => target.file_id === null && (path === target.path || path.startsWith(`${target.path}/`)));
    await dialogs.prompt({
      title: targets.length > 1 ? t("note.move.many", { count: targets.length }) : t("note.move.title"),
      description:
        targets.length > 1
          ? undefined
          : first.file_id === null
            ? t("note.currentFolder", { path: first.path })
            : t("note.currentPath", { path: first.path }),
      label: t("note.move.label"),
      value: parentOf(first.path),
      confirmLabel: t("note.move.confirm"),
      choices: [
        { value: "", label: t("note.move.root") },
        ...foldersOf(tree).filter((path) => !inside(path)).map((path) => ({ value: path, label: path })),
      ],
      onSubmit: (dir, report) => runMove(targets, dir, report, (left) => (failed = left)),
    });
    await finish(failed, retryRelocation);
  }

  /** 移动的那一步（弹窗的提交与拖拽落下共用）：回错误文字，或记下没做完的。 */
  function runMove(targets: ActionTarget[], dir: string, report: ReportProgress, settle: (failed: readonly BatchFailure[]) => void) {
    return batch(report, () => client.call("move_many", { targets, dir })).then(
      (result) => {
        settle(result.failed);
        return null;
      },
      (error: unknown) => (codeOf(error).code === "path_taken" ? t("note.move.occupied") : reason(error)),
    );
  }

  /** 拖进某个文件夹（`dir` 为空是根）：没有弹窗，出错写在页面的提示里，没做完的照样逐个列出。 */
  async function moveInto(picked: readonly ActionTarget[], dir: string) {
    onNotice(null);
    let failed: readonly BatchFailure[] = [];
    const error = await runMove(outermost([...picked]), dir, () => {}, (left) => (failed = left));
    if (error) onNotice(error);
    await finish(failed, retryRelocation);
  }

  async function duplicate(target: ActionTarget) {
    if (target.file_id === null) return;
    onNotice(null);
    try {
      await registry.get(target.file_id)?.flush();
      const copy = await client.call("duplicate", { file_id: target.file_id, suffix: t("note.duplicate.suffix") });
      const summary = await client.call("file_by_path", { path: copy.path });
      if (summary) options.onOpen(summary);
    } catch (error) {
      onNotice(reason(error));
    }
  }

  /** 点删除时各文件是哪一版：打开着的以编辑器里的那一版为准，它才是用户看到的。 */
  async function seenRevs(fileIds: readonly string[]) {
    const heads = await Promise.all(fileIds.map((file_id) => client.call("head", { file_id }).catch(() => null)));
    return fileIds.flatMap((file_id, index) => {
      const rev = registry.get(file_id)?.baseRev ?? heads[index]?.rev;
      return rev === undefined ? [] : [{ file_id, rev }];
    });
  }

  /** 开始新的一次：后来的盖掉先前那一条，先前那次做完了也不再写。换了库也不写。 */
  function startReceipt() {
    const { vaultId } = options;
    const sequence = ++latest.current;
    return (receipt: Partial<DeletionReceipt> & { text: string } | null) => {
      if (sequence !== latest.current || currentVault.current !== vaultId) return;
      setShown(receipt && { vaultId, receipt: { busy: false, progress: null, onUndo: null, ...receipt } });
    };
  }

  /** 删除一个文件、一个文件夹或选中的一批（PRD-21-023）：不先问，删完给「撤销」；撤不回来的才先问。 */
  async function remove(...picked: ActionTarget[]) {
    onNotice(null);
    const targets = outermost(picked);
    const [first] = targets;
    const ids = targets.flatMap((target) =>
      target.file_id === null ? filesOf(folderAt(tree, target.path)?.children ?? []) : [target.file_id],
    );
    const name = first.file_id === null ? first.name : displayName(first.name);
    // 先存好，「撤销」拿回来的就是屏幕上这一版。
    await Promise.all(ids.map((id) => registry.get(id)?.flush()));
    const unsaved = ids.some((id) => registry.get(id)?.unsaved);
    if (readOnly !== null || unsaved) {
      const confirmed = await dialogs.confirm({
        title: targets.length > 1 ? t("note.delete.many", { count: targets.length }) : t("note.delete.title", { name }),
        description: unsaved
          ? t("note.delete.unsaved")
          : targets.length > 1 || first.file_id === null
            ? t("note.deleteFolder.body", { count: ids.length })
            : t("note.delete.body"),
        confirmLabel: t("note.delete.confirm"),
      });
      if (!confirmed) return;
    }

    const show = startReceipt();
    const deleting = targets.length > 1 ? t("note.delete.deletingMany", { count: targets.length }) : t("note.delete.deleting", { name });
    show({ text: deleting, busy: true });
    const undoable: Undeletion[] = [];
    let deleted = 0;
    let reopen: string | null = null;
    const run = async (fileIds: readonly string[]) => {
      const result = await client.call("delete_many", { files: await seenRevs(fileIds) });
      reopen = options.onDeleted(result.deleted) ?? reopen;
      undoable.push(...result.undoable);
      deleted += result.deleted.length;
      return result.failed;
    };
    try {
      const failed = await batch((progress) => show({ text: deleting, busy: true, progress: progress.total > 1 ? progress : null }), () => run(ids));
      if (ids.length === 1 && failed[0]?.code === "changed_elsewhere") {
        show({ text: t("note.delete.changedElsewhere") });
        return;
      }
      if (failed.length > 0) show(null);
      const all = await finish(failed, (left) => run(left.map((item) => item.file_id)));
      if (deleted === 0) {
        show(null);
        return;
      }
      const text = all && targets.length === 1 ? t("note.delete.done", { name }) : t("note.delete.doneMany", { count: all ? targets.length : deleted });
      show({ text, onUndo: readOnly === null && undoable.length > 0 ? () => void undo(text, undoable, reopen) : null });
    } catch (error) {
      show(null);
      onNotice(reason(error));
    }
  }

  /** 撤销一次删除：别处已经动过的不碰、写明；其余没成的留着能再试。 */
  async function undo(text: string, files: readonly Undeletion[], reopen: string | null) {
    const show = startReceipt();
    const again = () => void undo(text, files, reopen);
    show({ text, busy: true, onUndo: again });
    const run = async (left: readonly Undeletion[]) => {
      const result = await client.call("undelete_many", { files: [...left] });
      const back = result.restored.find((file) => file.file_id === reopen);
      if (back) options.onRestored(back);
      return result.failed;
    };
    try {
      const failed = await batch((progress) => show({ text, busy: true, progress: progress.total > 1 ? progress : null, onUndo: again }), () => run(files));
      if (files.length === 1 && failed.length > 0) {
        const [{ code }] = failed;
        show({ text: saveErrorText(t, code, undefined, i18n.language), onUndo: code === "changed_elsewhere" ? null : again });
        return;
      }
      if (failed.length > 0) show(null);
      const all = await finish(failed, (left) => run(files.filter((file) => left.some((item) => item.file_id === file.file_id))));
      show(all ? { text: t("note.delete.restored") } : null);
    } catch (error) {
      show({ text: reason(error), onUndo: again });
    }
  }

  const dismissReceipt = useCallback(() => setShown(null), []);

  /** 树里一行的菜单：只读时只留还能做的。 */
  function entries(target: ActionTarget): EditorMenuEntry[] {
    const folder = target.file_id === null;
    const list: EditorMenuEntry[] = [];
    if (readOnly === null) {
      if (folder) {
        list.push({ kind: "action", id: "new", label: t("nav.newNote"), onSelect: () => options.onNewNote(target.path) });
      }
      list.push(
        { kind: "action", id: "rename", label: t("note.actions.rename"), onSelect: () => void rename(target) },
        { kind: "action", id: "move", label: t("note.actions.move"), onSelect: () => void move(target) },
      );
      if (!folder) {
        list.push({ kind: "action", id: "duplicate", label: t("note.actions.duplicate"), onSelect: () => void duplicate(target) });
      }
    }
    if (deleteAllowed(readOnly)) {
      list.push({ kind: "action", id: "delete", label: t("note.actions.delete"), onSelect: () => void remove(target) });
    }
    return list;
  }

  /** 选中的一批能做什么（批量条与右键同一份）。 */
  function batchEntries(targets: readonly ActionTarget[]): EditorMenuEntry[] {
    const list: EditorMenuEntry[] = [];
    if (readOnly === null) {
      list.push({ kind: "action", id: "move", label: t("note.actions.move"), onSelect: () => void move(...targets) });
    }
    if (deleteAllowed(readOnly)) {
      list.push({ kind: "action", id: "delete", label: t("note.actions.delete"), onSelect: () => void remove(...targets) });
    }
    return list;
  }

  const receipt = shown?.vaultId === options.vaultId ? shown.receipt : null;
  return { rename, renameTo, move, moveInto, remove, entries, batchEntries, busy, receipt, dismissReceipt };
}
