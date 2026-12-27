// AI 结果怎么落进正文（PRD-06-021、TDD-17 §5.8）：可选的落地方式与它们的先后，以及一次落地对文档做的
// 那一笔变更。只算文本，不决定落不落——建议方式由后端随流首给，用户拍板，宿主拿这笔变更去 dispatch。

import type { EditorState, TransactionSpec } from "@codemirror/state";
import { getFrontmatterRange } from "../editor/frontmatter";
import { flashLandedRange, type AiRange } from "./ai-session";

/** 动作作用于什么：选区 / 光标处（续写、起草）/ 整篇。 */
export type FloatingMenuScope = "selection" | "cursor" | "doc";

/** 落地方式；`discard` 只用于回执（丢弃），不改正文。 */
export type FloatingMenuLanding = "replace" | "insert_below" | "insert_top" | "insert_end" | "insert_cursor" | "discard";

/** 各作用域可选的落地方式（顺序即次级按钮顺序；建议方式会被提到最前）。 */
const LANDINGS: Record<FloatingMenuScope, readonly FloatingMenuLanding[]> = {
  selection: ["replace", "insert_below"],
  cursor: ["insert_cursor"],
  doc: ["insert_top", "insert_end"],
};

/** 主按钮 + 次级按钮：建议方式在前，其余按作用域固定顺序。 */
export function orderedLandings(scope: FloatingMenuScope, suggested: FloatingMenuLanding | null): FloatingMenuLanding[] {
  const options = LANDINGS[scope];
  if (suggested && options.includes(suggested)) {
    return [suggested, ...options.filter((landing) => landing !== suggested)];
  }
  return [...options];
}

/**
 * 一次落地对文档做的那一笔变更：改动、落地后的光标、新文的渐隐高亮（`flashLandedRange`），且记成
 * `input` 用户事件——一笔进撤销栈，⌘Z 一下回到落地前。`range` 是会话冻结并随编辑映射过的范围
 * （`aiRangeOf`），已夹在文档长度内。
 *
 * 各方式的空白规则：
 * - `replace`：保留原选区首尾的空白（三击选段常带着段尾换行，模型输出没有），中间换成去掉首尾空白的新文；
 * - `insert_below` / `insert_end`：在范围末尾 / 文末另起段落；
 * - `insert_top`：插在 frontmatter 之后（没有就插在文首），后面空一行；
 * - `insert_cursor`：光标停在有字的一行时，行尾另起段落、行首插完补空行、行中原样接上。
 */
export function landingTransaction(
  state: EditorState,
  range: AiRange,
  landing: Exclude<FloatingMenuLanding, "discard">,
  text: string,
): TransactionSpec {
  const docLength = state.doc.length;
  let from = range.to;
  let to = range.to;
  let insert = text;
  switch (landing) {
    case "replace": {
      from = range.from;
      // 选区常带着段尾换行（三击选段、拖到下一行行首）；模型输出没有。原样替换会把
      // 段落与下一个标题之间的空行吃掉，故保留原选区首尾的空白。
      const original = state.sliceDoc(from, to);
      const leading = /^\s*/u.exec(original)?.[0] ?? "";
      const trailing = /\s*$/u.exec(original)?.[0] ?? "";
      insert = `${leading}${text.trim()}${trailing}`;
      break;
    }
    case "insert_below":
    case "insert_end":
      if (landing === "insert_end") {
        from = docLength;
        to = docLength;
      }
      insert = `\n\n${text}`;
      break;
    case "insert_top": {
      const frontmatter = getFrontmatterRange(state);
      from = frontmatter ? Math.min(frontmatter.to + 1, docLength) : 0;
      to = from;
      insert = `${text}\n\n`;
      break;
    }
    case "insert_cursor": {
      // 光标停在有字的一行：行尾 → 另起段落；行首 → 插完补空行；行中 → 原样接上。
      const line = state.doc.lineAt(from);
      if (line.text.trim().length > 0) {
        if (from >= line.to) {
          insert = `\n\n${text}`;
        } else if (from <= line.from) {
          insert = `${text}\n\n`;
        }
      }
      break;
    }
  }
  const landedText = landing === "replace" ? text.trim() : text;
  const textStart = from + insert.indexOf(landedText);
  return {
    changes: { from, to, insert },
    selection: { anchor: from + insert.length },
    userEvent: "input",
    effects: flashLandedRange.of({ from: textStart, to: textStart + landedText.length }),
  };
}
