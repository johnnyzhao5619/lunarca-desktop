// @vitest-environment happy-dom
/** 编辑器「⋯」里对这一篇做的五件事（PRD-06-014）：移动、书签、在提词器中打开、就这篇提问、删除。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { buildMenu, type ContextMenuItem } from "../../lib/context-menu";
import { useNoteMoreEntries, type NoteMoreOptions } from "./note-more-entries";

const ok = (data: unknown) => ({ status: "ok", data });
const flush = () => act(async () => {});
const NOTE = "项目/周报.md";
const RECEIPT = { links: 0, notes: 0, undo: [] };

/** 把条目摊成按钮：子菜单连同里面的选项一起摆出来，禁用态照搬。 */
function Host(options: NoteMoreOptions) {
  const { file, open, remove } = useNoteMoreEntries(options);
  const items: ContextMenuItem[] = buildMenu([...file, ...open, ...remove]);
  const flat = items.flatMap((item) => (item.kind === "submenu" ? item.items : [item]));
  return flat.map((item) =>
    item.kind === "action" ? (
      <button key={item.id} type="button" disabled={item.disabled} onClick={item.onSelect}>
        {item.label.trim()}
      </button>
    ) : null,
  );
}

async function mount(options: Partial<NoteMoreOptions> = {}) {
  const props = { path: NOTE, movable: true, onStatus: vi.fn(), onMoved: vi.fn(), onDeleted: vi.fn(), ...options };
  render(withI18n(<Host {...props} />));
  await flush();
  return props;
}

function teleprompter(enabled: boolean) {
  setCommandReply("appsList", [
    { id: "teleprompter", enabled, space: "teleprompter", note_types: [], permissions: [], contributions: [] },
  ]);
  act(() => emitEvent("settingsChanged", { key: "apps.enabled" }));
}

const click = async (name: string) => {
  fireEvent.click(screen.getByRole("button", { name }));
  await flush();
};

beforeEach(() => {
  setCommandReply("vaultListDirs", ok(["归档", "归档/去年", "项目"]));
  setCommandReply("bookmarks", ok([]));
  setCommandReply("appsList", []);
});
afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("移动：列出库里真实的文件夹，此刻所在的那个置灰；搬完把新旧路径交给宿主", async () => {
  setCommandReply("vaultMoveInto", ok({ moved: [{ from: NOTE, to: "归档/去年/周报.md" }], failed: [], receipt: RECEIPT }));
  const { onMoved, onStatus } = await mount();
  expect((screen.getByRole("button", { name: "项目" }) as HTMLButtonElement).disabled).toBe(true);
  await click("去年");
  expect(commandMock("vaultMoveInto")).toHaveBeenCalledWith([NOTE], "归档/去年");
  expect(onMoved).toHaveBeenCalledWith("归档/去年/周报.md", NOTE);
  expect(onStatus).not.toHaveBeenCalled();
});

it("移动没成：说出原因，不告诉宿主搬过了", async () => {
  setCommandReply("vaultMoveInto", ok({ moved: [], failed: [{ path: NOTE, error: "目标里已有同名文件" }], receipt: RECEIPT }));
  const { onMoved, onStatus } = await mount();
  await click("归档");
  expect(onStatus).toHaveBeenCalledWith(expect.stringContaining("目标里已有同名文件"));
  expect(onMoved).not.toHaveBeenCalled();
});

it("跟着项目改名的那几篇不给移动", async () => {
  await mount({ movable: false });
  expect(screen.queryByRole("button", { name: "归档" })).toBeNull();
  expect(screen.getByRole("button", { name: "添加书签" })).toBeTruthy();
});

it("书签：按此刻的状态给加入或移除", async () => {
  setCommandReply("setBookmark", ok([{ path: NOTE, is_dir: false }]));
  await mount();
  await click("添加书签");
  expect(commandMock("setBookmark")).toHaveBeenCalledWith(NOTE, true);
  await click("移除书签");
  expect(commandMock("setBookmark")).toHaveBeenLastCalledWith(NOTE, false);
});

it("在提词器中打开：应用开着才有", async () => {
  await mount();
  expect(screen.queryByRole("button", { name: "在提词器中打开" })).toBeNull();
  teleprompter(true);
  await flush();
  setCommandReply("teleprompterOpen", { status: "error", error: "打不开" });
  await click("在提词器中打开");
  expect(commandMock("teleprompterOpen")).toHaveBeenCalledWith(NOTE, false);
});

it("就这篇提问：交给快捷对话", async () => {
  await mount();
  await click("就这篇提问");
  expect(commandMock("chatAskAboutNote")).toHaveBeenCalledWith(NOTE);
});

it("删除：宿主接得住才有；删掉了才告诉宿主", async () => {
  setCommandReply("vaultDelete", ok({ deleted: [NOTE], failed: [], undo: { trash_ids: [] } }));
  const { onDeleted } = await mount();
  await click("删除");
  expect(commandMock("vaultDelete")).toHaveBeenCalledWith([NOTE]);
  expect(onDeleted).toHaveBeenCalledTimes(1);
  cleanup();
  await mount({ onDeleted: undefined });
  expect(screen.queryByRole("button", { name: "删除" })).toBeNull();
});

it("还没落盘的草稿什么都不给，也不去列文件夹", async () => {
  await mount({ path: null });
  expect(screen.queryAllByRole("button")).toEqual([]);
  expect(commandMock("vaultListDirs")).not.toHaveBeenCalled();
});
