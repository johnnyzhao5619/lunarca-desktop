// @vitest-environment happy-dom
/**
 * 记忆的预览 / 回执卡（PRD-16-069/070）：改过的节与整句原样交给确认，勾掉的条目不忘，
 * 回执里忘掉的条目能一键恢复；「记住：」不进对话。
 */

import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { MemoryTransparency } from "../../components/MemoryTransparency";
import { ChatMemoryCard } from "./ChatMemoryCard";
import { memoryCardOf, withoutPendingTurn, type MemoryCard } from "./chat-memory-card";
import type { MemoryItemDto } from "../../ipc/bindings";

afterEach(cleanup);

const item = (id: string, text: string, section = "preference"): MemoryItemDto => ({
  id,
  section,
  text,
  source_path: null,
  handwritten: false,
  evidence: null,
});

function mount(card: MemoryCard) {
  const handlers = {
    onConfirmRemember: vi.fn(),
    onConfirmForget: vi.fn(),
    onConfirmSplit: vi.fn(),
    onRestore: vi.fn(),
    onOpenPage: vi.fn(),
    onDismiss: vi.fn(),
  };
  render(withI18n(<ChatMemoryCard card={card} {...handlers} />));
  return handlers;
}

describe("memoryCardOf", () => {
  it("写入结果映射成回执、过时或失败", () => {
    const saved = memoryCardOf("forget", {
      status: "ok",
      data: { kind: "saved", page_path: "Knowledge/关于我.md", items: [item("h", "旧的", "history")] },
    });
    expect(saved).toEqual({
      kind: "saved",
      action: "forget",
      pagePath: "Knowledge/关于我.md",
      items: [item("h", "旧的", "history")],
    });
    expect(memoryCardOf("remember", { status: "ok", data: { kind: "stale" } })).toEqual({ kind: "stale" });
    expect(memoryCardOf("restore", { status: "error", error: "X" })).toEqual({ kind: "failed" });
  });
});

describe("withoutPendingTurn", () => {
  it("只撤掉刚放上去的那一问一答", () => {
    const messages = [
      { id: "u0", role: "user" },
      { id: "a0", role: "assistant" },
      { id: "u1", role: "user" },
      { id: "a1", role: "assistant" },
    ];
    expect(withoutPendingTurn(messages, "a1").map((m) => m.id)).toEqual(["u0", "a0"]);
    expect(withoutPendingTurn(messages, "nope")).toBe(messages);
  });
});

describe("MemoryTransparency", () => {
  it("来源分三种：出自笔记不加标签，输入框记下的是「对话中记下」，页面里手写的才是「手写」", () => {
    render(
      withI18n(
        <MemoryTransparency
          memory={{
            items: [
              { ...item("a", "出自笔记的"), source_path: "Chats/c.md" },
              item("b", "输入框记下的"),
              { ...item("c", "页面里手写的"), handwritten: true },
            ],
            truncated: 0,
            excluded: [],
          }}
          onSkip={vi.fn()}
          onForget={vi.fn()}
          busy={false}
        />,
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: /已带上 3 条记忆/ }));
    expect(screen.getAllByText("对话中记下")).toHaveLength(1);
    expect(screen.getAllByText("手写")).toHaveLength(1);
    const labelOf = (text: string) =>
      screen.getByText(text).closest("li")?.querySelector(".luna-chat-sources__material")?.textContent ?? null;
    expect(labelOf("出自笔记的")).toBeNull();
    expect(labelOf("输入框记下的")).toBe("对话中记下");
    expect(labelOf("页面里手写的")).toBe("手写");
  });

  it("出处失效如实标：来源已变、来源已删除；出处还在的不加标签", () => {
    render(
      withI18n(
        <MemoryTransparency
          memory={{
            items: [
              { ...item("a", "出处还在的"), source_path: "Chats/a.md", evidence: "current" },
              { ...item("b", "原话被改掉的"), source_path: "Chats/b.md", evidence: "source_changed" },
              { ...item("c", "对话被删掉的"), source_path: "Chats/c.md", evidence: "missing" },
            ],
            truncated: 0,
            excluded: [],
          }}
          onSkip={vi.fn()}
          onForget={vi.fn()}
          busy={false}
        />,
      ),
    );
    fireEvent.click(screen.getByRole("button", { name: /已带上 3 条记忆/ }));
    const labelOf = (text: string) =>
      screen.getByText(text).closest("li")?.querySelector(".luna-chat-sources__material")?.textContent ?? null;
    expect(labelOf("出处还在的")).toBeNull();
    expect(labelOf("原话被改掉的")).toBe("来源已变");
    expect(labelOf("对话被删掉的")).toBe("来源已删除");
  });
});

