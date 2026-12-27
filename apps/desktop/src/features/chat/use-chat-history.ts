/**
 * 历史会话列表 Hook（PRD-03-013）：Vault `type: chat` 笔记即会话（笔记即文件铁律，
 * SQLite 只做派生索引）。挂载拉取 + `vault://changed` 热刷新（归档写盘/删除/外部改动
 * 都经该事件收敛，无需第二条刷新通道）。
 *
 * 取数走全应用共用的分页控制器（`paged-list.ts`）：这份清单的语义是**全部会话**，
 * 不是"最近 100 场"。
 */

import { useCallback, useState } from "react";
import { commands, type ChatHistoryEntryDto } from "../../ipc/bindings";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { usePagedList, type PagedList } from "../workspace/paged-list";
import { deleteNotes } from "../undo/undo-receipt";

export interface ChatHistoryState {
  /** 已加载的会话（Rust 给的顺序，前端不重排）。 */
  entries: ChatHistoryEntryDto[];
  /**
   * 会话这一类对象**能不能生成知识笔记 / 能不能汇总为一篇**（PRD-06-044 / PRD-06-047）。
   *
   * 两项都由 Rust 下发且是**类型级**的（对话恒为资料），故挂在信封上而不是逐行——
   * 前端仍然不自己拼「对话是资料所以可蒸馏」这句话（ADR-003）。
   */
  distillable: boolean;
  mergeable: boolean;
  /** 一次汇总的条数区间（PRD-06-047）——常量归 Rust，前端不写第二份数字。 */
  mergeBounds: { min: number; max: number };
  /** 「加载更多」的三态与动作（`paged-list.ts` 的既有形态）。 */
  page: Pick<PagedList<ChatHistoryEntryDto>, "loading" | "exhausted" | "failed" | "loadMore">;
  refresh: () => Promise<void>;
  /** 删除这些会话笔记（通道见 `deleteNotes`）；交回真正不在了的那些。 */
  remove: (paths: readonly string[], onError: (message: string) => void) => Promise<readonly string[]>;
}

export function useChatHistory(): ChatHistoryState {
  const [capabilities, setCapabilities] = useState({
    distillable: false,
    mergeable: false,
    mergeBounds: { min: 0, max: 0 },
  });

  const list = usePagedList<ChatHistoryEntryDto>({
    // 这份清单没有筛选也没有排序档，口径只随库变——`useVaultReload` 负责重取。
    key: "chat-history",
    fetchPage: async (cursor) => {
      const result = await commands.chatHistoryList(cursor);
      if (result.status !== "ok") {
        return null;
      }
      setCapabilities({
        distillable: result.data.distillable,
        mergeable: result.data.mergeable,
        mergeBounds: { min: result.data.merge_min, max: result.data.merge_max },
      });
      return { items: result.data.entries, cursor: result.data.next_cursor };
    },
  });

  const refresh = list.reload;
  // 库变了就重取（合并同一阵变更，唯一实现见 `use-vault-reload`）。
  useVaultReload(() => void refresh());

  const remove = useCallback(
    async (paths: readonly string[], onError: (message: string) => void) => {
      const deleted = await deleteNotes(paths, onError);
      if (deleted.length > 0) {
        await refresh();
      }
      return deleted;
    },
    [refresh],
  );

  return {
    entries: list.items,
    distillable: capabilities.distillable,
    mergeable: capabilities.mergeable,
    mergeBounds: capabilities.mergeBounds,
    page: {
      loading: list.loading,
      exhausted: list.exhausted,
      failed: list.failed,
      loadMore: list.loadMore,
    },
    refresh,
    remove,
  };
}
