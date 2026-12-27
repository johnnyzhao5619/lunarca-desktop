// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { EditorMenuEntry } from "@lunarca/editor-core/editor-host";
import i18n from "../../i18n/i18n";
import type { FileSummary, TreeNode } from "../../worker/protocol";
import type { WorkerClient } from "../../worker/worker-client";
import { matchFiles } from "./QuickOpen";
import { Sidebar } from "./Sidebar";
import { RESIZE_STEP_REM, SidebarResizer } from "./SidebarResizer";
import { dropTargets } from "./tree-drag";

beforeEach(() => window.localStorage.clear());
afterEach(cleanup);

const file = (path: string, mtime_ms = 0): TreeNode => ({ name: path.split("/").at(-1) ?? path, path, is_dir: false, file_id: path, size: 1, mtime_ms, children: [] });
const tree: TreeNode[] = [
  { name: "资料", path: "资料", is_dir: true, file_id: null, size: null, mtime_ms: null, children: [file("资料/a.md")] },
  file("b.md", 1),
  file("c.md", 3),
  file("d.md", 2),
];

function setup() {
  const onSelect = vi.fn();
  const move = vi.fn();
  const moveInto = vi.fn();
  const batch = (nodes: readonly TreeNode[]): EditorMenuEntry[] => [{ kind: "action", id: "move", label: "搬", onSelect: () => move(nodes.map((node) => node.path)) }];
  const client = { call: () => new Promise(() => {}), onEvent: () => () => {} } as unknown as WorkerClient;
  render(
    <Sidebar client={client} tree={tree} recent={[]} selectedId={null} selectedPath={null} onSelect={onSelect} canCreate onNewNote={vi.fn()} onNewFolder={vi.fn()}
      entriesFor={() => [{ kind: "action", id: "rename", label: "改", onSelect: vi.fn() }]} batchEntriesFor={batch} onMoveInto={moveInto} onRestored={vi.fn()} openTag={null}
      onTagOpened={vi.fn()} revealFolder={null} onFolderRevealed={vi.fn()} vaultSwitcher={null} folder="" onFolder={vi.fn()}
      fulltext={{ state: { state: "none", done: 0, total: 0 }, problem: null, start: vi.fn(), cancel: vi.fn() }} />,
  );
  const row = (name: string) => screen.getByRole("button", { name });
  const picked = () => [...document.querySelectorAll('[data-testid="note-tree"] [aria-pressed="true"]')].map((item) => item.getAttribute("aria-label"));
  return { onSelect, move, moveInto, row, picked };
}

it("⌘ 点加减选，⇧ 点选一段，普通点清掉选中并打开", () => {
  const h = setup();
  fireEvent.click(h.row("b.md"), { metaKey: true });
  fireEvent.click(h.row("d.md"), { shiftKey: true });
  expect(h.picked()).toEqual(["b.md", "c.md", "d.md"]);
  fireEvent.click(h.row("c.md"), { ctrlKey: true });
  expect(h.picked()).toEqual(["b.md", "d.md"]);
  expect(h.onSelect).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "搬" }));
  expect(h.move).toHaveBeenCalledWith(["b.md", "d.md"]);
  fireEvent.click(h.row("c.md"));
  expect(h.picked()).toEqual([]);
  expect(h.onSelect).toHaveBeenCalledOnce();
});

it("行菜单的「选择」之后，点笔记是加减选；取消选择后恢复打开", () => {
  const h = setup();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("nav.itemMenu", { name: "b.md" }) }));
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: i18n.t("nav.select") }));
  fireEvent.click(h.row("c.md"));
  expect(h.picked()).toEqual(["b.md", "c.md"]);
  expect(h.onSelect).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("nav.selectionClear") }));
  fireEvent.click(h.row("c.md"));
  expect(h.onSelect).toHaveBeenCalledOnce();
});

it("按修改时间排序：文件夹仍在前，选过就记住；笔记不显示 .md", () => {
  const h = setup();
  const rows = () => [...document.querySelectorAll('[data-testid="note-tree"] .luna-web-tree__row')];
  fireEvent.click(screen.getByRole("button", { name: i18n.t("nav.sort") }));
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: i18n.t("nav.sortBy.mtime") }));
  expect(rows().map((item) => item.getAttribute("aria-label"))).toEqual(["资料", "c.md", "d.md", "b.md"]);
  expect(rows().map((item) => item.textContent)).toEqual(["资料", "c", "d", "b"]);
  expect(h.picked()).toEqual([]);
  cleanup();
  setup();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("nav.sort") }));
  expect(screen.getByRole("menuitemcheckbox", { name: i18n.t("nav.sortBy.mtime") }).getAttribute("aria-checked")).toBe("true");
});

it("快速打开：标题与路径都能匹配，不匹配的不列", () => {
  const files: FileSummary[] = ["项目/周会.md", "周报.md", "归档/旧.md"].map((path) => ({ file_id: path, path, name: path.split("/").at(-1) ?? path, size: 0, mtime_ms: null }));
  expect(matchFiles(files, "周").map((hit) => hit.path).sort()).toEqual(["周报.md", "项目/周会.md"].sort());
  expect(matchFiles(files, "归档").map((hit) => hit.path)).toEqual(["归档/旧.md"]);
  expect(matchFiles(files, "没有")).toEqual([]);
});

