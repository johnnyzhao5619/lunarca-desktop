// @vitest-environment happy-dom
/** 一次文件夹导入在任务面板里收成一行（PRD-06-065、PRD-04-055）。 */
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { i18n } from "../../i18n/i18n";
import type { FolderImportDto, ProcStatus, ProcTaskDto } from "../../ipc/bindings";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { ProcessingQueuePanel, type ProcessingQueuePanelProps } from "./ProcessingQueuePanel";
import { useFolderImports } from "./use-folder-imports";

const say = (key: string, options?: Record<string, unknown>) => i18n.t(`workspace:folderImport.${key}`, options);
const proc = (key: string, options?: Record<string, unknown>) => i18n.t(`workspace:processing.${key}`, options);

const QUEUED: ProcStatus = { state: "queued" };
const DONE: ProcStatus = { state: "done", data: { note_rel: "Documents/a.md", awaiting_review: 0 } };
const FAILED: ProcStatus = {
  state: "failed",
  data: { code: "DOC_ENCRYPTED: 这个文件设了打开密码，没有导入。", retryable: false, retry_charges_again: false },
};
const RUNNING: ProcStatus = { state: "running", data: { step: "recognizing", done: 3, total: 9 } };

function task(id: string, status: ProcStatus, folder: number | null = 7, patch: Partial<ProcTaskDto> = {}): ProcTaskDto {
  return {
    id,
    kind: "import_document",
    label: `${id}.pdf`,
    note_rel: null,
    folder: null,
    status,
    executed_by: null,
    queue: null,
    held: null,
    restored: false,
    asr_model_fallback: false,
    folder_import: folder,
    ...patch,
  };
}

function folder(patch: Partial<FolderImportDto> = {}): FolderImportDto {
  return {
    id: 7,
    name: "客户合同",
    folder: "Documents/客户合同",
    pending: 0,
    imported: 0,
    existing: 0,
    cancelled: 0,
    failed: [],
    skipped: [],
    ...patch,
  };
}

const noop = () => {};

function mount(patch: Partial<ProcessingQueuePanelProps>) {
  return render(
    <ConfirmHost>
      <ContextMenuHost>
      <ProcessingQueuePanel
        view="now"
        onViewChange={noop}
        items={[]}
        folderImports={[]}
        onReorder={noop}
        onRemove={noop}
        onCancel={noop}
        onRetry={noop}
        onUseCloud={noop}
        onStopFolder={noop}
        onClearDone={noop}
        onClearUnsuccessful={noop}
        onSelectNote={noop}
        onClose={noop}
        {...patch}
      />
      </ContextMenuHost>
    </ConfirmHost>,
  );
}

/** 某一段里最外层的那些行。 */
function rowsIn(section: string): HTMLElement[] {
  const title = screen.queryByRole("heading", { name: section });
  return [...(title?.parentElement?.querySelectorAll<HTMLElement>(":scope > ul > li") ?? [])];
}

beforeEach(resetBindingsDouble);
afterEach(cleanup);

it("还在做：一行显示做到第几份和正在做的那份，逐份的先收着；单独导入的照旧各占一行", () => {
  mount({
    items: [task("a", DONE), task("b", RUNNING), task("c", QUEUED), task("d", QUEUED), task("单独", QUEUED, null)],
    folderImports: [folder({ pending: 3, imported: 1 })],
  });
  const active = rowsIn(proc("active"));
  expect(active).toHaveLength(2);
  const row = active[0]!;
  expect(row.textContent).toContain("客户合同");
  expect(row.textContent).toContain(say("progress", { done: 1, total: 4 }));
  expect(within(row).getByText("b.pdf")).toBeTruthy();
  expect(within(row).getByRole("progressbar")).toBeTruthy();
  expect(within(row).queryByText("c.pdf")).toBeNull();
  expect(active[1]!.textContent).toContain("单独.pdf");
  expect(rowsIn(proc("doneSection")), "做完的那份归在它名下").toHaveLength(0);

  fireEvent.click(within(row).getByRole("button", { name: say("detail") }));
  for (const name of ["a.pdf", "b.pdf", "c.pdf", "d.pdf"]) {
    expect(within(row).getAllByText(name), name).toHaveLength(1);
  }
});

it("「停下」停的是这一次；展开后仍能只取消一份", () => {
  const onStopFolder = vi.fn();
  const onCancel = vi.fn();
  mount({ items: [task("b", RUNNING)], folderImports: [folder({ pending: 1 })], onStopFolder, onCancel });
  fireEvent.click(screen.getByRole("button", { name: say("stop") }));
  expect(onStopFolder).toHaveBeenCalledWith(7);
  fireEvent.click(screen.getByRole("button", { name: proc("cancel") }));
  expect(onCancel).toHaveBeenCalledWith("b");
});

