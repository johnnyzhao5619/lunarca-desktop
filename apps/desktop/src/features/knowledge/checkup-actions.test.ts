import { describe, expect, it } from "vitest";
import type { CheckupFindingDto } from "../../ipc/bindings";
import {
  fixAction,
  fixActionKey,
  pairForgetActions,
  primaryAction,
  primaryActionKey,
} from "./checkup-actions";
import zhWorkspace from "../../i18n/locales/zh-CN/workspace.json";
import enWorkspace from "../../i18n/locales/en-US/workspace.json";

/**
 * 体检卡动作映射 + 卡片文案的动态 key 守护（PRD-16-030/032）。
 *
 * 种类串是 **Rust 侧的 kebab 键**（`luna_vault::checkup::FindingKind::key`），前端按
 * `checkup.card.<kind>.*` 与 `checkup.action.*` 动态查表——静态扫描 `t("…")` 的正则看不到，
 * 漏写文案时卡片上显示的是裸 key，且 typecheck / lint / 中英 parity 全绿。
 */

/** Rust `FindingKind::ALL` 的镜像；两侧任一改动，这条守护先红。 */
const KINDS = [
  "contradiction",
  "outdated",
  "stale-citation",
  "near-duplicate",
  "broken-link",
  "unreadable-folder",
  "memory-item-malformed",
  "memory-page-duplicate",
  "memory-source-missing",
  "memory-conflict",
  "memory-duplicate",
  "memory-resident-overflow",
  "memory-resident-stale",
  "untagged",
  "orphan",
  "empty-note",
  "distill-backlog",
  "settle-backlog",
];

function finding(patch: Partial<CheckupFindingDto>): CheckupFindingDto {
  return {
    id: "orphan:Notes/a.md",
    kind: "orphan",
    paths: ["Notes/a.md"],
    line: null,
    subject: "",
    reason: "",
    count: 0,
    ignorable: true,
    backlog: false,
    fix: null,
    memory_items: [],
    ...patch,
  };
}

type Dict = Record<string, unknown>;

function lookup(bundle: Dict, path: string): string | undefined {
  const value = path.split(".").reduce<unknown>((node, key) => {
    return typeof node === "object" && node !== null ? (node as Dict)[key] : undefined;
  }, bundle);
  return typeof value === "string" && value.length > 0 ? value : undefined;
}

