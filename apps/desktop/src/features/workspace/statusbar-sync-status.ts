/**
 * 工作区底栏的同步指示投影（PRD-07-045；ADR-148、ADR-151）。
 *
 * 只消费 Rust 总览里已裁决的每库阶段与计数，按「最要用户动手的那件事」聚合成一个状态。
 * 没有事要用户处理（同步中、已同步、离线、暂停、没开同步）就不占底栏——那几种状态的去处在账户页。
 */

import type { SyncOverviewDto, VaultSyncDto } from "../../ipc/bindings";
import {
  syncAwaitsConfirmation,
  syncIsReadOnly,
  syncIsSelected,
} from "../../hooks/use-sync-overview";

export type StatusBarSyncKind =
  | "hidden"
  | "awaiting_confirmation"
  | "locked"
  | "unavailable"
  | "read_only"
  | "account_frozen"
  | "account_erasing"
  | "error"
  | "conflicts"
  | "sync_drive";

export interface StatusBarSyncProjection {
  kind: StatusBarSyncKind;
  /** 待确认的删除数 / 冲突副本数；其余为 0。 */
  count: number;
  /** 也在同步这个库的那个盘（只有 `sync_drive` 有）。 */
  drive?: string;
}

const sum = (vaults: VaultSyncDto[], pick: (v: VaultSyncDto) => number) =>
  vaults.reduce((total, v) => total + pick(v), 0);

export function projectStatusBarSync(overview: SyncOverviewDto | null): StatusBarSyncProjection {
  const of = (kind: StatusBarSyncKind, count = 0) => ({ kind, count });
  if (!overview || overview.gate !== "ready") return of("hidden");
  const selected = overview.vaults.filter(syncIsSelected);
  if (selected.length === 0) return of("hidden");

  const waiting = selected.filter(syncAwaitsConfirmation);
  if (waiting.length > 0) return of("awaiting_confirmation", sum(waiting, (v) => v.held_deletions));
  if (selected.some((v) => v.phase === "locked")) return of("locked");
  if (selected.some((v) => v.phase === "unavailable")) return of("unavailable");
  if (selected.some(syncIsReadOnly)) return of("read_only");
  // 账户被冻结（纵切 3 C3）：上传被拒、下载照常——Rust 按服务端这一轮的答复判定。
  if (overview.account_frozen) return of("account_frozen");
  // 账户正在注销（TDD-18 §4.4）：同样是上传被拒，但不是付款问题——Rust 已分好是哪一种。
  if (overview.account_erasing) return of("account_erasing");
  // 断网会自己恢复，不占底栏；别的错误要说。
  if (selected.some((v) => v.phase === "error" && v.last_error !== "network")) return of("error");
  const conflicts = sum(selected, (v) => v.conflict_copies.length);
  if (conflicts > 0) return of("conflicts", conflicts);
  const drive = selected.find((v) => v.sync_drive !== null)?.sync_drive;
  if (drive) return { ...of("sync_drive"), drive };
  return of("hidden");
}