it("等额度的那份不展开也看得见，去处的按钮一起在", () => {
  mount({
    items: [task("a", QUEUED, 7, { held: "quota", kind: "import" }), task("b", QUEUED)],
    folderImports: [folder({ pending: 2 })],
  });
  const row = rowsIn(proc("active"))[0]!;
  expect(within(row).getByText(proc("held.quota"))).toBeTruthy();
  expect(within(row).getByRole("button", { name: proc("prepareLocalModel") })).toBeTruthy();
});

it("做完了：有没成的归「未成功」，写各几份；展开看哪些没成、哪些跳过和原因", () => {
  mount({
    items: [task("a", DONE), task("b", FAILED)],
    folderImports: [
      folder({
        imported: 1,
        existing: 2,
        failed: [{ reason: FAILED.data.code, files: ["b.pdf"] }],
        skipped: [{ reason: "DOC_UNSUPPORTED: 不支持这种文件。", files: ["图/x.png", "图/y.png"] }],
      }),
    ],
  });
  expect(rowsIn(proc("doneSection"))).toHaveLength(0);
  const row = rowsIn(proc("unsuccessful"))[0]!;
  for (const [key, count] of [["imported", 1], ["existing", 2], ["failed", 1], ["skipped", 2]] as const) {
    expect(row.textContent, key).toContain(say(key, { count }));
  }
  expect(row.textContent, "没有取消的就不提").not.toContain(say("cancelled", { count: 0 }));
  expect(within(row).queryByRole("button", { name: say("stop") })).toBeNull();
  expect(row.textContent).not.toContain("图/x.png");

  fireEvent.click(within(row).getByRole("button", { name: say("detail") }));
  expect(row.textContent).toContain("图/x.png");
  expect(within(row).getByText(say("reason", { count: 2, reason: "不支持这种文件。" }))).toBeTruthy();
  // 没成的那份已经是一行任务，不再按原因列第二遍。
  expect(within(row).getAllByText(/b\.pdf/u)).toHaveLength(1);
});

it("没成的任务清走之后归「已完成」，没成的原因仍在明细里", () => {
  mount({
    items: [task("a", DONE)],
    folderImports: [folder({ imported: 1, failed: [{ reason: FAILED.data.code, files: ["b.pdf"] }] })],
  });
  const row = rowsIn(proc("doneSection"))[0]!;
  fireEvent.click(within(row).getByRole("button", { name: say("detail") }));
  expect(within(row).getByText(say("reason", { count: 1, reason: "这个文件设了打开密码，没有导入。" }))).toBeTruthy();
  expect(row.textContent).toContain("b.pdf");
});

it("名下任务都清走：「进行中」页签不再有它，「历史」里还查得到；没做完的不进历史", () => {
  const imports = [
    folder({ id: 8, name: "还在做", pending: 1 }),
    folder({ imported: 3, skipped: [{ reason: "FOLDER_LINK: 这是一个链接。", files: ["旧版"] }] }),
  ];
  mount({ items: [], folderImports: imports });
  expect(screen.queryByText("客户合同")).toBeNull();
  cleanup();

  setCommandReply("listUsage", []);
  mount({ view: "history", items: [], folderImports: imports });
  const row = rowsIn(say("recent"))[0]!;
  expect(row.textContent).toContain("客户合同");
  expect(row.textContent).toContain(say("imported", { count: 3 }));
  expect(screen.queryByText("还在做")).toBeNull();
});

it("账还没取到时不先把几百份摊开；取到了而账里没有的（太久以前的）照旧各占一行", () => {
  const items = [task("a", QUEUED), task("b", QUEUED)];
  mount({ items, folderImports: null });
  expect(screen.queryByText("a.pdf")).toBeNull();
  cleanup();
  mount({ items, folderImports: [] });
  expect(rowsIn(proc("active"))).toHaveLength(2);
});

it("任务的状态变了才重新取账，进度推进时不取", async () => {
  setCommandReply("folderImports", [folder()]);
  const view = renderHook(({ items, open }) => useFolderImports(open, items), {
    initialProps: { open: false, items: [task("a", RUNNING)] },
  });
  expect(commandMock("folderImports"), "面板没开不取").not.toHaveBeenCalled();
  view.rerender({ open: true, items: [task("a", RUNNING)] });
  await waitFor(() => expect(view.result.current).toEqual([folder()]));
  view.rerender({ open: true, items: [task("a", { state: "running", data: { step: "recognizing", done: 4, total: 9 } })] });
  expect(commandMock("folderImports")).toHaveBeenCalledTimes(1);
  await act(async () => view.rerender({ open: true, items: [task("a", DONE)] }));
  expect(commandMock("folderImports")).toHaveBeenCalledTimes(2);
});
