import { describe, expect, it } from "vitest";
import { mergeLocales } from "./feature-locales";

describe("功能自带词条的合并", () => {
  it("深合并进同名命名空间，键路径不变", () => {
    expect(mergeLocales({ a: { b: "1" } }, { a: { c: "2" }, d: "3" }, "ns:")).toEqual({ a: { b: "1", c: "2" }, d: "3" });
  });

  it("同一个键两边都写即抛错，不悄悄覆盖", () => {
    expect(() => mergeLocales({ a: { b: "1" } }, { a: { b: "2" } }, "ns:")).toThrow("ns:a.b");
    expect(() => mergeLocales({ a: "1" }, { a: { b: "2" } }, "ns:")).toThrow("ns:a");
  });
});
