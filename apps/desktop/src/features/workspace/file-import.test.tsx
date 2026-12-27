// @vitest-environment happy-dom
/** 「新建 ▸ 导入」（PRD-06-065）：选好文件先出卡，写明放进哪里、能改、能当场新建；确认了才入队。 */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import type { MaterialPlanDto } from "../../ipc/bindings";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { useFileImport } from "./file-import";

const DOC = "/Users/me/报价单.docx";
const say = (key: string, options?: Record<string, unknown>) => i18n.t(`workspace:folderImport.${key}`, options);

function picked(patch: Partial<MaterialPlanDto> = {}) {
  const plan: MaterialPlanDto = {
    documents: [DOC],
    media: [],
    documents_dir: "工作/Documents",
    media_dir: "工作/Transcripts",
    ...patch,
  };
  setCommandReply("pickMaterialFiles", { status: "ok", data: [...plan.documents, ...plan.media] });
  setCommandReply("materialImportPlan", { status: "ok", data: plan });
}

const dir = (path: string, children: unknown[] = []) => ({
  name: path.split("/").pop(),
  path,
  is_dir: true,
  children,
});

beforeEach(() => {
  resetBindingsDouble();
  picked();
  setCommandReply("vaultTree", {
    status: "ok",
    data: { ...dir(""), children: [dir("工作", [dir("工作/客户资料")])] },
  });
  setCommandReply("taskEstimate", null);
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("importMaterialPaths", { status: "ok", data: 1 });
});
afterEach(cleanup);

async function open(into?: string) {
  const onError = vi.fn();
  const queued: Promise<number>[] = [];
  function Harness() {
    const files = useFileImport(onError);
    return <button data-testid="go" onClick={() => queued.push(files.start(into))} />;
  }
  render(
    <ConfirmHost>
      <Harness />
    </ConfirmHost>,
  );
  await act(async () => {
    fireEvent.click(screen.getByTestId("go"));
  });
  return { onError, queued: () => queued[0] };
}

const press = async (name: string) => {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });
};
const choices = () => screen.getByRole<HTMLSelectElement>("combobox", { name: say("into") });

it("一份文件：写出文件名和默认放进哪里，确认之前什么都不导入", async () => {
  const { queued } = await open();
  const dialog = await screen.findByRole("alertdialog", { name: say("files", { count: 1 }) });
  expect(dialog.textContent).toContain("报价单.docx");
  expect(choices().value).toBe("工作/Documents");
  expect(commandMock("importMaterialPaths")).not.toHaveBeenCalled();
  await press(say("start"));
  await waitFor(() => expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith([DOC], null, []));
  expect(await queued()).toBe(1);
  expect(commandMock("taskEstimate"), "没有音视频就不预估转写").not.toHaveBeenCalled();
});

it("文档和音视频一起选：默认各归各位，写明各自进哪；选了文件夹就都放进那里", async () => {
  const media = ["/Users/me/电话.m4a"];
  picked({ documents: [DOC, "/Users/me/合同.pdf"], media });
  await open();
  const dialog = await screen.findByRole("alertdialog", { name: say("files", { count: 3 }) });
  expect(dialog.textContent).toContain(say("documentsInto", { count: 2, dir: "工作/Documents" }));
  expect(dialog.textContent).toContain(say("mediaInto", { count: 1, dir: "工作/Transcripts" }));
  expect(choices().selectedOptions[0].textContent).toBe(say("split"));

  fireEvent.change(choices(), { target: { value: "工作/客户资料" } });
  expect(dialog.textContent, "改了落点就不再说各进各的").not.toContain("工作/Transcripts");
  await press(say("start"));
  await waitFor(() =>
    expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith(
      [DOC, "/Users/me/合同.pdf", ...media],
      "工作/客户资料",
      [],
    ),
  );
  expect(commandMock("taskEstimate")).toHaveBeenCalledWith({ kind: "import_media", paths: media });
});

it("从某个文件夹进来：默认就选着它", async () => {
  await open("工作/客户资料");
  await screen.findByRole("alertdialog");
  expect(choices().value).toBe("工作/客户资料");
  await press(say("start"));
  await waitFor(() => expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith([DOC], "工作/客户资料", []));
});

it("当场新建：建在选中的文件夹里；关掉那一行就不建", async () => {
  await open("工作/客户资料");
  await screen.findByRole("alertdialog");
  await press(i18n.t("workspace:tree.newFolder"));
  fireEvent.change(screen.getByRole("textbox", { name: say("newName") }), { target: { value: " 合同 " } });
  await press(say("noNew"));
  expect(screen.queryByRole("textbox")).toBeNull();
  await press(i18n.t("workspace:tree.newFolder"));
  expect(screen.getByRole<HTMLInputElement>("textbox", { name: say("newName") }).value).toBe("");
  fireEvent.change(screen.getByRole("textbox", { name: say("newName") }), { target: { value: " 合同 " } });
  await press(say("start"));
  await waitFor(() =>
    expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith([DOC], "工作/客户资料/合同", []),
  );
});

it("名字不能用：带着原因把卡再给一次，填过的还在；别的失败交给调用方", async () => {
  const replies = [
    { status: "error", error: "IMPORT_DESTINATION: 这个文件夹名不能用。" },
    { status: "error", error: "MODEL_MISSING: 没有转写模型" },
  ];
  setCommandReply("importMaterialPaths", () => replies.shift());
  const { onError, queued } = await open("工作/客户资料");
  await press(i18n.t("workspace:tree.newFolder"));
  fireEvent.change(screen.getByRole("textbox", { name: say("newName") }), { target: { value: "a:b" } });
  await press(say("start"));
  const dialog = await screen.findByRole("alertdialog");
  expect(dialog.textContent).toContain("这个文件夹名不能用。");
  expect(within(dialog).getByRole<HTMLInputElement>("textbox").value).toBe("a:b");
  expect(choices().value).toBe("工作/客户资料");
  expect(onError).not.toHaveBeenCalled();

  await press(say("start"));
  expect(await queued()).toBe(0);
  expect(onError).toHaveBeenCalledWith("MODEL_MISSING: 没有转写模型");
});

it("两个以上音视频：语言与译文在同一张卡里选，不另出一张", async () => {
  const media = ["/Users/me/a.m4a", "/Users/me/b.mp4"];
  const files = media.map((path) => ({ path, lang: "auto", translate_to: null, asr_model: null }));
  picked({ documents: [], media });
  setCommandReply("mediaImportOptions", { files, asr_models: [] });
  await open();
  const dialog = await screen.findByRole("alertdialog", { name: say("files", { count: 2 }) });
  expect(dialog.textContent).toContain(say("media", { count: 2 }));
  expect(
    within(dialog).getByRole("combobox", { name: i18n.t("transcribe:importOptions.langOf", { name: "a.m4a" }) }),
  ).toBeTruthy();
  await press(say("start"));
  await waitFor(() => expect(commandMock("importMaterialPaths")).toHaveBeenCalledWith(media, null, files));
  expect(screen.queryByRole("alertdialog")).toBeNull();
});

it("没选文件，或在卡上取消：什么都不导入", async () => {
  setCommandReply("pickMaterialFiles", { status: "ok", data: [] });
  const none = await open();
  expect(await none.queued()).toBe(0);
  expect(commandMock("materialImportPlan")).not.toHaveBeenCalled();
  cleanup();

  picked();
  const { queued } = await open();
  await press(i18n.t("common:action.cancel"));
  expect(await queued()).toBe(0);
  expect(commandMock("importMaterialPaths")).not.toHaveBeenCalled();
});
