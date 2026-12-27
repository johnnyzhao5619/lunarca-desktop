// @vitest-environment happy-dom
/** 删除不先问，删完在底部给「撤销」（PRD-21-023）；撤不回来的时候仍先问。 */

import { EditorState } from "@codemirror/state";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import type { BatchFailure, DeleteManyResult, TreeNode, Undeletion, UndeleteManyResult } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { DialogHost } from "../dialog/DialogHost";
import { SessionRegistry } from "../editor/session-registry";
import { DELETE_RECEIPT_MS, DeleteReceipt } from "./DeleteReceipt";
import { useFileActions, type ActionTarget } from "./use-file-actions";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const t = (key: string, options?: Record<string, unknown>) => i18n.t(`web:${key}`, options) as string;
const node = (path: string): TreeNode => ({ name: path.split("/").at(-1) ?? path, path, is_dir: false, file_id: path, size: 1, mtime_ms: 0, children: [] });
const TREE: TreeNode[] = [
  { name: "资料", path: "资料", is_dir: true, file_id: null, size: null, mtime_ms: null, children: [node("资料/a.md"), node("资料/b.md")] },
  node("甲.md"),
  node("乙.md"),
];
const target = (path: string): ActionTarget => ({ file_id: path, path, name: path });
const FOLDER: ActionTarget = { file_id: null, path: "资料", name: "资料" };
const undeletion = (path: string, rev = 4): Undeletion => ({ file_id: path, path, rev, last_rev: rev - 1 });
const failure = (path: string, code: string): BatchFailure => ({ file_id: path, path, code });

type Handlers = Record<string, (args: never) => unknown>;

function setup({ readOnly = null, open = null, on = {} }: { readOnly?: string | null; open?: string | null; on?: Handlers } = {}) {
  const defaults: Handlers = {
    head: ({ file_id }: { file_id: string }) => ({ rev: 3, path: file_id }),
    delete_many: ({ files }: { files: { file_id: string; rev: number }[] }): DeleteManyResult => ({
      deleted: files.map((file) => file.file_id),
      undoable: files.map((file) => undeletion(file.file_id, file.rev + 1)),
      failed: [],
    }),
    undelete_many: ({ files }: { files: Undeletion[] }): UndeleteManyResult => ({
      restored: files.map((file) => ({ file_id: file.file_id, path: file.path, rev: file.rev + 1 })),
      failed: [],
    }),
  };
  const call = vi.fn(async (cmd: string, args: unknown) => (on[cmd] ?? defaults[cmd])?.(args as never));
  const client = { call, onEvent: () => () => {} } as unknown as WorkerClient;
  const registry = new SessionRegistry({
    call: call as never,
    conflictLabel: () => "冲突",
    setTimeout: () => 0,
    clearTimeout: () => {},
  });
  const spies = { onNotice: vi.fn(), onRestored: vi.fn(), onDeleted: vi.fn((ids: readonly string[]) => (open && ids.includes(open) ? open : null)) };
  let remove: (...targets: ActionTarget[]) => Promise<void> = () => Promise.resolve();
  function Harness({ vaultId }: { vaultId: string }) {
    const files = useFileActions({ client, registry, vaultId, tree: TREE, readOnly, onOpen: vi.fn(), onNewNote: vi.fn(), ...spies });
    remove = files.remove;
    return <DeleteReceipt receipt={files.receipt} onDismiss={files.dismissReceipt} />;
  }
  const page = (vaultId: string) => <DialogHost><Harness vaultId={vaultId} /></DialogHost>;
  const view = render(page("v1"));
  return {
    ...spies,
    registry,
    calls: (cmd: string) => call.mock.calls.filter(([name]) => name === cmd).map(([, args]) => args),
    remove: (...targets: ActionTarget[]) => remove(...targets),
    switchVault: () => view.rerender(page("v2")),
  };
}

const undoButton = () => screen.findByRole("button", { name: t("note.delete.undo") });

