import { expect, it } from "vitest";
import { layoutLanes, shiftMonth, shiftWall } from "./calendar-time";

it("墙钟加减保持精度并跨日跨年；月末没有同一天就落到月末", () => {
  expect(shiftWall("2026-12-31T23:30", 45)).toBe("2027-01-01T00:15");
  expect(shiftWall("2026-12-31", 2 * 1440)).toBe("2027-01-02");
  expect(shiftMonth("2027-01-31", 1)).toBe("2027-02-28");
  expect(shiftMonth("2027-01-15", -1)).toBe("2026-12-15");
});

it("重叠的日程分栏，一串重叠共用最多的栏数，之后不重叠的回到整栏", () => {
  expect(layoutLanes([
    { top: 540, bottom: 600 },
    { top: 570, bottom: 660 },
    { top: 600, bottom: 630 },
    { top: 720, bottom: 780 },
  ])).toEqual([
    { lane: 0, lanes: 2 },
    { lane: 1, lanes: 2 },
    { lane: 0, lanes: 2 },
    { lane: 0, lanes: 1 },
  ]);
});
