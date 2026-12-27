/**
 * 「刚做的这一步可以撤销」——全应用唯一一条撤销提示（PRD-06-009 / PRD-06-030 ③）。
 *
 * 能撤销的动作不先问一句，做完在 `UndoReceiptHost` 里给一颗「撤销」。入口散在文件树、对象菜单、
 * 五条清单、编辑器标题与应用页，派发方只交「做了什么」与「怎么退回去」，不必知道条子在哪儿。
 */

import { i18n } from "../../i18n/i18n";
import {
  commands,
  type DeletionUndoDto,
  type RelocationReceiptDto,
} from "../../ipc/bindings";
import { announceRelocated } from "../../lib/app-events";
import { noteStem } from "../../lib/note-path";
import { vaultErrorText } from "../../lib/vault-error";
import { afterEditorsSaved, flushEditorSaves } from "../../lib/editor-save-guard";

export const UNDO_RECEIPT_EVENT = "luna:undo-receipt";

export interface UndoReceipt {
  /** 刚做了什么（一句话）。 */
  summary: string;
  /** 退回去，返回要说的那一句（成功与失败都在这里说清）。 */
  undo: () => Promise<string>;
}

export function announceUndo(receipt: UndoReceipt): void {
  window.dispatchEvent(new CustomEvent<UndoReceipt>(UNDO_RECEIPT_EVENT, { detail: receipt }));
}

/**
 * 改名 / 移动的回执；没有可撤销的凭据（名字没变、一项都没搬成）时不报。
 *
 * 撤销凭据由 Rust 给、原样交回；之后有任何新写入 Rust 就整次拒绝，这里只把原因说出来。撤销
 * 同样会改写别的笔记，故先过保存屏障。
 */
export function announceRelocation(receipt: RelocationReceiptDto): void {
  if (receipt.undo.length === 0) return;
  announceUndo({
    summary:
      receipt.links > 0
        ? i18n.t("workspace:undo.relocated", { count: receipt.links, notes: receipt.notes })
        : i18n.t("workspace:undo.moved"),
    undo: async () => {
      const result = await afterEditorsSaved(
        () => commands.vaultUndoRelocation(receipt.undo),
        () => ({ status: "error" as const, error: i18n.t("common:saveBlocksMove") }),
      );
      if (result.status === "error") return vaultErrorText(result.error);
      announceRelocated(result.data.moved_back);
      return i18n.t("workspace:undo.restored");
    },
  });
}

/** 删除的回执：`paths` 是真正不在了的那些；本来就都不在了（没进回收站）时不报。 */
export function announceDeletion(undo: DeletionUndoDto, paths: readonly string[]): void {
  if (undo.trash_ids.length === 0) return;
  announceUndo({
    summary:
      paths.length === 1
        ? i18n.t("workspace:undo.deletedOne", { name: noteStem(paths[0]) })
        : i18n.t("workspace:undo.deleted", { count: paths.length }),
    undo: async () => {
      const result = await commands.vaultUndoDelete(undo);
      return result.status === "error" ? vaultErrorText(result.error) : i18n.t("workspace:undo.restored");
    },
  });
}

/**
 * 删除库里的对象（笔记、录音、会话、文件夹）：全应用唯一一条通道——不先问，做完给撤销。
 *
 * **先落盘再删**：撤销拿回来的必须是屏幕上那一版；落不了盘（外部冲突）也照样删，删的是用户
 * 点名要删的东西。多选是**一条命令**：剪枝、幂等与逐项交代归 Rust，前端不逐条循环。
 *
 * @returns 真正不在了的那些；某一项失败是可能的（权限），收尾只作用于它们，失败的原因走 `onError`。
 */
export async function deleteNotes(
  paths: readonly string[],
  onError: (message: string) => void,
): Promise<readonly string[]> {
  if (paths.length === 0) return [];
  await flushEditorSaves();
  const result = await commands.vaultDelete([...paths]);
  if (result.status === "error") {
    onError(vaultErrorText(result.error));
    return [];
  }
  const { deleted, failed, undo } = result.data;
  // 失败逐项有理由，界面只报第一条：没删掉的还在列表上，用户看得见是哪几项。
  if (failed.length > 0) onError(vaultErrorText(failed[0].error));
  announceDeletion(undo, deleted);
  return deleted;
}
