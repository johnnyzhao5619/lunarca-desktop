/**
 * 记忆卡片的状态（PRD-16-069/070）：预览 → 确认 → 回执。判定都在 Rust，这里只把命令结果
 * 映射成要显示的那一张卡。
 */

import type {
  MemoryForgetPreviewDto,
  MemoryItemDto,
  MemoryRefusalDto,
  MemoryRememberPreviewDto,
  MemorySplitPreviewDto,
  MemoryWriteOutcomeDto,
} from "../../ipc/bindings";

export type MemoryAction = "remember" | "forget" | "restore" | "split";

export type MemoryCard =
  | { kind: "remember"; preview: MemoryRememberPreviewDto }
  | { kind: "forget"; preview: MemoryForgetPreviewDto }
  /** 「拆成一页：名称」（ADR-185 ⑩ D6）：勾选要搬进这一页的「人与项目」条目。 */
  | { kind: "split"; preview: MemorySplitPreviewDto }
  | { kind: "saved"; action: MemoryAction; pagePath: string; items: MemoryItemDto[] }
  /** 预览之后记忆页被改过：没有写入，请重新操作。 */
  | { kind: "stale" }
  /** 记忆指令被 Rust 拦下（临时对话不读不写记忆）：没有预览、没有写入。 */
  | { kind: "refused"; reason: MemoryRefusalDto }
  | { kind: "failed" };

export function memoryCardOf(
  action: MemoryAction,
  result: { status: "ok"; data: MemoryWriteOutcomeDto } | { status: "error"; error: string },
): MemoryCard {
  if (result.status === "error") {
    return { kind: "failed" };
  }
  return result.data.kind === "saved"
    ? { kind: "saved", action, pagePath: result.data.page_path, items: result.data.items }
    : { kind: "stale" };
}

/** 撤掉发送时先放上去的那一问一答（记忆指令不进对话）。 */
export function withoutPendingTurn<T extends { id: string; role: string }>(
  messages: T[],
  assistantId: string,
): T[] {
  const at = messages.findIndex((message) => message.id === assistantId);
  if (at < 0) {
    return messages;
  }
  const from = at > 0 && messages[at - 1].role === "user" ? at - 1 : at;
  return [...messages.slice(0, from), ...messages.slice(at + 1)];
}
