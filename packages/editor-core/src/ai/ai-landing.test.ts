import { describe, expect, it } from "vitest";
import { EditorState, type StateEffect } from "@codemirror/state";
import { landingTransaction, orderedLandings, type FloatingMenuLanding } from "./ai-landing";
import { aiSessionExtension, type AiRange } from "./ai-session";

describe("orderedLandings", () => {
  it("puts the suggested landing first and keeps the rest of the scope's options", () => {
    expect(orderedLandings("selection", "insert_below")).toEqual(["insert_below", "replace"]);
    expect(orderedLandings("selection", "replace")).toEqual(["replace", "insert_below"]);
    expect(orderedLandings("doc", "insert_top")).toEqual(["insert_top", "insert_end"]);
  });

  it("falls back to the scope's default order when the suggestion is missing or foreign", () => {
    expect(orderedLandings("selection", null)).toEqual(["replace", "insert_below"]);
    expect(orderedLandings("cursor", "replace")).toEqual(["insert_cursor"]);
  });
});

/** 落一次：返回落地后的全文、光标、被高亮的那段文字，以及这笔变更是不是一次 `input` 用户事件。 */
function land(doc: string, range: AiRange, landing: Exclude<FloatingMenuLanding, "discard">, text: string) {
  const state = EditorState.create({ doc, extensions: aiSessionExtension() });
  const spec = landingTransaction(state, range, landing, text);
  const tr = state.update(spec);
  const flash = (spec.effects as StateEffect<AiRange | null>).value;
  return {
    doc: tr.state.doc.toString(),
    cursor: tr.state.selection.main.head,
    flashed: flash ? tr.state.sliceDoc(flash.from, flash.to) : null,
    input: tr.isUserEvent("input"),
  };
}

function rangeOf(doc: string, part: string): AiRange {
  const from = doc.indexOf(part);
  return { from, to: from + part.length };
}

describe("landingTransaction", () => {
  it("replace：保留原选区首尾的空白，中间换成去掉首尾空白的新文", () => {
    const doc = "前文\n\n原来的段落\n\n# 标题";
    const landed = land(doc, rangeOf(doc, "原来的段落\n\n"), "replace", "  新的段落\n");
    expect(landed.doc).toBe("前文\n\n新的段落\n\n# 标题");
    expect(landed.flashed).toBe("新的段落");
    expect(landed.cursor).toBe(doc.indexOf("原来的段落") + "新的段落\n\n".length);
    expect(landed.input).toBe(true);
  });

  it("insert_below：在选区末尾另起段落", () => {
    const landed = land("abc def", { from: 0, to: 3 }, "insert_below", "NEW");
    expect(landed.doc).toBe("abc\n\nNEW def");
    expect(landed.flashed).toBe("NEW");
    expect(landed.cursor).toBe("abc\n\nNEW".length);
  });

  it("insert_end：不论范围在哪，都接在文末另起段落", () => {
    const landed = land("abc\ndef", { from: 0, to: 0 }, "insert_end", "NEW");
    expect(landed.doc).toBe("abc\ndef\n\nNEW");
    expect(landed.flashed).toBe("NEW");
    expect(landed.cursor).toBe(landed.doc.length);
  });

  it("insert_top：插在 frontmatter 之后，后面空一行；没有 frontmatter 就插在文首", () => {
    const withFrontmatter = land("---\ntitle: x\n---\nbody", { from: 0, to: 0 }, "insert_top", "NEW");
    expect(withFrontmatter.doc).toBe("---\ntitle: x\n---\nNEW\n\nbody");
    expect(withFrontmatter.flashed).toBe("NEW");
    const plain = land("body", { from: 2, to: 2 }, "insert_top", "NEW");
    expect(plain.doc).toBe("NEW\n\nbody");
    expect(plain.cursor).toBe("NEW\n\n".length);
  });

  it("insert_cursor：行尾另起段落、行首插完补空行、行中原样接上、空行直接写", () => {
    expect(land("abc", { from: 3, to: 3 }, "insert_cursor", "NEW").doc).toBe("abc\n\nNEW");
    expect(land("abc", { from: 0, to: 0 }, "insert_cursor", "NEW").doc).toBe("NEW\n\nabc");
    expect(land("abc", { from: 2, to: 2 }, "insert_cursor", "NEW").doc).toBe("abNEWc");
    const blank = land("abc\n\n", { from: 5, to: 5 }, "insert_cursor", "NEW");
    expect(blank.doc).toBe("abc\n\nNEW");
    expect(blank.flashed).toBe("NEW");
  });
});
