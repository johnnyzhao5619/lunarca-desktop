// @vitest-environment happy-dom
/**
 * 独立笔记窗：正看着的那篇没了就说明它不在了；已经换到别的一篇（处理完冲突副本会先打开原文）时，
 * 晚到的「旧的那篇删掉了」不能把窗口清空。
 */
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ setTitle: () => Promise.resolve() }),
}));

type EditorProps = { path: string; onOpenPath: (path: string) => void; onDeleted: (path: string) => void };
const editor = vi.hoisted(() => ({ props: null as unknown }));
vi.mock("./VaultEditor", () => ({
  VaultEditor: (props: EditorProps) => {
    editor.props = props;
    return <p>{props.path}</p>;
  },
}));

import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { NoteWindow } from "./NoteWindow";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("换到原文之后才听说副本删了：留在原文；原文也删了才清空", async () => {
  setCommandReply("noteWindowPath", { status: "ok", data: "副本.md" });
  render(withI18n(<NoteWindow />));
  await act(async () => {});
  const props = () => editor.props as EditorProps;
  act(() => {
    props().onOpenPath("原文.md");
    props().onDeleted("副本.md");
  });
  expect(screen.getByText("原文.md")).toBeTruthy();
  act(() => props().onDeleted("原文.md"));
  expect(screen.queryByText("原文.md")).toBeNull();
});