/** 按住 `from` 行、移到 `to`（行或列表区）上松手。 */
function dragRow(from: HTMLElement, to: Element) {
  document.elementFromPoint = () => to;
  fireEvent.pointerDown(from, { button: 0, clientX: 0, clientY: 0 });
  fireEvent.pointerMove(window, { clientX: 40, clientY: 40 });
  fireEvent.pointerUp(window, { clientX: 40, clientY: 40 });
}
const dropZone = (id: string) => document.querySelector(`[data-drop-id="${id}"]`) as Element;

it("拖一篇笔记进文件夹：交给移动那一条路；拖进选中的一批里的一篇，整批一起走", async () => {
  const h = setup();
  dragRow(h.row("b.md"), dropZone("资料"));
  expect(h.moveInto).toHaveBeenCalledOnce();
  expect(h.moveInto.mock.calls[0][0].map((node: TreeNode) => node.path)).toEqual(["b.md"]);
  expect(h.moveInto.mock.calls[0][1]).toBe("资料");
  h.moveInto.mockClear();
  // 松手后的那个 click 被吞掉，下一个任务才恢复。
  await new Promise((resolve) => setTimeout(resolve, 0));
  fireEvent.click(h.row("b.md"), { metaKey: true });
  fireEvent.click(h.row("d.md"), { metaKey: true });
  dragRow(h.row("d.md"), dropZone("资料"));
  expect(h.moveInto.mock.calls[0][0].map((node: TreeNode) => node.path)).toEqual(["b.md", "d.md"]);
});

it("拖到原来所在的文件夹、拖进自己，都不做事；只点一下不算拖", () => {
  const h = setup();
  dragRow(h.row("b.md"), dropZone(""));
  dragRow(h.row("资料"), dropZone("资料"));
  fireEvent.pointerDown(h.row("b.md"), { button: 0, clientX: 0, clientY: 0 });
  fireEvent.pointerUp(window, { clientX: 0, clientY: 0 });
  expect(h.moveInto).not.toHaveBeenCalled();
});

it("拖到展开的文件夹里两行之间的缝隙：落进那个文件夹，不是根", async () => {
  // 上一条用例松手后吞 click 的监听下一个任务才摘。
  await new Promise((resolve) => setTimeout(resolve, 0));
  const h = setup();
  fireEvent.click(h.row("资料"));
  dragRow(h.row("b.md"), h.row("a.md").closest("ul") as Element);
  expect(h.moveInto.mock.calls[0][1]).toBe("资料");
});

it("落点判断：不能进自己的子孙，已在那里的不动，其余照搬", () => {
  const dir = (path: string) => ({ file_id: null, path, name: path });
  const note = (path: string) => ({ file_id: path, path, name: path });
  expect(dropTargets([dir("a")], "a/b")).toBeNull();
  expect(dropTargets([dir("a"), note("x.md")], "a")).toBeNull();
  expect(dropTargets([note("a/x.md")], "a")).toBeNull();
  expect(dropTargets([note("a/x.md"), note("y.md")], "a")?.map((item) => item.path)).toEqual(["y.md"]);
  expect(dropTargets([dir("a")], "")).toBeNull();
  expect(dropTargets([dir("a/b")], "")?.length).toBe(1);
  expect(dropTargets([dir("ab")], "a")?.length).toBe(1);
});

it("侧栏拖柄：方向键每次一档、有上下限，Home / End 到头，读屏值跟着变", () => {
  const style = document.documentElement.style;
  style.setProperty("--web-sidebar-min-inline", "14rem");
  style.setProperty("--web-sidebar-max-inline", "16rem");
  style.setProperty("--web-sidebar-inline", "15rem");
  const onChange = vi.fn();
  render(<SidebarResizer width={null} onChange={onChange} />);
  const handle = screen.getByRole("separator");
  const rem = parseFloat(getComputedStyle(document.documentElement).fontSize) || 16;
  expect(handle.getAttribute("aria-orientation")).toBe("vertical");
  expect(handle.getAttribute("aria-valuenow")).toBe(String(Math.round(15 * rem)));
  expect(handle.getAttribute("aria-valuemin")).toBe(String(Math.round(14 * rem)));
  expect(handle.getAttribute("aria-valuemax")).toBe(String(Math.round(16 * rem)));
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  expect(onChange).toHaveBeenLastCalledWith(15 + RESIZE_STEP_REM);
  fireEvent.keyDown(handle, { key: "ArrowRight" });
  fireEvent.keyDown(handle, { key: "ArrowLeft" });
  expect(onChange).toHaveBeenLastCalledWith(14);
  fireEvent.keyDown(handle, { key: "End" });
  expect(onChange).toHaveBeenLastCalledWith(16);
  fireEvent.doubleClick(handle);
  expect(onChange).toHaveBeenLastCalledWith(null);
  ["--web-sidebar-min-inline", "--web-sidebar-max-inline", "--web-sidebar-inline"].forEach((name) => style.removeProperty(name));
});
