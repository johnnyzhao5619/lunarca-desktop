import { describe, expect, it } from "vitest";
import {
  DEFAULT_RECORDING_SORT,
  RECORDING_SORTS,
  formatListDuration,
  timeGroupingFor,
  rowTimeFor,
} from "./transcribe-list";

describe("录音清单的排序选项", () => {
  // 排序结果不在这里测：排序整体归 Rust（TDD-07 §4.1a），行为用例在 `crates/luna-vault/src/index.rs`。
  it("四个排序键各有一条文案，缺省按录制时间排、排在第一位", () => {
    expect(RECORDING_SORTS).toEqual([
      ["created", "transcribe:sort.created"],
      ["modified", "transcribe:sort.modified"],
      ["name", "transcribe:sort.name"],
      ["duration", "transcribe:sort.duration"],
    ]);
    expect(DEFAULT_RECORDING_SORT).toBe("created");
  });
});

describe("时长呈现", () => {
  it("超过一小时给 h:mm:ss，否则 m:ss", () => {
    expect(formatListDuration(7_200_000)).toBe("2:00:00");
    expect(formatListDuration(125_000)).toBe("2:05");
  });

  it("0 / null / 非法值不显示", () => {
    expect(formatListDuration(0)).toBeNull();
    expect(formatListDuration(null)).toBeNull();
    expect(formatListDuration(-1)).toBeNull();
    expect(formatListDuration(Number.NaN)).toBeNull();
  });
});

describe("时间分组的取值（PRD-07-007）", () => {
  const row = { created_ms: 1_000, modified_ms: 2_000 };
  it("按录制时间排就按录制时间分桶，没记的退到修改时间", () => {
    expect(timeGroupingFor("created")?.(row)).toBe(1_000);
    expect(timeGroupingFor("created")?.({ created_ms: null, modified_ms: 2_000 })).toBe(2_000);
    expect(timeGroupingFor("modified")?.(row)).toBe(2_000);
  });
  it("按名称 / 时长排不分组", () => {
    expect(timeGroupingFor("name")).toBeUndefined();
    expect(timeGroupingFor("duration")).toBeUndefined();
  });
});

describe("rowTimeFor", () => {
  const row = { created_ms: 1_000, modified_ms: 5_000 };
  it("行上的时间与分组同一个时间", () => {
    expect(rowTimeFor("modified")(row)).toBe(5_000);
    expect(rowTimeFor("created")(row)).toBe(1_000);
  });
  it("不分组的排序档退到身份时间", () => {
    expect(rowTimeFor("name")(row)).toBe(1_000);
    expect(rowTimeFor("name")({ created_ms: null, modified_ms: 5_000 })).toBe(5_000);
  });
});

