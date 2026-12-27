// @vitest-environment happy-dom
/** 文件树里指定 / 取消空间（PRD-06-066）、往某个文件夹里导入（PRD-06-065）。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { NoteTreeDto } from "../../ipc/bindings";
import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { NoteTree } from "./NoteTree";

const MAKE = t("workspace:spaces.make");
const UNMAKE = t("workspace:spaces.unmake");
const onStatus = vi.fn();
const onImport = vi.fn();

function node(path: string, children: NoteTreeDto[] | null): NoteTreeDto {
  return {
    name: path.split("/").pop() ?? "",
    path,
    is_dir: children !== null,
    children: children ?? [],
  } as unknown as NoteTreeDto;
}

const TREE = node("", [
  node("个人", []),
  node("工作", [node("工作/项目甲", [])]),
  node("随手记.md", null),
]);

async function mount(defaultSettings = true) {
  setCommandReply("vaultSpaces", { status: "ok", data: { spaces: ["工作"], current: null } });
  setCommandReply("runnableRecipes", []);
  setCommandReply("treeViewState", { status: "ok", data: { sort: "name", expanded: ["工作"] } });
  for (const list of ["bookmarks", "conflictCopies", "graphTagExclusions", ...(defaultSettings ? ["listSettings"] : [])]) {
    setCommandReply(list, { status: "ok", data: [] });
  }
  render(
    withI18n(
      <ContextMenuHost>
        <ConfirmHost>
          <PromptHost>
            <NoteTree
              tree={TREE}
              selectedPath="工作/项目甲"
              onSelect={vi.fn()}
              onCreateNote={vi.fn()}
              onOpenTemplatePicker={vi.fn()}
              onStatus={onStatus}
              onImport={onImport}
            />
          </PromptHost>
        </ConfirmHost>
      </ContextMenuHost>,
    ),
  );
  await waitFor(() => expect(commandMock("vaultSpaces")).toHaveBeenCalled());
  await act(async () => {});
}

function openMenu(name: string) {
  fireEvent.contextMenu(screen.getByText(name));
  return Array.from(screen.getByRole("menu").querySelectorAll(".luna-context-menu__label"), (item) => item.textContent);
}

beforeEach(() => {
  resetBindingsDouble();
  onStatus.mockReset();
  onImport.mockReset();
});
afterEach(cleanup);

it("顶层文件夹给「设为空间」，已是空间的给「取消空间」；下级文件夹与笔记都没有", async () => {
  await mount();
  expect(openMenu("个人")).toContain(MAKE);
  expect(openMenu("工作")).toContain(UNMAKE);
  for (const name of ["项目甲", "随手记"]) {
    const items = openMenu(name);
    expect(items).not.toContain(MAKE);
    expect(items).not.toContain(UNMAKE);
  }
});

it("点了就指定；这个文件夹不能作空间时把原因放进状态栏", async () => {
  setCommandReply("setVaultSpace", { status: "error", error: "SPACE_TYPE_FOLDER: 个人" });
  await mount();
  openMenu("个人");
  fireEvent.click(screen.getByText(MAKE));
  expect(commandMock("setVaultSpace")).toHaveBeenCalledWith("个人", true);
  await waitFor(() => expect(onStatus).toHaveBeenCalledTimes(1));
});

it("右键文件夹能往里导入：文件、整个文件夹或网页，都带上这个文件夹；笔记没有这一项", async () => {
  await mount();
  const IMPORT = t("workspace:create.importMaterial");
  expect(openMenu("随手记")).not.toContain(IMPORT);
  for (const [entry, kind] of [
    ["workspace:folderImport.fileEntry", "files"],
    ["workspace:folderImport.entry", "folder"],
    ["workspace:folderImport.webEntry", "web"],
  ] as const) {
    openMenu("项目甲");
    fireEvent.click(screen.getByRole("menuitem", { name: IMPORT }));
    fireEvent.click(await screen.findByRole("menuitem", { name: t(entry) }));
    expect(onImport).toHaveBeenLastCalledWith("工作/项目甲", kind);
  }
});

it("严格本地开着时，右键里的「网页链接…」不能点", async () => {
  setCommandReply("computeStatus", { status: "ok", data: { location: "strict_local" } });
  await mount();
  openMenu("项目甲");
  fireEvent.click(screen.getByRole("menuitem", { name: t("workspace:create.importMaterial") }));
  const web = await screen.findByRole("menuitem", { name: t("workspace:folderImport.webEntry") });
  expect(web.hasAttribute("disabled")).toBe(true);
});

it("「⋯」里能改拖入文档时怎么办，正用着的那项打勾", async () => {
  setCommandReply("listSettings", {
    status: "ok",
    data: [{ key: "vault.dropped_documents", current_value: { kind: "str", value: "copy" } }],
  });
  await mount(false);
  fireEvent.click(screen.getByRole("button", { name: t("common:action.more") }));
  fireEvent.click(screen.getByRole("menuitem", { name: t("settings:vault.dropped_documents") }));
  const option = (key: string) => t(`settings:option.vault.dropped_documents.${key}`);
  const checked = await screen.findByRole("menuitemcheckbox", { name: option("copy") });
  expect(checked.getAttribute("aria-checked")).toBe("true");
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: option("ask") }));
  expect(commandMock("setSetting")).toHaveBeenCalledWith("vault.dropped_documents", { kind: "str", value: "ask" });
});

it("「⋯」里有「加一个空间」，一个空间都没有的库也有", async () => {
  await mount();
  fireEvent.click(screen.getByRole("button", { name: t("common:action.more") }));
  fireEvent.click(screen.getByRole("menuitem", { name: t("workspace:spaces.add") }));
  expect((await screen.findByRole("dialog")).textContent).toContain(t("workspace:spaces.addHint"));
});
