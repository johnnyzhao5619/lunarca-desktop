// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import type { WorkerClient } from "../../worker/worker-client";
import { DialogHost } from "../dialog/DialogHost";
import { UnsavedNotice } from "../session/UnsavedNotice";
import { Sidebar } from "./Sidebar";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("标题没找到：点「搜索正文」带着搜的词直接开始下载；正在下载时不重来一次", async () => {
  const start = vi.fn();
  const call = (cmd: string) => Promise.resolve(cmd === "search_titles" ? [] : { state: "none", done: 0, total: 0 });
  const sidebar = (state: "none" | "building") => <Sidebar client={{ call, onEvent: () => () => {} } as unknown as WorkerClient} tree={[]} recent={[]} selectedId={null} selectedPath={null}
    onSelect={vi.fn()} canCreate onNewNote={vi.fn()} onNewFolder={vi.fn()} entriesFor={() => []} batchEntriesFor={() => []} onMoveInto={vi.fn()} openTag={null}
    onTagOpened={vi.fn()} revealFolder={null} onFolderRevealed={vi.fn()} vaultSwitcher={null} folder="" onFolder={vi.fn()}
    fulltext={{ state: { state, done: 0, total: 0 }, problem: null, start, cancel: vi.fn() }} onRestored={vi.fn()} />;
  const searchText = async () => {
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "配乐" } });
    const empty = (await screen.findByText(i18n.t("search.empty"))).parentElement!;
    fireEvent.click(within(empty).getByRole("button", { name: i18n.t("search.fulltext") }));
  };
  const view = render(sidebar("none"));
  await searchText();
  expect(start).toHaveBeenCalledOnce();
  const box = screen.getByRole<HTMLInputElement>("searchbox");
  expect([box.value, document.activeElement]).toEqual(["配乐", box]);
  expect(screen.getByTestId("fulltext-gate")).toBeTruthy();
  view.unmount();
  render(sidebar("building"));
  await searchText();
  expect(start).toHaveBeenCalledOnce();
});

it("标题查询失败时能重试原查询，成功后才显示空结果", async () => {
  const titles = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce([]);
  const call = (cmd: string, args: object) => cmd === "search_titles"
    ? titles(args)
    : Promise.resolve({ state: "none", done: 0, total: 0 });
  render(<Sidebar client={{ call, onEvent: () => () => {} } as unknown as WorkerClient} tree={[]} recent={[]} selectedId={null} selectedPath={null}
    onSelect={vi.fn()} canCreate onNewNote={vi.fn()} onNewFolder={vi.fn()} entriesFor={() => []} batchEntriesFor={() => []} onMoveInto={vi.fn()} openTag={null}
      onTagOpened={vi.fn()} revealFolder={null} onFolderRevealed={vi.fn()} vaultSwitcher={null} folder="" onFolder={vi.fn()}
    fulltext={{ state: { state: "none", done: 0, total: 0 }, problem: null, start: vi.fn(), cancel: vi.fn() }} onRestored={vi.fn()} />);
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "test" } });
  expect((await screen.findByRole("alert")).textContent).toBe(i18n.t("search.failed"));
  expect(screen.queryByText(i18n.t("search.empty"))).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("common.retry") }));
  await screen.findByText(i18n.t("search.empty"));
  expect(titles.mock.calls).toEqual([[{ query: "test" }], [{ query: "test" }]]);
});

it("被拒绝的复制可重试，未带走的草稿需确认放弃", async () => {
  const next = vi.fn();
  const clipboard = vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
  render(<DialogHost><UnsavedNotice drafts={[
    { file_id: "a", path: "a.md", base_rev: 1, saved_text: "", text: "draft body" },
  ]} locked onContinue={next} /></DialogHost>);
  const copy = screen.getByRole("button", { name: i18n.t("unsaved.copy") });
  fireEvent.click(copy);
  await screen.findByRole("alert");
  expect(screen.queryByText("draft body")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("unsaved.continueLocked") }));
  await screen.findByRole("alertdialog");
  fireEvent.click(screen.getByRole("button", { name: i18n.t("common.cancel") }));
  expect(next).not.toHaveBeenCalled();
  fireEvent.click(copy);
  await screen.findByRole("button", { name: i18n.t("unsaved.copied") });
  expect(clipboard).toHaveBeenCalledWith("draft body");
  fireEvent.click(screen.getByRole("button", { name: i18n.t("unsaved.continueLocked") }));
  expect(next).toHaveBeenCalledOnce();
});