describe("ChatMemoryCard", () => {
  it("「记住」把改过的节与整句交给确认，并说明原话的出处", () => {
    const handlers = mount({
      kind: "remember",
      preview: {
        section: "about",
        text: "我在做北极星项目",
        original: "对了我最近在做北极星",
        source: { path: "Chats/c.md", title: "周会" },
        fingerprint: "f",
        resident_sections: ["preference", "about"],
      },
    });
    expect(screen.getByText("对了我最近在做北极星")).toBeTruthy();
    expect(screen.getByText("出自对话「周会」")).toBeTruthy();
    fireEvent.change(screen.getByLabelText("放进哪一节"), { target: { value: "people" } });
    fireEvent.change(screen.getByDisplayValue("我在做北极星项目"), {
      target: { value: "北极星是我的项目" },
    });
    fireEvent.click(screen.getByRole("button", { name: "记住" }));
    expect(handlers.onConfirmRemember).toHaveBeenCalledWith("people", "北极星是我的项目");
  });

  it("所选的节不每轮带上时说明一句，就地改回常驻节说明即消失", () => {
    const hint = "这一节只在相关时被查到，不会每轮带上";
    mount({
      kind: "remember",
      preview: {
        section: "people",
        text: "北极星项目负责人是林岚",
        original: "记住：北极星负责人林岚",
        source: null,
        fingerprint: null,
        resident_sections: ["preference", "about"],
      },
    });
    expect(screen.getByText(hint)).toBeTruthy();
    fireEvent.change(screen.getByLabelText("放进哪一节"), { target: { value: "about" } });
    expect(screen.queryByText(hint)).toBeNull();
  });

  it("「忘掉」只交勾着的条目；命中的历史条目可直接恢复", () => {
    const handlers = mount({
      kind: "forget",
      preview: {
        items: [item("a", "回复用中文"), item("b", "先给结论")],
        history: [item("h", "旧的称呼", "history")],
        fingerprint: "f",
      },
    });
    fireEvent.click(screen.getByRole("checkbox", { name: /先给结论/ }));
    fireEvent.click(screen.getByRole("button", { name: "忘掉" }));
    expect(handlers.onConfirmForget).toHaveBeenCalledWith(["a"]);
    fireEvent.click(screen.getByRole("button", { name: "恢复「旧的称呼」" }));
    expect(handlers.onRestore).toHaveBeenCalledWith("h");
  });

  it("临时对话拦下记忆指令：说明没有记下、不出任何写入按钮", () => {
    mount({ kind: "refused", reason: "temporary" });
    expect(screen.getByText(/临时对话不读写记忆/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "记住" })).toBeNull();
    expect(screen.getByRole("button", { name: "关闭" })).toBeTruthy();
  });

  it("没有匹配就如实说，也没有「忘掉」按钮", () => {
    mount({ kind: "forget", preview: { items: [], history: [], fingerprint: "f" } });
    expect(screen.getByText("没有找到匹配的记忆。")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "忘掉" })).toBeNull();
  });

  it("「拆成一页」只交勾着的条目；已拆过的名称改为追加", () => {
    const people = [item("a", "苏蔓负责北极星", "people"), item("b", "苏蔓周三休假", "people")];
    const handlers = mount({
      kind: "split",
      preview: { name: "苏蔓", space: null, items: people, target_path: null, fingerprint: "f" },
    });
    expect(screen.getByText("把这些条目拆成「苏蔓」一页？")).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: /苏蔓周三休假/ }));
    fireEvent.click(screen.getByRole("button", { name: "拆成一页" }));
    expect(handlers.onConfirmSplit).toHaveBeenCalledWith(["a"]);
    cleanup();

    mount({
      kind: "split",
      preview: { name: "苏蔓", space: null, items: people, target_path: "Knowledge/苏蔓.md", fingerprint: "f" },
    });
    expect(screen.getByText("追加到「苏蔓」这一页？")).toBeTruthy();
    expect(screen.getByRole("button", { name: "追加到这一页" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "拆成一页" })).toBeNull();
    expect(screen.queryByText("工作")).toBeNull();
    cleanup();

    // 页面会建在哪个空间，确认之前就看得见。
    mount({
      kind: "split",
      preview: { name: "苏蔓", space: "工作", items: people, target_path: null, fingerprint: "f" },
    });
    expect(screen.getByText("工作")).toBeTruthy();
  });

  it("拆页没有匹配就如实说；回执打开的是拆出的那一页", () => {
    mount({ kind: "split", preview: { name: "老周", space: null, items: [], target_path: null, fingerprint: "f" } });
    expect(screen.getByText("「人与项目」里没有提到「老周」的记忆。")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "拆成一页" })).toBeNull();
    cleanup();

    const handlers = mount({ kind: "saved", action: "split", pagePath: "Knowledge/苏蔓.md", items: [] });
    expect(screen.getByText("已搬到这一页。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "打开这一页" }));
    expect(handlers.onOpenPage).toHaveBeenCalledWith("Knowledge/苏蔓.md");
  });

  it("忘掉的回执逐条可恢复，并能打开记忆页", () => {
    const handlers = mount({
      kind: "saved",
      action: "forget",
      pagePath: "Knowledge/关于我.md",
      items: [item("h", "回复用中文", "history")],
    });
    expect(screen.getByText("已移进历史，下一轮起不再生效。")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "恢复「回复用中文」" }));
    expect(handlers.onRestore).toHaveBeenCalledWith("h");
    fireEvent.click(screen.getByRole("button", { name: "打开记忆页" }));
    expect(handlers.onOpenPage).toHaveBeenCalledWith("Knowledge/关于我.md");
  });
});
