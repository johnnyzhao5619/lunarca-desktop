// @vitest-environment happy-dom
/**
 * 处理队列面板的结构守护（PRD-04-055 三段修订，2026-09-07）。
 *
 * 钉住四件真机上出过的事：
 * ① 失败原因**完整可读**——渲染的是人话、`title` 是同一句话（此前 title 是诊断码，正文被
 *    45% 宽 + nowrap 截成「任务未能完成。请检查所…」）；
 * ② 失败项归「未成功」段，不再顶着「已完成」的标题；「清除已完成」只在有成功项时出现；
 * ③ 已完成项用一枚真按钮「打开」跳转，整行 `li` 不挂点击（键盘可达）；
 * ④ 排队项显示位次，上移 / 下移是两枚不同字形（不靠 CSS 旋转区分）。
 */
import { createElement, type ReactNode } from "react";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createInstance, type i18n as I18nInstance } from "i18next";
import { I18nextProvider } from "react-i18next";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import workspace from "../../i18n/locales/zh-CN/workspace.json";
import transcribe from "../../i18n/locales/zh-CN/transcribe.json";
import common from "../../i18n/locales/zh-CN/common.json";
import type { ProcStatus, ProcTaskDto } from "../../ipc/bindings";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ProcessingQueuePanel } from "./ProcessingQueuePanel";

const i18n: I18nInstance = createInstance();
void i18n.init({
  lng: "zh-CN",
  fallbackLng: "zh-CN",
  defaultNS: "workspace",
  resources: { "zh-CN": { workspace, transcribe, common } },
  interpolation: { escapeValue: false },
});

function task(id: string, status: ProcStatus, label = `note-${id}`): ProcTaskDto {
  return {
    id,
    kind: "merge",
    label,
    note_rel: null,
    folder: null,
    status,
    executed_by: null,
    queue: null,
    held: null,
    restored: false,
    asr_model_fallback: false,
    folder_import: null,
  };
}

const noop = () => {};

function mount(items: ProcTaskDto[], overrides: Partial<React.ComponentProps<typeof ProcessingQueuePanel>> = {}) {
  const wrap = (children: ReactNode) =>
    createElement(I18nextProvider, { i18n }, createElement(ConfirmHost, null, children));
  return render(
    wrap(
      createElement(ProcessingQueuePanel, {
        view: "now",
        onViewChange: noop,
        items,
        folderImports: [],
        onStopFolder: noop,
        onReorder: noop,
        onRemove: noop,
        onCancel: noop,
        onRetry: noop,
        onUseCloud: noop,
        onClearDone: noop,
        onClearUnsuccessful: noop,
        onSelectNote: noop,
        onClose: noop,
        ...overrides,
      }),
    ),
  );
}

const failed: ProcStatus = { state: "failed", data: { code: "DISTILL_JOB: QUOTA_EXHAUSTED", retryable: true, retry_charges_again: false } };
const done: ProcStatus = { state: "done", data: { note_rel: "Notes/a.md", awaiting_review: 0 } };

