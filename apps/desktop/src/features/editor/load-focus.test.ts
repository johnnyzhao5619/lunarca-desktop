import { describe, expect, it } from "vitest";
import source from "./VaultEditor.tsx?raw";

// 装载完一篇笔记时光标落进正文；但用户正在速记框、搜索框或改名框里打字时不抢——连记两条速记，
// 第二条会打进刚存的那篇正文里（2026-12-22 真机）。VaultEditor 没有渲染级夹具，按源码锚定接线。
describe("装载笔记时的焦点", () => {
  it("装载路径只经 resetAiSessionForNote，不直接关面板抢焦点", () => {
    const load = source.slice(source.indexOf("pathRef.current = path;\n      setNameDraft("), source.indexOf("openPendingSessionIfAny(path);\n"));
    expect(load.length).toBeGreaterThan(500);
    expect(load.match(/resetAiSessionForNote\(\)/g)).toHaveLength(2);
    expect(load).not.toContain("closeAiSession()");
  });

  it("正在别的输入框里打字时不给编辑器焦点", () => {
    const reset = source.match(/function resetAiSessionForNote\(\) \{[\s\S]*?\n {2}\}/)?.[0] ?? "";
    expect(reset).toContain("typingOutsideEditor(document.activeElement)");
  });
});
