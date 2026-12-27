// @vitest-environment happy-dom
// 编辑器组装（PRD-21-020）：桌面与网页拿到的是同一份扩展列表；宿主插槽的位置就是按键的先后。
import { afterEach, describe, expect, it } from "vitest";
import {
  deleteCharBackward,
  deleteCharForward,
  deleteGroupBackward,
  deleteLineBoundaryBackward,
  history,
  moveLineUp,
  undo,
} from "@codemirror/commands";
import { EditorSelection, EditorState, Prec, type Extension } from "@codemirror/state";
import { EditorView, keymap, runScopeHandlers } from "@codemirror/view";
import { fakeEditorHost, t } from "../test-fixture";
import { editorPhrases, livePreviewExtensions, markdownEditorExtensions, type MarkdownEditorSlots } from "./markdown-editor";
import { editorDocumentText } from "./save-session";

const views: EditorView[] = [];
afterEach(() => {
  views.splice(0).forEach((view) => view.destroy());
  document.body.replaceChildren();
});

function mount(doc: string, slots: MarkdownEditorSlots = {}, live = true) {
  const host = fakeEditorHost();
  const parent = document.createElement("div");
  document.body.appendChild(parent);
  const presentation: Extension = live
    ? livePreviewExtensions(host, {
        t,
        notePath: () => "笔记.md",
        onOpenPath: () => {},
        onActivateWikiLink: () => {},
        onOpenTag: () => {},
        onEditSource: () => {},
      })
    : [];
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc,
      selection: { anchor: doc.replace(/\r\n?/g, "\n").length },
      extensions: markdownEditorExtensions(host, {
        t,
        notePath: () => "笔记.md",
        history: history(),
        readOnly: EditorState.readOnly.of(false),
        locale: editorPhrases(t),
        presentation,
        slots,
      }),
    }),
  });
  views.push(view);
  return view;
}

const press = (view: EditorView, key: string) => runScopeHandlers(view, new KeyboardEvent("keydown", { key }), "editor");

function recordingKeymap(log: string[], name: string): Extension {
  return keymap.of([{ key: "Enter", run: () => (log.push(name), true) }]);
}

describe("编辑器组装", () => {
  it("实时预览与源码两种装法都能建起来，正文原样进出", () => {
    const doc = "---\ntitle: 甲\n---\n# 标题\r\n\n- 一\n- 二\n\n| a | b |\n| - | - |\n| 1 | 2 |\n";
    expect(editorDocumentText(mount(doc).state)).toBe(doc.replace("\r\n", "\n"));
    expect(editorDocumentText(mount(doc, {}, false).state)).toBe(doc.replace("\r\n", "\n"));
  });

  it("编辑键位链最前的插槽先于列表续写消费回车；预览之后的插槽排在它们后面", () => {
    const log: string[] = [];
    const first = mount("- 一项", { beforeEditingKeymaps: recordingKeymap(log, "前") });
    expect(press(first, "Enter")).toBe(true);
    expect(log).toEqual(["前"]);
    expect(first.state.doc.toString()).toBe("- 一项");

    const later = mount("- 一项", { afterPresentation: recordingKeymap(log, "后") });
    expect(press(later, "Enter")).toBe(true);
    // 列表续写先接住了回车，插在后面的那个没轮到。
    expect(log).toEqual(["前"]);
    expect(later.state.doc.toString()).toBe("- 一项\n- ");
  });

  it("查找面板的文案取自包自带的文案（不是 CM 的英文原文）", () => {
    const view = mount("正文");
    expect(view.state.phrase("Find")).toBe(t("editor.search.find"));
    expect(view.state.phrase("Find")).not.toBe("Find");
  });
});

