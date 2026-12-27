// @vitest-environment happy-dom
/** 从系统拖进来的文档（PRD-07-008）：先问转成资料笔记还是只存文件，能改放进哪里，能记住。 */
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import type { DropPlanDto } from "../../ipc/bindings";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { useDroppedDocuments } from "./dropped-documents";

const DOCS = ["/Users/me/报价单.docx", "/Users/me/合同.pdf"];
const MEDIA = "/Users/me/电话.m4a";
const say = (key: string, options?: Record<string, unknown>) => i18n.t(`workspace:${key}`, options);
const way = (key: "ask" | "convert" | "copy") => i18n.t(`settings:option.vault.dropped_documents.${key}`);

function planned(patch: Partial<DropPlanDto> = {}) {
  setCommandReply("dropPlan", {
    status: "ok",
    data: { documents: DOCS, rest: [], documents_dir: "工作/Documents", remembered: "ask", ...patch },
  });
}

beforeEach(() => {
  resetBindingsDouble();
  planned();
  const dir = (path: string, children: unknown[] = []) => ({ name: path.split("/").pop(), path, is_dir: true, children });
  setCommandReply("vaultTree", { status: "ok", data: { ...dir(""), children: [dir("工作", [dir("工作/客户资料")])] } });
  setCommandReply("importMaterialPaths", { status: "ok", data: 2 });
  setCommandReply("importFilesIntoFolder", {
    status: "ok",
    data: { imported: ["工作/Documents/报价单.docx", "工作/Documents/合同.pdf"], skipped: [] },
  });
});
afterEach(cleanup);

async function drop(folder: string | null = null, paths = DOCS) {
  const on = { onQueued: vi.fn(), onCopied: vi.fn(), onStatus: vi.fn() };
  const left: Promise<string[]>[] = [];
  function Harness() {
    const ask = useDroppedDocuments(on);
    return <button data-testid="drop" onClick={() => left.push(ask(paths, folder))} />;
  }
  render(
    <ConfirmHost>
      <Harness />
    </ConfirmHost>,
  );
  await act(async () => {
    fireEvent.click(screen.getByTestId("drop"));
  });
  return { ...on, rest: () => left[0] };
}

const press = async (name: string) => {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });
};

it("先问：写出是哪几份、两种做法各是什么；转成资料笔记默认进文档文件夹", async () => {
  planned({ rest: [MEDIA] });
  const { onQueued, rest } = await drop(null, [...DOCS, MEDIA]);
  const dialog = await screen.findByRole("alertdialog", { name: say("dropped.title", { count: 2 }) });
  expect(dialog.textContent).toContain("报价单.docx");
  expect(dialog.textContent).toContain("合同.pdf");
  expect(dialog.textContent).toContain(say("dropped.convertHint"));
  expect(dialog.textContent).toContain(say("dropped.copyHint"));
  expect(screen.getByRole<HTMLSelectElement>("combobox").value).toBe("工作/Documents");
  expect(commandMock("importMaterialPaths")).not.toHaveBeenCalled();

  await press(way("convert"));
  await waitFor(() => expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith(DOCS, null, []));
  expect(await rest(), "音视频交回去照旧转写").toEqual([MEDIA]);
  expect(onQueued).toHaveBeenCalledTimes(1);
  expect(commandMock("setSetting"), "没勾就不记").not.toHaveBeenCalled();
});

it("拖到文件夹上就默认放进它；只存文件原样复制，并如实说结果", async () => {
  const { onStatus, onCopied, rest } = await drop("工作/客户资料");
  await screen.findByRole("alertdialog");
  expect(screen.getByRole<HTMLSelectElement>("combobox").value).toBe("工作/客户资料");
  await press(way("copy"));
  await waitFor(() => expect(commandMock("importFilesIntoFolder")).toHaveBeenCalledWith(DOCS, "工作/客户资料"));
  expect(await rest()).toEqual([]);
  expect(onStatus).toHaveBeenCalledWith(say("tree.imported", { count: 2 }));
  expect(onCopied, "只有一份才打开它").not.toHaveBeenCalled();
  expect(commandMock("importMaterialPaths")).not.toHaveBeenCalled();
});

it("只存一份：存好就打开它；没指定文件夹时放进文档文件夹", async () => {
  planned({ documents: [DOCS[0]] });
  setCommandReply("importFilesIntoFolder", {
    status: "ok",
    data: { imported: ["工作/Documents/报价单.docx"], skipped: [] },
  });
  const { onCopied } = await drop(null, [DOCS[0]]);
  await press(way("copy"));
  await waitFor(() =>
    expect(commandMock("importFilesIntoFolder")).toHaveBeenCalledWith([DOCS[0]], "工作/Documents"),
  );
  expect(onCopied).toHaveBeenCalledWith("工作/Documents/报价单.docx");
});

it("勾了「以后都这样」就记住；记住之后不再出卡，直接照做", async () => {
  await drop();
  fireEvent.click(await screen.findByRole("checkbox", { name: say("dropped.remember") }));
  await press(way("copy"));
  await waitFor(() =>
    expect(commandMock("setSetting")).toHaveBeenCalledWith("vault.dropped_documents", { kind: "str", value: "copy" }),
  );
  cleanup();

  planned({ remembered: "convert" });
  await drop("工作/客户资料");
  expect(screen.queryByRole("alertdialog")).toBeNull();
  expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith(DOCS, "工作/客户资料", []);
});

it("取消只管这几份文档，别的文件照旧；没有文档就不问", async () => {
  planned({ rest: [MEDIA] });
  const { rest } = await drop(null, [...DOCS, MEDIA]);
  await press(i18n.t("common:action.cancel"));
  expect(await rest()).toEqual([MEDIA]);
  expect(commandMock("importMaterialPaths")).not.toHaveBeenCalled();
  expect(commandMock("importFilesIntoFolder")).not.toHaveBeenCalled();
  cleanup();

  planned({ documents: [], rest: [MEDIA] });
  const none = await drop(null, [MEDIA]);
  expect(screen.queryByRole("alertdialog")).toBeNull();
  expect(await none.rest()).toEqual([MEDIA]);
});

it("当场新建的名字不能用：带着原因再给一次，不记住这次的选择", async () => {
  setCommandReply("importMaterialPaths", { status: "error", error: "IMPORT_DESTINATION: 这个文件夹名不能用。" });
  await drop("工作/客户资料");
  fireEvent.click(await screen.findByRole("checkbox"));
  await press(say("tree.newFolder"));
  fireEvent.change(screen.getByRole("textbox"), { target: { value: ".藏" } });
  await press(way("convert"));
  await waitFor(() => expect(screen.getByRole("alertdialog").textContent).toContain("这个文件夹名不能用。"));
  expect(screen.getByRole<HTMLInputElement>("textbox").value).toBe(".藏");
  expect(screen.getByRole<HTMLInputElement>("checkbox").checked).toBe(true);
  expect(commandMock("setSetting")).not.toHaveBeenCalled();
});
