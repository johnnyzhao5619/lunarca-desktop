// @vitest-environment happy-dom
/** 大标题就地改名（PRD-21-022）：点一下就是输入框，回车或点别处生效，Esc 放弃；不行时输入框留着、原因写在下面。 */

import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import { FILE, mountNoteEditor } from "../../app/mount-note-editor";
import type { ReportProgress } from "../../lib/progress";

afterEach(cleanup);

const title = () => screen.findByRole("button", { name: "甲" });
const field = () => screen.getByRole<HTMLInputElement>("textbox", { name: i18n.t("web:note.rename.label") });
const queryField = () => screen.queryByRole("textbox", { name: i18n.t("web:note.rename.label") });

async function edit(name: string) {
  fireEvent.click(await title());
  const input = field();
  fireEvent.change(input, { target: { value: name } });
  return input;
}

it("点大标题：名字全选好，回车就改，改成了输入框收起", async () => {
  const onRenameTo = vi.fn(async () => null);
  mountNoteEditor("正文", { props: { onRenameTo } });
  fireEvent.click(await title());
  const input = field();
  expect(document.activeElement).toBe(input);
  expect([input.value, input.selectionStart, input.selectionEnd]).toEqual(["甲", 0, 1]);
  fireEvent.change(input, { target: { value: " 采访提纲 " } });
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(queryField()).toBeNull());
  expect(onRenameTo).toHaveBeenCalledExactlyOnceWith(FILE, "采访提纲", expect.any(Function));
});

it("点别处也生效；名字没变就不动它", async () => {
  const { props } = mountNoteEditor("正文");
  fireEvent.click(await title());
  fireEvent.blur(field());
  expect(queryField()).toBeNull();
  expect(props.onRenameTo).not.toHaveBeenCalled();
  fireEvent.blur(await edit("乙"));
  await waitFor(() => expect(props.onRenameTo).toHaveBeenCalledOnce());
});

it("Esc 放弃：不改，焦点回到大标题", async () => {
  const { props } = mountNoteEditor("正文");
  fireEvent.keyDown(await edit("乙"), { key: "Escape" });
  expect(queryField()).toBeNull();
  expect(document.activeElement).toBe(await title());
  expect(props.onRenameTo).not.toHaveBeenCalled();
});

it("输入法上屏的回车不算提交，也不吃掉它", async () => {
  const { props } = mountNoteEditor("正文");
  const input = await edit("cai fang");
  expect(fireEvent.keyDown(input, { key: "Enter", isComposing: true })).toBe(true);
  expect(props.onRenameTo).not.toHaveBeenCalled();
  expect(queryField()).toBe(input);
});

it("改不了：输入框留着、原因写在下面，改对了再回车", async () => {
  const onRenameTo = vi.fn<() => Promise<string | null>>().mockResolvedValueOnce("已经有同名的文件了").mockResolvedValueOnce(null);
  mountNoteEditor("正文", { props: { onRenameTo } });
  const input = await edit("欢迎");
  fireEvent.keyDown(input, { key: "Enter" });
  expect((await screen.findByRole("alert")).textContent).toBe("已经有同名的文件了");
  expect([field().value, input.getAttribute("aria-invalid")]).toEqual(["欢迎", "true"]);
  fireEvent.change(input, { target: { value: "计划" } });
  expect(screen.queryByRole("alert")).toBeNull();
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(queryField()).toBeNull());
});

it("改链接要一会儿：进度写在保存状态那里，只提交一次；还在找链接时 Esc 能停下", async () => {
  let report: ReportProgress = () => {};
  let finish: (problem: string | null) => void = () => {};
  const onCancel = vi.fn();
  const onRenameTo = vi.fn((_file: unknown, _name: string, progress: ReportProgress) => {
    report = progress;
    return new Promise<string | null>((resolve) => (finish = resolve));
  });
  mountNoteEditor("正文", { props: { onRenameTo } });
  const input = await edit("乙");
  fireEvent.keyDown(input, { key: "Enter" });
  fireEvent.keyDown(input, { key: "Enter" });
  fireEvent.blur(input);
  expect(onRenameTo).toHaveBeenCalledOnce();
  const status = screen.getByTestId("save-status");
  expect([status.dataset.status, input.readOnly]).toEqual(["saving", true]);
  act(() => report({ label: "正在查找 1 / 9", done: 1, total: 9, onCancel }));
  expect(status.textContent).toBe("正在查找 1 / 9");
  fireEvent.keyDown(input, { key: "Escape" });
  expect(onCancel).toHaveBeenCalledOnce();
  act(() => report({ label: "正在更新链接 3 / 12", done: 3, total: 12 }));
  expect(status.textContent).toBe("正在更新链接 3 / 12");
  await act(async () => finish(null));
  expect(queryField()).toBeNull();
  expect(status.textContent).toBe(i18n.t("web:note.status.saved"));
});

it("改到一半换了别的笔记：没改成的原因写到页面提示里", async () => {
  let finish: (problem: string | null) => void = () => {};
  const view = mountNoteEditor("正文", { props: { onRenameTo: () => new Promise((resolve) => (finish = resolve)) } });
  fireEvent.keyDown(await edit("欢迎"), { key: "Enter" });
  view.rerender({ file: { ...FILE, file_id: "f2", path: "丙.md", name: "丙.md" } });
  await act(async () => finish("已经有同名的文件了"));
  expect(view.props.onNotice).toHaveBeenCalledExactlyOnceWith("已经有同名的文件了");
  expect(queryField()).toBeNull();
});

const menuRename = async () => {
  await screen.findByRole("toolbar").catch(() => null);
  fireEvent.click(screen.getByRole("button", { name: i18n.t("web:note.actions.menu") }));
  fireEvent.click(await screen.findByRole("menuitem", { name: i18n.t("web:note.actions.rename") }));
};

it("「⋯」里的改名也在大标题上改；正文以一级标题开头的没有大标题，仍用弹窗", async () => {
  const plain = mountNoteEditor("正文");
  await title();
  await menuRename();
  expect(document.activeElement).toBe(field());
  expect(plain.props.onRename).not.toHaveBeenCalled();
  cleanup();
  const headed = mountNoteEditor("# 标题\n\n正文");
  await menuRename();
  expect(queryField()).toBeNull();
  expect(headed.props.onRename).toHaveBeenCalledExactlyOnceWith(FILE);
});

it("阅读模式与只读时，大标题只是标题", async () => {
  for (const props of [{ mode: "reading" as const }, { readOnly: "sync_read_only" }]) {
    mountNoteEditor("正文", { props });
    const heading = await screen.findByRole("heading", { level: 1, name: "甲" });
    expect(heading.querySelector("button")).toBeNull();
    cleanup();
  }
});