it("删一篇：不弹确认，直接删；点「撤销」恢复，刚才开着的那篇交回去重新打开", async () => {
  const h = setup({ open: "甲.md" });
  await act(() => h.remove(target("甲.md")));
  expect(screen.queryByRole("alertdialog")).toBeNull();
  expect(h.calls("delete_many")).toEqual([{ files: [{ file_id: "甲.md", rev: 3 }] }]);
  expect(h.onDeleted).toHaveBeenCalledExactlyOnceWith(["甲.md"]);
  expect(screen.getByRole("status").textContent).toContain(t("note.delete.done", { name: "甲" }));
  fireEvent.click(await undoButton());
  await screen.findByText(t("note.delete.restored"));
  expect(h.calls("undelete_many")).toEqual([{ files: [undeletion("甲.md")] }]);
  expect(h.onRestored).toHaveBeenCalledExactlyOnceWith({ file_id: "甲.md", path: "甲.md", rev: 5 });
  expect(screen.queryByRole("button", { name: t("note.delete.undo") })).toBeNull();
});

it("文件夹写它的名字，几项一起写有几项；没开着的恢复后不打开", async () => {
  const h = setup();
  await act(() => h.remove(FOLDER));
  expect(screen.getByRole("status").textContent).toContain(t("note.delete.done", { name: "资料" }));
  await act(() => h.remove(FOLDER, target("资料/a.md"), target("甲.md")));
  expect(screen.getByRole("status").textContent).toContain(t("note.delete.doneMany", { count: 2 }));
  expect(h.calls("delete_many").at(-1)).toEqual({ files: ["资料/a.md", "资料/b.md", "甲.md"].map((file_id) => ({ file_id, rev: 3 })) });
  fireEvent.click(await undoButton());
  await screen.findByText(t("note.delete.restored"));
  expect(h.onRestored).not.toHaveBeenCalled();
});

it("提示留 8 秒；指针停在上面时不走", async () => {
  vi.useFakeTimers();
  const h = setup();
  await act(() => h.remove(target("甲.md")));
  const bar = screen.getByText(t("note.delete.done", { name: "甲" })).parentElement!;
  fireEvent.pointerEnter(bar);
  act(() => void vi.advanceTimersByTime(DELETE_RECEIPT_MS * 2));
  expect(screen.getByRole("status").textContent).not.toBe("");
  fireEvent.pointerLeave(bar);
  act(() => void vi.advanceTimersByTime(DELETE_RECEIPT_MS - 1));
  expect(screen.getByRole("status").textContent).not.toBe("");
  act(() => void vi.advanceTimersByTime(1));
  expect(screen.getByRole("status").textContent).toBe("");
});

it("删之前先把没存上的字存好，删的是存好的那一版", async () => {
  const h = setup({ on: { save: () => ({ kind: "saved", file_id: "甲.md", path: "甲.md", rev: 8 }) } });
  h.registry.open({ file_id: "甲.md", path: "甲.md", rev: 3, text: "旧" }, EditorState.create({ doc: "刚写的" }));
  await act(() => h.remove(target("甲.md")));
  expect(h.calls("save")).toHaveLength(1);
  expect(h.calls("delete_many")).toEqual([{ files: [{ file_id: "甲.md", rev: 8 }] }]);
});

it("有字存不上：撤销也拿不回来，仍先问，说清会丢", async () => {
  const h = setup({ on: { save: () => { throw new WorkerError("too_large"); } } });
  h.registry.open({ file_id: "甲.md", path: "甲.md", rev: 3, text: "旧" }, EditorState.create({ doc: "刚写的" }));
  void h.remove(target("甲.md"));
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain(t("note.delete.unsaved"));
  expect(h.calls("delete_many")).toEqual([]);
  fireEvent.click(within(dialog).getAllByRole("button", { name: t("common.cancel") })[0]);
  await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  expect(h.calls("delete_many")).toEqual([]);
});