describe("实时预览里文件头藏着，用户的编辑弄不坏它", () => {
  const HEADER = "---\nluna:\n  compute: local\n---";
  const BODY = HEADER.length + 1;
  const NOTE = `${HEADER}\n# 标题\n正文`;

  function at(doc: string, anchor: number, head = anchor, live = true) {
    const view = mount(doc, {}, live);
    view.dispatch({ selection: { anchor, head } });
    return view;
  }
  const text = (view: EditorView) => view.state.doc.toString();
  const type = (view: EditorView, insert: string) =>
    view.dispatch(view.state.replaceSelection(insert), { userEvent: "input.type" });

  it.each([
    ["退格", deleteCharBackward],
    ["按词删", deleteGroupBackward],
    ["删到行首", deleteLineBoundaryBackward],
    ["把首行上移", moveLineUp],
  ])("正文起点%s：一个字不动", (_name, command) => {
    const view = at(NOTE, BODY);
    command(view);
    expect(text(view)).toBe(NOTE);
    expect(view.state.selection.main.head).toBe(BODY);
  });

  it("首行是空行时退格照常删掉它", () => {
    const view = at(`${HEADER}\n\n正文`, BODY + 1);
    deleteCharBackward(view);
    expect(text(view)).toBe(`${HEADER}\n正文`);
  });

  it("光标被移进藏着的文件头里：打的字落到正文起点，删除不动它", () => {
    for (const inside of [0, 6, HEADER.length]) {
      const view = at(NOTE, inside);
      deleteCharForward(view);
      deleteCharBackward(view);
      expect(text(view)).toBe(NOTE);
      type(view, "甲");
      type(view, "乙");
      expect(text(view)).toBe(`${HEADER}\n甲乙# 标题\n正文`);
    }
  });

  it("文件头后面没有换行：打的字另起一行", () => {
    const view = at(HEADER, HEADER.length);
    type(view, "甲");
    type(view, "乙");
    expect(text(view)).toBe(`${HEADER}\n甲乙`);
  });

  describe("只有文件头、后面没有换行：落字之前先有正文那一行，输入法组字才不断", () => {
    const fire = (view: EditorView, event: Event) => view.contentDOM.dispatchEvent(event);
    const composition = () => new Event("compositionstart", { bubbles: true });
    const key = (init: KeyboardEventInit = { key: "a" }) => new KeyboardEvent("keydown", { bubbles: true, ...init });

    it.each([
      ["输入法组字", composition],
      ["直接打字", () => key()],
    ])("%s：光标在文首还是末尾都落到新的一行，与打的字一次撤销", (_name, event) => {
      for (const anchor of [0, HEADER.length]) {
        const view = at(HEADER, anchor);
        fire(view, event());
        fire(view, event());
        expect(text(view)).toBe(`${HEADER}\n`);
        expect(view.state.selection.main.head).toBe(BODY);
        type(view, "甲");
        expect(text(view)).toBe(`${HEADER}\n甲`);
        undo(view);
        expect(text(view)).toBe(HEADER);
      }
    });

    it("快捷键、方向键、全选后打字、只读、源码模式、已有正文：都不补", () => {
      const untouched = (view: EditorView, event: Event) => {
        const before = text(view);
        fire(view, event);
        expect(text(view)).toBe(before);
      };
      untouched(at(HEADER, 0), key({ key: "c", metaKey: true }));
      untouched(at(HEADER, 0), key({ key: "ArrowDown" }));
      untouched(at(HEADER, 0, HEADER.length), key());
      untouched(mount(HEADER, { afterPresentation: Prec.highest(EditorState.readOnly.of(true)) }), composition());
      untouched(at(HEADER, 0, 0, false), composition());
      untouched(at(NOTE, 0), composition());
    });
  });

  it("选区带上半截文件头：只动正文那一半；连整段文件头一起选中就照办", () => {
    const partial = at(NOTE, BODY + 4, 6);
    type(partial, "甲");
    expect(text(partial)).toBe(`${HEADER}\n甲\n正文`);
    expect(partial.state.selection.main).toMatchObject({ anchor: BODY + 1, head: BODY + 1 });

    const all = at(NOTE, 0, NOTE.length);
    deleteCharBackward(all);
    expect(text(all)).toBe("");
  });

  it.each([
    ["退格", deleteCharBackward],
    ["按词删", deleteGroupBackward],
    ["删到行首", deleteLineBoundaryBackward],
  ])("选区从正文跨进文件头再%s：只删正文那一半，撤销能还原", (_name, command) => {
    const view = at(NOTE, BODY + 4, 6);
    command(view);
    expect(text(view)).toBe(`${HEADER}\n\n正文`);
    undo(view);
    expect(text(view)).toBe(NOTE);
  });

  it.each(["# 标题\n正文", "---\n没有闭合\n正文", ""])("没有文件头的笔记照旧编辑：%j", (doc) => {
    const view = at(doc, 0);
    deleteCharBackward(view);
    expect(text(view)).toBe(doc);
    type(view, "甲");
    expect(text(view)).toBe(`甲${doc}`);
    deleteCharBackward(view);
    deleteCharForward(view);
    expect(text(view)).toBe(doc.slice(1));
    undo(view);
    expect(text(view)).toBe(doc);
  });

  it("多光标里只有正文起点那个不删，其余照删", () => {
    const host = mount(NOTE);
    host.dispatch({ selection: EditorSelection.create([EditorSelection.cursor(BODY), EditorSelection.cursor(NOTE.length)]) });
    deleteCharBackward(host);
    expect(text(host)).toBe(NOTE.slice(0, -1));
  });

  it("属性面板、合并外部改动、查找替换、撤销与程序写入照旧能改它", () => {
    for (const userEvent of ["input.property", "input.merge", "input.replace.all", undefined]) {
      const view = at(NOTE, BODY);
      view.dispatch({ changes: { from: 4, to: 4, insert: "title: 甲\n" }, userEvent });
      expect(text(view)).toBe(NOTE.replace("luna:", "title: 甲\nluna:"));
      undo(view);
      expect(text(view)).toBe(NOTE);
    }
  });

  it("源码模式看得见原文，照普通文本编辑", () => {
    const view = at(NOTE, BODY, BODY, false);
    deleteCharBackward(view);
    expect(text(view)).toBe(NOTE.replace("---\n#", "---#"));

    const value = NOTE.indexOf("local");
    const edited = at(NOTE, value, value + "local".length, false);
    type(edited, "cloud");
    expect(text(edited)).toBe(NOTE.replace("local", "cloud"));
    deleteCharBackward(edited);
    expect(text(edited)).toBe(NOTE.replace("local", "clou"));
  });
});
