import { expect, it } from "vitest";
import { startsWithH1 } from "./note-title";

it("正文以一级标题开头（可隔着 frontmatter 与空行）才算；二级标题、空标题、正文开头、没闭合的 frontmatter 都不算", () => {
  expect(startsWithH1("# 图表\n\n正文")).toBe(true);
  expect(startsWithH1("\n\n  # 图表")).toBe(true);
  expect(startsWithH1("---\ntags: [a]\n---\n\n# 欢迎\n")).toBe(true);
  expect(startsWithH1("---\r\ntitle: x\r\n---\r\n# 欢迎")).toBe(true);
  expect(startsWithH1("## 小节\n")).toBe(false);
  expect(startsWithH1("#\n正文")).toBe(false);
  expect(startsWithH1("#标签 正文")).toBe(false);
  expect(startsWithH1("正文\n# 图表")).toBe(false);
  expect(startsWithH1("---\ntitle: x\n# 不是标题")).toBe(false);
  expect(startsWithH1("")).toBe(false);
});
