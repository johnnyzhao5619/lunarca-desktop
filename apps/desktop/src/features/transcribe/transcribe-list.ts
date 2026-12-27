/**
 * 录音清单的排序选项与时间 / 时长呈现（PRD-07-007 / TDD-07 §4.1a）。
 *
 * 排序与筛选随查询下发给 Rust、在 SQL 层完成；前端再排一遍只排得到已加载的那几页。
 */

import type { ListSortDto } from "../../ipc/bindings";
import { formatClock } from "../../lib/format-duration";

/**
 * 排序键 → 菜单文案。用 `Record<ListSortDto, …>` 而不是数组字面量：排序键的事实源是 Rust 的
 * `ListSort`，这里少一格当场编译不过。
 */
const SORT_LABEL_KEYS: Record<ListSortDto, string> = {
  created: "transcribe:sort.created",
  modified: "transcribe:sort.modified",
  name: "transcribe:sort.name",
  duration: "transcribe:sort.duration",
};

/** 排序的几档（顺序即菜单顺序）。 */
export const RECORDING_SORTS = Object.entries(SORT_LABEL_KEYS) as [ListSortDto, string][];

/** 录音清单默认按「录于何时」排（PRD-07-007）：它的身份时间是录制时间，改一次标题不该把它顶到最前。 */
export const DEFAULT_RECORDING_SORT: ListSortDto = "created";

/**
 * 时长徽标：0 或未知返回 `null`，调用方据此**不渲染**徽标——"不知道多长"和"0:00"是
 * 两件事，格式化不该替它撒谎。形状本身走全应用唯一的时钟式格式化。
 */
export function formatListDuration(durationMs: number | null): string | null {
  if (durationMs === null || !Number.isFinite(durationMs) || durationMs <= 0) {
    return null;
  }
  return formatClock(durationMs);
}

/**
 * 该排序档下用来做时间分组的时间（PRD-07-007）：按录制 / 创建时间排就按它分桶（没记的老笔记
 * 退到修改时间，与 Rust 的排序值同一口径），按最近修改排就按修改时间；按名称 / 时长排不分组。
 */
export function timeGroupingFor(
  sort: ListSortDto,
): ((item: { created_ms: number | null; modified_ms: number | null }) => number | null) | undefined {
  switch (sort) {
    case "created":
      return (item) => item.created_ms ?? item.modified_ms;
    case "modified":
      return (item) => item.modified_ms;
    default:
      return undefined;
  }
}

/**
 * 清单行上显示的那个时间：与这一档的分组同一个时间（按最近修改排，行上就写修改时间），按名称 /
 * 时长排时退到身份时间（录制 / 创建，没记的老笔记退到修改）。此前行上恒写创建时间，而转写默认
 * 按最近修改分组——「今天」分组下的一行写着「昨天」（真机 2026-10-06）。
 */
export function rowTimeFor(
  sort: ListSortDto,
): (item: { created_ms: number | null; modified_ms: number | null }) => number | null {
  return timeGroupingFor(sort) ?? ((item) => item.created_ms ?? item.modified_ms);
}

