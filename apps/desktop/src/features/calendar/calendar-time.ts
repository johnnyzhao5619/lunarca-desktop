/**
 * 周 / 月视图的呈现几何（PRD-24-018）：墙钟加减、像素 ↔ 时刻、同一天重叠日程的分栏。
 *
 * 墙钟一律是 `YYYY-MM-DD`（全天）或 `YYYY-MM-DDTHH:MM`；哪些日程落在哪天、看的人所在时区的
 * 墙钟、能不能改都由 Rust 快照给出（TDD-20 §1），这里只做摆放用的算术。
 */

/** 点选、拖动、拉伸都吸附到的格子（分钟）。 */
export const SNAP_MINUTES = 15;
export const DAY_MINUTES = 1440;

/** 墙钟 → 分钟数（当作 UTC 算，只用于相减与加减，不代表真实时刻）。 */
export function wallMinutes(value: string): number {
  return Date.parse(value.length === 10 ? `${value}T00:00Z` : `${value}Z`) / 60_000;
}

/** 墙钟加减若干分钟，保持原来的精度（全天只到日期）。 */
export function shiftWall(value: string, minutes: number): string {
  const shifted = new Date((wallMinutes(value) + minutes) * 60_000).toISOString();
  return shifted.slice(0, value.length === 10 ? 10 : 16);
}

/** 同一日加减几个月，目标月没有这一天就落到月末。 */
export function shiftMonth(date: string, months: number): string {
  const [year, month, day] = date.split("-").map(Number);
  const last = new Date(Date.UTC(year, month + months, 0)).getUTCDate();
  return new Date(Date.UTC(year, month - 1 + months, Math.min(day, last))).toISOString().slice(0, 10);
}

export const snap = (minutes: number) => Math.round(minutes / SNAP_MINUTES) * SNAP_MINUTES;

/** 指针在某一列里的位置 → 当天第几分钟（0–1440）。 */
export function minuteAt(column: Element, clientY: number): number {
  const box = column.getBoundingClientRect();
  return Math.min(DAY_MINUTES, Math.max(0, ((clientY - box.top) / box.height) * DAY_MINUTES));
}

/**
 * 同一天里互相重叠的定时日程分栏：按开始排，放进第一条已空出来的栏；一串连续重叠的日程
 * 共用这一串里最多的栏数。
 */
export function layoutLanes(spans: readonly { top: number; bottom: number }[]): { lane: number; lanes: number }[] {
  const order = spans.map((_, index) => index)
    .sort((a, b) => spans[a].top - spans[b].top || spans[b].bottom - spans[a].bottom);
  const placed = spans.map(() => ({ lane: 0, lanes: 1 }));
  let cluster: number[] = [];
  let ends: number[] = [];
  let reach = -Infinity;
  const close = () => {
    for (const index of cluster) placed[index].lanes = ends.length;
    cluster = [];
    ends = [];
  };
  for (const index of order) {
    const { top, bottom } = spans[index];
    if (top >= reach) close();
    let lane = ends.findIndex((end) => end <= top);
    if (lane < 0) lane = ends.push(bottom) - 1;
    ends[lane] = bottom;
    placed[index].lane = lane;
    cluster.push(index);
    reach = Math.max(reach, bottom);
  }
  close();
  return placed;
}