describe("体检卡的动作映射", () => {
  it("指名道姓的发现把用户带到现场（带行号就跳行）", () => {
    expect(primaryAction(finding({ paths: ["Notes/主题.md"], line: 12 }))).toEqual({
      kind: "note",
      path: "Notes/主题.md",
      line: 12,
    });
  });

  it("「还没有标签」通向全库补齐确认卡——它指的是一批笔记，且那张卡还能解除文件夹停用", () => {
    expect(primaryAction(finding({ kind: "untagged", paths: [], count: 12 }))).toEqual({
      kind: "rescan",
    });
    expect(fixAction(finding({ kind: "untagged", paths: [], fix: "rescan" }))).toEqual({
      kind: "rescan",
    });
  });

  it("待整理积压通向批量确认卡——它指的是一堆资料，不是某一篇", () => {
    expect(primaryAction(finding({ kind: "distill-backlog", paths: [], count: 7 }))).toEqual({
      kind: "distill-batch",
    });
  });

  it("待沉淀积压掀开文件树的「隐藏记录」，并带用户去最旧的那一篇（PRD-06-055）", () => {
    expect(
      primaryAction(
        finding({ kind: "settle-backlog", paths: ["Notes/草稿甲.md", "Notes/草稿乙.md"], count: 7 }),
      ),
    ).toEqual({ kind: "show-drafts", path: "Notes/草稿甲.md" });
    // 一篇芯片都没有时照常掀开树——"有 N 篇记录待沉淀"这句话本身仍然成立，
    // 而这一类**没有**「修复」按钮：把草稿判成知识只有用户有资格（PRD-06-053）。
    expect(primaryAction(finding({ kind: "settle-backlog", paths: [], count: 7 }))).toEqual({
      kind: "show-drafts",
      path: null,
    });
    expect(fixAction(finding({ kind: "settle-backlog", paths: [], fix: null }))).toBeNull();
  });

  it("读不了的文件夹在访达里亮出来，而不是当成笔记去打开（V1b）", () => {
    const action = primaryAction(finding({ kind: "unreadable-folder", paths: ["锁住"] }));
    expect(action).toEqual({ kind: "reveal", path: "锁住" });
    expect(primaryActionKey(finding({ kind: "unreadable-folder", paths: ["锁住"] }))).toBe("checkup.action.reveal");
    expect(fixAction(finding({ kind: "unreadable-folder", paths: ["锁住"] }))).toBeNull();
  });

  it("出处已删除的记忆：主按钮是「保留」（= 忽略），修复按钮按 Rust 给的条目 id 移入历史", () => {
    const missing = finding({
      id: "memory-source-missing:019d",
      kind: "memory-source-missing",
      paths: ["Knowledge/关于我.md"],
      fix: "memory-forget",
      memory_items: [{ id: "019d", text: "回复用中文" }],
    });
    expect(primaryAction(missing)).toEqual({ kind: "keep" });
    expect(primaryActionKey(missing)).toBe("checkup.action.keep");
    expect(fixAction(missing)).toEqual({ kind: "memory-forget", id: "019d" });
    expect(fixActionKey(missing)).toBe("checkup.action.moveToHistory");
    expect(pairForgetActions(missing)).toEqual([]);
    // 没有条目 id 就没有移入历史按钮——不给一个点了不知道动哪条的按钮。
    expect(fixAction({ ...missing, memory_items: [] })).toBeNull();
    for (const bundle of [zhWorkspace, enWorkspace] as unknown as Dict[]) {
      expect(lookup(bundle, "checkup.action.moveToHistory")).toBeTruthy();
      expect(lookup(bundle, "checkup.memoryForgetFailed")).toBeTruthy();
    }
  });

  it("长期没用到的常驻记忆：主按钮移到人与项目，修复按钮移入历史；过长卡只把人带到记忆页", () => {
    const unused = finding({
      id: "memory-resident-stale:019e",
      kind: "memory-resident-stale",
      paths: ["Knowledge/关于我.md"],
      line: 6,
      fix: "memory-forget",
      memory_items: [{ id: "019e", text: "我在做北极星" }],
    });
    expect(primaryAction(unused)).toEqual({ kind: "memory-move", id: "019e" });
    expect(primaryActionKey(unused)).toBe("checkup.action.moveToPeople");
    expect(fixAction(unused)).toEqual({ kind: "memory-forget", id: "019e" });
    expect(fixActionKey(unused)).toBe("checkup.action.moveToHistory");
    expect(primaryAction({ ...unused, memory_items: [] })).toBeNull();
    const tooLong = finding({
      id: "memory-resident-overflow:Knowledge/关于我.md",
      kind: "memory-resident-overflow",
      paths: ["Knowledge/关于我.md"],
      count: 3,
    });
    expect(primaryAction(tooLong)).toEqual({ kind: "note", path: "Knowledge/关于我.md", line: null });
    expect(fixAction(tooLong)).toBeNull();
    for (const bundle of [zhWorkspace, enWorkspace] as unknown as Dict[]) {
      expect(lookup(bundle, "checkup.action.moveToPeople")).toBeTruthy();
      expect(lookup(bundle, "checkup.memoryMoveFailed")).toBeTruthy();
    }
  });

  it("重复卡：主按钮保留，修复按钮按两条 id 出合并预览；冲突卡：每条一个移入历史、没有整卡修复", () => {
    const items = [
      { id: "019a", text: "回复用中文" },
      { id: "019b", text: "请用中文回答" },
    ];
    const duplicate = finding({
      id: "memory-duplicate:019a|019b|f1|f2",
      kind: "memory-duplicate",
      paths: ["Knowledge/关于我.md"],
      fix: "memory-merge",
      memory_items: items,
    });
    expect(primaryAction(duplicate)).toEqual({ kind: "keep" });
    expect(primaryActionKey(duplicate)).toBe("checkup.action.keep");
    expect(fixAction(duplicate)).toEqual({ kind: "memory-merge", ids: ["019a", "019b"] });
    expect(fixActionKey(duplicate)).toBe("checkup.action.merge");
    expect(pairForgetActions(duplicate)).toEqual([]);
    expect(fixAction({ ...duplicate, memory_items: items.slice(0, 1) })).toBeNull();

    const conflict = finding({
      id: "memory-conflict:019a|019b|f1|f2",
      kind: "memory-conflict",
      paths: ["Knowledge/关于我.md"],
      fix: "memory-forget",
      memory_items: items,
    });
    expect(primaryAction(conflict)).toEqual({ kind: "keep" });
    // 整卡没有「移入历史」：忘哪一条由用户在那一条旁边点，系统不替用户判。
    expect(fixAction(conflict)).toBeNull();
    expect(pairForgetActions(conflict)).toEqual([
      { kind: "memory-forget", id: "019a" },
      { kind: "memory-forget", id: "019b" },
    ]);
    for (const bundle of [zhWorkspace, enWorkspace] as unknown as Dict[]) {
      for (const key of [
        "checkup.action.merge",
        "checkup.memoryMergeFailed",
        "checkup.merge.label",
        "checkup.merge.hint",
        "checkup.merge.confirm",
        "checkup.merge.cancel",
      ]) {
        expect(lookup(bundle, key), `缺 ${key}`).toBeTruthy();
      }
    }
  });

  it("没有涉及页的发现不给主按钮（绝不给一个点了什么都不发生的按钮）", () => {
    expect(primaryAction(finding({ kind: "orphan", paths: [] }))).toBeNull();
  });

  it("「修复经预览」只认 Rust 给的 fix 字段", () => {
    expect(fixAction(finding({ fix: "rescan" }))).toEqual({ kind: "rescan" });
    // 前端不自己决定谁可以修：Rust 没给 fix 就没有修复按钮，哪怕种类看起来"应该能修"。
    expect(fixAction(finding({ kind: "orphan", fix: null }))).toBeNull();
  });
});

describe("体检卡的动态文案", () => {
  it("每一类发现的标题与说明在中英文案里都在场", () => {
    for (const kind of KINDS) {
      for (const bundle of [zhWorkspace, enWorkspace] as unknown as Dict[]) {
        expect(lookup(bundle, `checkup.card.${kind}.title`), `缺 ${kind}.title`).toBeTruthy();
        expect(lookup(bundle, `checkup.card.${kind}.desc`), `缺 ${kind}.desc`).toBeTruthy();
        // 「怎么办」不是可选的：体检刻意不自动修，缺了这一句这张卡就只是在指责用户。
        expect(lookup(bundle, `checkup.card.${kind}.todo`), `缺 ${kind}.todo`).toBeTruthy();
      }
    }
  });

  it("每一类主按钮的文案 key 都能查到", () => {
    for (const kind of KINDS) {
      const key = primaryActionKey(finding({ kind }));
      for (const bundle of [zhWorkspace, enWorkspace] as unknown as Dict[]) {
        expect(lookup(bundle, key), `缺 ${key}`).toBeTruthy();
      }
    }
  });
});
