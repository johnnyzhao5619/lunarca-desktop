// @vitest-environment happy-dom
/** 系统拖放的分流（PRD-07-008）：文档先问，问完剩下的才照落点处理。 */
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const webview = vi.hoisted(() => ({ drop: null as null | ((event: unknown) => Promise<void>) }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    size: () => Promise.resolve({ height: 800 }),
    onDragDropEvent: (handler: (event: unknown) => Promise<void>) => {
      webview.drop = handler;
      return Promise.resolve(() => {});
    },
  }),
}));
vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { TREE_FILE_DROP_EVENT, type TreeFileDrop } from "../../lib/tree-file-drop";
import { useMediaDrop } from "./use-media-drop";

const DOC = "/Users/me/合同.pdf";
const MEDIA = "/Users/me/电话.m4a";
const askDocuments = vi.fn<(paths: string[], folder: string | null) => Promise<string[]>>();
const original = document.elementFromPoint;

function Harness() {
  useMediaDrop(vi.fn(), vi.fn(), askDocuments);
  return (
    <section className="luna-note-tree" data-drop-id="">
      <button data-dir="true" data-drop-id="项目" data-testid="folder" />
      <main data-testid="blank" />
    </section>
  );
}

async function dropAt(testId: string | null, paths: string[]) {
  const { container } = render(
    <ConfirmHost>
      <Harness />
    </ConfirmHost>,
  );
  const received: TreeFileDrop[] = [];
  container
    .querySelector(".luna-note-tree")!
    .addEventListener(TREE_FILE_DROP_EVENT, (event) => received.push((event as CustomEvent<TreeFileDrop>).detail));
  document.elementFromPoint = () => (testId ? container.querySelector(`[data-testid="${testId}"]`) : document.body);
  await act(async () => {
    await webview.drop?.({ payload: { type: "drop", paths, position: { x: 1, y: 1 } } });
  });
  return received;
}

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("taskEstimate", null);
  setCommandReply("importMediaPaths", { status: "ok", data: 1 });
  askDocuments.mockReset();
});
afterEach(() => {
  cleanup();
  document.elementFromPoint = original;
});

it("拖到文件夹上：先带着这个文件夹问文档，问完剩下的才交给文件树", async () => {
  askDocuments.mockResolvedValue([MEDIA]);
  expect(await dropAt("folder", [DOC, MEDIA])).toEqual([{ paths: [MEDIA], folder: "项目" }]);
  expect(askDocuments).toHaveBeenCalledWith([DOC, MEDIA], "项目");
  expect(commandMock("importMediaPaths")).not.toHaveBeenCalled();
});

it("拖到文件树空白处或窗口别处：不指定文件夹；都是文档就到此为止，音视频照旧转写", async () => {
  askDocuments.mockResolvedValue([]);
  expect(await dropAt("blank", [DOC])).toEqual([]);
  expect(askDocuments).toHaveBeenLastCalledWith([DOC], null);
  cleanup();

  await dropAt(null, [DOC]);
  expect(askDocuments).toHaveBeenLastCalledWith([DOC], null);
  expect(commandMock("importMediaPaths")).not.toHaveBeenCalled();
  cleanup();

  askDocuments.mockResolvedValue([MEDIA]);
  await dropAt(null, [DOC, MEDIA]);
  expect(commandMock("importMediaPaths")).toHaveBeenCalledWith([MEDIA], []);
});