describe("处理队列面板（三段）", () => {
  // 无 globals 时 RTL 不自动清理：不清的话下一个用例会查到上一个用例的面板。
  afterEach(cleanup);

  it("失败原因是完整人话，title 是同一句话，诊断码另置小字", () => {
    mount([task("1", failed)]);
    const reason = document.querySelector(".luna-proc-queue__reason") as HTMLElement;
    expect(reason).not.toBeNull();
    const text = reason.textContent ?? "";
    expect(text).toContain("额度");
    expect(reason.getAttribute("title")).not.toContain("QUOTA_EXHAUSTED");
    expect(text).toContain(reason.getAttribute("title") ?? "∅");
    expect(reason.querySelector("code")?.textContent).toBe("DISTILL_JOB: QUOTA_EXHAUSTED");
  });

  it("因缺 AI 没成的：第一行给去登录与下载，重试照旧；翻译按翻译要的模型判断，补齐了就不给", async () => {
    const missing: ProcStatus = {
      state: "failed",
      data: { code: "DISTILL_JOB: PROVIDER_NOT_CONFIGURED", retryable: true, retry_charges_again: false },
    };
    const steps = () =>
      [...document.querySelectorAll(".luna-ai-gate__steps button")].map((el) => [el.textContent, el.closest("[data-state]")?.textContent?.includes("note-2")]);
    const compute = async (list: string[]) => {
      setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: list }) });
      await act(() => refreshComputeStatus());
    };
    const items = [task("1", failed), task("2", missing), task("3", missing)];
    await compute(["chat"]);
    mount(items);
    expect(steps()).toEqual([
      [common.failure.action.sign_in, true],
      [common.failure.action.download_model, true],
    ]);
    expect(document.querySelectorAll(".luna-btn--primary")).toHaveLength(0);
    expect(screen.getAllByRole("button", { name: workspace.processing.retry })).toHaveLength(3);
    cleanup();
    mount([{ ...task("2", missing), kind: "translate" }]);
    expect(steps()).toEqual([]);
    cleanup();
    // 上次会话留下的历史不能重试，补齐了也救不回它。
    mount([{ ...task("2", missing), restored: true }]);
    expect(steps()).toEqual([]);
    cleanup();
    mount(items);
    await compute([]);
    expect(steps()).toEqual([]);
    resetBindingsDouble();
  });

  it("后端已经写好的原因只说一遍：诊断码那格只留码", () => {
    mount([task("1", { state: "failed", data: { code: "DOC_CORRUPT: 文件打不开。", retryable: false, retry_charges_again: false } })]);
    const reason = document.querySelector(".luna-proc-queue__reason") as HTMLElement;
    expect(reason.textContent).toBe("文件打不开。 DOC_CORRUPT");
  });

  it("结果取不回的失败：重试按钮自己说出会再次计费（判据来自 Rust）", () => {
    const charged: ProcStatus = {
      state: "failed",
      data: { code: "TRANSCRIBE_JOB: RESULT_UNAVAILABLE", retryable: true, retry_charges_again: true },
    };
    const { container } = mount([task("1", charged), task("2", failed)]);
    const labels = Array.from(container.querySelectorAll(".luna-proc-queue__item-actions button")).map(
      (el) => el.textContent ?? "",
    );
    expect(labels.some((label) => label.includes("会再次计费"))).toBe(true);
    expect(labels.filter((label) => label.includes("会再次计费"))).toHaveLength(1);
  });

  it("导入选的模型已被卸载、改按设置转写：完成项如实标出（PRD-05-003）", () => {
    const { container } = mount([{ ...task("1", done), asr_model_fallback: true }, task("2", done)]);
    const [fellBack, plain] = Array.from(container.querySelectorAll("li"));
    // 说明另起一行：与文件名同一行时，文件名被挤没、「打开」被推出面板。
    const note = within(fellBack!).getByText(workspace.processing.modelFallback);
    expect(note.closest(".luna-proc-queue__item-row")).toBeNull();
    expect(within(fellBack!).getByText(workspace.processing.done)).toBeTruthy();
    expect(within(plain!).queryByText(workspace.processing.modelFallback)).toBeNull();
    expect(within(plain!).getByText(workspace.processing.done)).toBeTruthy();
  });

  it("等云端额度的排队项写明在等什么，并给出准备本机模型；普通排队项没有（PRD-04-055）", () => {
    const { container } = mount([
      { ...task("1", { state: "queued" } as ProcStatus), held: "quota" },
      task("2", { state: "queued" } as ProcStatus),
    ]);
    const [held, plain] = Array.from(container.querySelectorAll("li"));
    expect(within(held!).getByText("等云端额度恢复")).toBeTruthy();
    expect(within(held!).getByRole("button", { name: "准备本机模型" })).toBeTruthy();
    expect(within(plain!).queryByRole("button", { name: "准备本机模型" })).toBeNull();
  });

  it("翻译等额度时不提示准备本机模型，给去账户的按钮（ADR-193 ③）", () => {
    const { container } = mount([
      { ...task("1", { state: "queued" } as ProcStatus), kind: "translate", held: "quota" },
    ]);
    const held = within(container.querySelector("li")!);
    expect(held.getByRole("button", { name: "打开账户设置" })).toBeTruthy();
    expect(held.queryByRole("button", { name: "准备本机模型" })).toBeNull();
  });

  it("因本机忙等着的排队项可以改由云端现在就做（ADR-193 ⑤）", () => {
    const onUseCloud = vi.fn();
    const { container } = mount(
      [{ ...task("1", { state: "queued" } as ProcStatus), held: "busy" }],
      { onUseCloud },
    );
    const held = container.querySelector("li")!;
    expect(within(held).getByText("等电脑缓下来")).toBeTruthy();
    fireEvent.click(within(held).getByRole("button", { name: "现在用云端做" }));
    expect(onUseCloud).toHaveBeenCalledWith("1");
  });

  it("失败与取消归「未成功」段，成功归「已完成」段；两枚清除各自只在本段非空时出现", () => {
    const { container } = mount([task("1", failed), task("2", { state: "cancelled" }), task("3", done)]);
    const titles = Array.from(container.querySelectorAll(".luna-proc-queue__section-title")).map(
      (el) => el.textContent,
    );
    expect(titles).toEqual(["未成功", "已完成"]);
    // 两枚「清除」收进页头「⋯」（ADR-137 H8）；「清除未成功」是危险项。关闭走 IconButton 原语。
    expect(screen.getByRole("button", { name: "关闭" }).className).toContain("luna-icon-btn");
    fireEvent.click(screen.getByRole("button", { name: "更多" }));
    expect(screen.getByRole("menuitem", { name: "清除已完成" })).toBeTruthy();
    expect(screen.getByRole("menuitem", { name: "清除未成功" }).getAttribute("data-tone")).toBe("danger");
    cleanup();

    const second = mount([task("4", failed)]);
    fireEvent.click(within(second.container).getByRole("button", { name: "更多" }));
    expect(within(second.container).queryByRole("menuitem", { name: "清除已完成" })).toBeNull();
    expect(within(second.container).getByRole("menuitem", { name: "清除未成功" })).toBeTruthy();
  });

  it("已完成项用真按钮「打开」跳转，整行不挂点击", () => {
    const onSelectNote = vi.fn();
    mount([task("1", done)], { onSelectNote });
    const row = document.querySelector('.luna-proc-queue__item[data-state="done"]') as HTMLElement;
    expect(row.getAttribute("data-clickable")).toBeNull();
    const open = within(row).getByRole("button", { name: "打开" });
    fireEvent.click(open);
    expect(onSelectNote).toHaveBeenCalledWith("Notes/a.md");
  });

  it("上次会话回填的失败项：标「上次会话」、原因可读、没有重试、有移除（PRD-04-062）", () => {
    mount([{ ...task("9", failed), restored: true }]);
    expect(screen.getByText("上次会话")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "重试" })).toBeNull();
    expect(screen.getByRole("button", { name: "移除" })).toBeTruthy();
    expect(document.querySelector(".luna-proc-queue__reason")?.textContent).toContain("额度");
  });

  it("排队项显示位次；调序与移除在行菜单里，上移 / 下移是两枚不同字形，不靠旋转区分", () => {
    mount([task("1", { state: "queued" }), task("2", { state: "queued" })]);
    expect(screen.getByText("第 2 位")).toBeTruthy();
    // 每行只露一个入口（ADR-137 H8）：三枚图标钮收进行菜单。
    fireEvent.click(screen.getAllByRole("button", { name: "调整顺序" })[1]);
    const up = screen.getByRole("menuitem", { name: "上移" });
    const downBtn = screen.getByRole("menuitem", { name: "下移" });
    expect(screen.getByRole("menuitem", { name: "移除" })).toBeTruthy();
    expect(up.querySelector("svg")?.innerHTML).not.toBe(downBtn.querySelector("svg")?.innerHTML);
    const css = readFileSync(resolve(__dirname, "processing.css"), "utf8");
    expect(css).not.toContain("rotate(180deg)");
    // 状态位不再截断长句：原因走独立一行，状态位只放短标签。
    expect(css).not.toMatch(/__item-status[\s\S]*?max-inline-size: 45%/);
  });

  it("失败原因全文换行显示：不跟状态栏的不换行，也不限行数", () => {
    const css = readFileSync(resolve(__dirname, "processing.css"), "utf8");
    const rule = (name: string) => css.match(new RegExp(`\\n\\.${name} \\{([^}]*)\\}`, "u"))?.[1] ?? "";
    expect(rule("luna-proc-queue")).toContain("white-space: normal");
    expect(rule("luna-proc-queue__reason")).toContain("overflow-wrap: anywhere");
    expect(rule("luna-proc-queue__reason")).not.toMatch(/line-clamp|overflow: hidden/);
  });

  it("入口用托盘字形，不再借用「重试」的旋转箭头", () => {
    const host = readFileSync(resolve(__dirname, "./ProcessingQueueEntry.tsx"), "utf8");
    expect(host).not.toContain("ArrowClockwiseIcon");
    expect(host).toContain("<QueueIcon");
  });
});
