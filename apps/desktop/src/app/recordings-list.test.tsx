// @vitest-environment happy-dom
/** 「录音」侧栏（PRD-07-012）：标题行只有导入与「⋯」；行里写时间与时长，在处理的转圈。 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";

vi.mock("../ipc/bindings", () => import("../ipc/bindings-test-double"));

import { ContextMenuHost } from "../components/ContextMenuHost";
import type { NoteTaskState } from "../features/processing/processing-labels";
import type { SearchHitDto } from "../ipc/bindings";
import { resetBindingsDouble } from "../ipc/bindings-test-double";
import { t, withI18n } from "../i18n/i18n-test-fixture";
import { useNoteSelection } from "../features/workspace/use-note-selection";
import type { NoteFolders } from "../features/workspace/use-note-folders";
import { RecordingsList, type RecordingsListProps } from "./RecordingsSpace";

const taskStates = new Map<string, NoteTaskState>();
vi.mock("../features/processing/processing-labels", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../features/processing/processing-labels")>()),
  noteTaskState: (_queue: unknown, path: string) => taskStates.get(path) ?? null,
}));

const hit = (name: string, over: Partial<SearchHitDto> = {}): SearchHitDto => ({
  path: `Recordings/${name}.md`,
  title: name,
  score: null,
  snippet: "",
  modified_ms: Date.now(),
  created: null,
  created_ms: Date.now(),
  duration_ms: 125_000,
  transcript: "ready",
  cursor: null,
  ...over,
});

const folders: NoteFolders = {
  rootDir: "Recordings",
  extraRoots: [],
  dirs: [],
  createFolder: vi.fn(),
  renameFolder: vi.fn(),
  deleteFolder: vi.fn(),
  moveTo: undefined,
  moveInto: vi.fn(),
};

function Host(props: Partial<RecordingsListProps>) {
  const items = props.items ?? [];
  const selection = useNoteSelection({ current: null, visible: items.map((item) => item.path) });
  return (
    <RecordingsList
      items={items}
      loadState={{ loading: false, failed: false, exhausted: true }}
      footer={null}
      scope={{ current: null, space: null, setWhole: () => {} }}
      filter="all"
      onFilterChange={() => {}}
      sort="created"
      onSortChange={() => {}}
      selectedPath={null}
      onSelect={() => {}}
      selection={selection}
      onVisibleRows={() => {}}
      folders={folders}
      onItemContextMenu={() => {}}
      importing={false}
      onImport={() => {}}
      onStatus={() => {}}
      {...props}
    />
  );
}

const show = (props: Partial<RecordingsListProps> = {}) =>
  render(withI18n(<ContextMenuHost><Host {...props} /></ContextMenuHost>));
const openMenu = () => fireEvent.click(screen.getByRole("button", { name: t("workspace:archive.more") }));

beforeEach(() => {
  resetBindingsDouble();
  taskStates.clear();
});
afterEach(cleanup);

describe("录音侧栏", () => {
  it("分了空间：标题下写着只列哪个空间，没分空间不出现（PRD-06-066）", () => {
    show({ items: [hit("周会")], scope: { current: "工作", space: "工作", setWhole: () => {} } });
    expect(screen.getByRole("button", { name: "工作" })).toBeTruthy();
    cleanup();
    show({ items: [hit("周会")] });
    expect(screen.queryByRole("button", { name: "工作" })).toBeNull();
  });

  it("来源与排序在「⋯」里，勾着当前那一档；新建文件夹也在这里", async () => {
    const onFilterChange = vi.fn();
    const onSortChange = vi.fn();
    show({ items: [hit("周会")], onFilterChange, onSortChange });
    openMenu();
    const current = await screen.findByRole("menuitemcheckbox", { name: t("workspace:archive.source.all") });
    expect(current.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(screen.getByRole("menuitemcheckbox", { name: t("workspace:archive.source.transcript") }));
    expect(onFilterChange).toHaveBeenCalledWith("transcript");
    openMenu();
    fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: t("transcribe:sort.duration") }));
    expect(onSortChange).toHaveBeenCalledWith("duration");
    openMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("workspace:tree.newFolder") }));
    expect(screen.getByRole("textbox")).toBeTruthy();
  });

  it("从链接导入只在应用启用时出现；没有录音时不给导出", async () => {
    show();
    openMenu();
    await screen.findByRole("menuitem", { name: t("workspace:tree.newFolder") });
    expect(screen.queryByRole("menuitem", { name: t("transcribe:fetch.entry") })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: t("transcribe:exportAll", { count: 0 }) })).toBeNull();
    cleanup();
    const onImportUrl = vi.fn();
    show({ items: [hit("周会")], onImportUrl });
    openMenu();
    fireEvent.click(await screen.findByRole("menuitem", { name: t("transcribe:fetch.entry") }));
    expect(onImportUrl).toHaveBeenCalledOnce();
  });

  it("行里写时长；排队或处理中转圈，失败与没转写过才写成字", async () => {
    taskStates.set("Recordings/在转.md", "running");
    taskStates.set("Recordings/坏了.md", "failed");
    show({ items: [hit("在转"), hit("坏了"), hit("没转", { transcript: "missing" }), hit("没声音", { transcript: "no_speech" }), hit("好了")] });
    await act(async () => {});
    const row = (name: string) => within(screen.getByText(name).closest("button") as HTMLElement);
    expect(row("好了").getByText(/2:05/)).toBeTruthy();
    expect(row("好了").queryByRole("img")).toBeNull();
    expect(row("在转").getByRole("img", { name: t("workspace:archive.status.running") })).toBeTruthy();
    expect(row("在转").queryByText(t("workspace:archive.status.running"))).toBeNull();
    expect(row("坏了").getByText(t("workspace:archive.status.failed"))).toBeTruthy();
    expect(row("没转").getByText(t("workspace:archive.status.untranscribed"))).toBeTruthy();
    // 转写过却没听到说话声的，不能说成没转写过。
    expect(row("没声音").getByText(t("workspace:archive.status.no_speech"))).toBeTruthy();
    expect(row("没声音").queryByText(t("workspace:archive.status.untranscribed"))).toBeNull();
  });

  it("一条都没有时侧栏不说话；筛没了才给一句与「清除筛选」", () => {
    const view = show();
    expect(view.container.querySelector(".luna-empty-state")).toBeNull();
    cleanup();
    const onFilterChange = vi.fn();
    show({ filter: "transcript", onFilterChange });
    fireEvent.click(screen.getByRole("button", { name: t("transcribe:clearFilter") }));
    expect(onFilterChange).toHaveBeenCalledWith("all");
  });
});
