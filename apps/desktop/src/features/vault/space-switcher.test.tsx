// @vitest-environment happy-dom
/** 状态栏的当前空间（PRD-06-066）：没分空间的库什么都不多出来；切换只派发命令，名单跟着库走。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { SpaceSwitcher } from "./SpaceSwitcher";

const NONE = t("workspace:spaces.none");
const onError = vi.fn();

function spaces(list: string[], current: string | null) {
  setCommandReply("vaultSpaces", { status: "ok", data: { spaces: list, current } });
}

function mount() {
  return render(withI18n(<ContextMenuHost><PromptHost><SpaceSwitcher onError={onError} /></PromptHost></ContextMenuHost>));
}

beforeEach(() => {
  resetBindingsDouble();
  onError.mockReset();
});
afterEach(cleanup);

it("一个空间都没指定时什么都不渲染；指定之后才出现", async () => {
  spaces([], null);
  mount();
  await waitFor(() => expect(commandMock("vaultSpaces")).toHaveBeenCalled());
  await act(async () => {});
  expect(screen.queryByRole("button")).toBeNull();

  spaces(["工作"], null);
  act(() => emitEvent("vaultChanged", { rel_path: ".luna/spaces.json", deleted: false }));
  expect((await screen.findByRole("button", {}, { timeout: 2000 })).textContent).toBe(NONE);
});

it("菜单列出各空间与「不分空间」，当前的打勾；选了就切，回来的结果当场显示", async () => {
  spaces(["个人", "工作"], "工作");
  setCommandReply("setCurrentSpace", (space: unknown) => ({
    status: "ok",
    data: { spaces: ["个人", "工作"], current: space },
  }));
  mount();
  fireEvent.click(await screen.findByRole("button", { name: "工作" }));
  const items = screen.getAllByRole("menuitemcheckbox");
  expect(items.map((item) => [item.textContent, item.getAttribute("aria-checked")])).toEqual([
    ["个人", "false"],
    ["工作", "true"],
    [NONE, "false"],
  ]);
  expect(screen.getByRole("menu").textContent).toContain(t("workspace:spaces.heading"));

  fireEvent.click(items[2]);
  expect(await screen.findByRole("button", { name: NONE })).toBeTruthy();
  expect(commandMock("setCurrentSpace")).toHaveBeenCalledWith(null);
});

it("切不过去时说原因，当前空间不变", async () => {
  spaces(["个人", "工作"], "工作");
  setCommandReply("setCurrentSpace", { status: "error", error: "VAULT_NOT_FOUND: 个人" });
  mount();
  fireEvent.click(await screen.findByRole("button", { name: "工作" }));
  fireEvent.click(screen.getByRole("menuitemcheckbox", { name: "个人" }));
  await waitFor(() => expect(onError).toHaveBeenCalledTimes(1));
  expect(screen.getByRole("button", { name: "工作" })).toBeTruthy();
});

it("换了库就重取", async () => {
  spaces(["工作"], "工作");
  mount();
  await screen.findByRole("button", { name: "工作" });
  spaces([], null);
  act(() => emitEvent("vaultSwitched", {}));
  await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
});

it("菜单末尾「加一个空间」：问名字，名字不能用就带着原因再问一次", async () => {
  spaces(["工作"], "工作");
  setCommandReply("addSpaces", { status: "error", error: "SPACE_TYPE_FOLDER: 换一个" });
  mount();
  fireEvent.click(await screen.findByRole("button", { name: "工作" }));
  fireEvent.click(screen.getByRole("menuitem", { name: t("workspace:spaces.add") }));
  const answer = async (name: string) => {
    fireEvent.change(await screen.findByRole("textbox"), { target: { value: name } });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: t("workspace:spaces.addConfirm") }));
    });
  };
  expect(screen.getByRole("dialog").textContent).toContain(t("workspace:spaces.addHint"));
  await answer("Notes");
  expect(commandMock("addSpaces")).toHaveBeenLastCalledWith(["Notes"], false);
  expect(screen.getByRole("dialog").textContent).toContain("换一个");
  expect(screen.getByRole<HTMLInputElement>("textbox").value).toBe("Notes");

  setCommandReply("addSpaces", { status: "ok", data: { spaces: ["工作", "学习"], current: "工作", ask_purpose: false } });
  await answer("学习");
  expect(commandMock("addSpaces")).toHaveBeenLastCalledWith(["学习"], false);
  expect(screen.queryByRole("dialog")).toBeNull();
});