it("云端空间已满：仍先问，删完没有「撤销」（恢复会被拒）", async () => {
  const h = setup({ readOnly: "sync_quota_exceeded" });
  void h.remove(target("甲.md"));
  const dialog = await screen.findByRole("alertdialog");
  expect(h.calls("delete_many")).toEqual([]);
  fireEvent.click(within(dialog).getByRole("button", { name: t("note.delete.confirm") }));
  await screen.findByText(t("note.delete.done", { name: "甲" }));
  expect(screen.queryByRole("button", { name: t("note.delete.undo") })).toBeNull();
});

it("别处刚改过：不删，写明原因，没有「撤销」", async () => {
  const h = setup({ on: { delete_many: () => ({ deleted: [], undoable: [], failed: [failure("甲.md", "changed_elsewhere")] }) } });
  await act(() => h.remove(target("甲.md")));
  expect(screen.getByRole("status").textContent).toBe(t("note.delete.changedElsewhere"));
  expect(h.onDeleted).toHaveBeenCalledExactlyOnceWith([]);
});

it("几个没删成：逐个列出能重试；不重试就写删掉了几个，撤销的也只是那几个", async () => {
  const h = setup({
    on: { delete_many: () => ({ deleted: ["资料/a.md"], undoable: [undeletion("资料/a.md")], failed: [failure("资料/b.md", "network_unavailable")] }) },
  });
  void h.remove(FOLDER);
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("资料/b.md");
  fireEvent.click(within(dialog).getAllByRole("button", { name: t("common.cancel") })[0]);
  await screen.findByText(t("note.delete.doneMany", { count: 1 }));
  fireEvent.click(await undoButton());
  await screen.findByText(t("note.delete.restored"));
  expect(h.calls("undelete_many")).toEqual([{ files: [undeletion("资料/a.md")] }]);
});

it("撤销时别处已经动过：写明没有动它；只是断网就留着「撤销」", async () => {
  const codes = ["network_unavailable", "changed_elsewhere"];
  const h = setup({ on: { undelete_many: () => ({ restored: [], failed: [failure("甲.md", codes.shift()!)] }) } });
  await act(() => h.remove(target("甲.md")));
  fireEvent.click(await undoButton());
  await screen.findByText(t("error.network_unavailable"));
  fireEvent.click(await undoButton());
  await screen.findByText(t("error.changed_elsewhere"));
  expect(screen.queryByRole("button", { name: t("note.delete.undo") })).toBeNull();
});

it("接连删两篇：后一篇等前一篇删完，提示换成后一篇的", async () => {
  const waiting: (() => void)[] = [];
  const h = setup({
    on: {
      delete_many: ({ files }: { files: { file_id: string; rev: number }[] }) =>
        new Promise<DeleteManyResult>((resolve) =>
          waiting.push(() => resolve({ deleted: files.map((file) => file.file_id), undoable: files.map((file) => undeletion(file.file_id)), failed: [] })),
        ),
    },
  });
  const both = Promise.all([h.remove(target("甲.md")), h.remove(target("乙.md"))]);
  await waitFor(() => expect(waiting).toHaveLength(1));
  await act(async () => waiting[0]());
  await waitFor(() => expect(waiting).toHaveLength(2));
  await act(async () => {
    waiting[1]();
    await both;
  });
  expect(screen.getByRole("status").textContent).toContain(t("note.delete.done", { name: "乙" }));
  fireEvent.click(await undoButton());
  await screen.findByText(t("note.delete.restored"));
  expect(h.calls("undelete_many")).toEqual([{ files: [undeletion("乙.md")] }]);
});

it("换了库：提示收起，不会拿着上一个库的删除去撤", async () => {
  const h = setup();
  await act(() => h.remove(target("甲.md")));
  h.switchVault();
  expect(screen.getByRole("status").textContent).toBe("");
});
