// @vitest-environment happy-dom
/** 「新建 ▸ 导入 ▸ 文件夹…」（PRD-06-065）：先给清单，确认了才导入；不能导入时说明原因、可以换一个。 */
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import type { FolderScanDto } from "../../ipc/bindings";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { useFolderImport } from "./folder-import";

const PATH = "/Users/me/客户合同";
const say = (key: string, options?: Record<string, unknown>) => i18n.t(`workspace:folderImport.${key}`, options);

function scan(patch: Partial<FolderScanDto> = {}): FolderScanDto {
  return { name: "客户合同", folder: "工作/Documents/客户合同", documents: 12, media: [], skipped: [], ...patch };
}

const dir = (path: string, children: unknown[] = []) => ({
  name: path.split("/").pop(),
  path,
  is_dir: true,
  children,
});

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("pickFolder", { status: "ok", data: PATH });
  setCommandReply("scanImportFolder", { status: "ok", data: scan() });
  setCommandReply("vaultTree", {
    status: "ok",
    data: { ...dir(""), children: [dir("工作", [dir("工作/Documents")]), dir("Notes", [dir("Notes/合同")])] },
  });
  setCommandReply("taskEstimate", null);
  setCommandReply("importFolder", { status: "ok", data: { id: 1 } });
});
afterEach(cleanup);

function Harness({ onQueued, into }: { onQueued: () => void; into?: string }) {
  const start = useFolderImport(onQueued);
  return <button data-testid="go" onClick={() => void start(into)} />;
}

async function open(into?: string) {
  const onQueued = vi.fn();
  render(
    <ConfirmHost>
      <Harness onQueued={onQueued} into={into} />
    </ConfirmHost>,
  );
  await act(async () => {
    fireEvent.click(screen.getByTestId("go"));
  });
  return onQueued;
}

const press = async (name: string) => {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });
};

it("先给清单：几份、放进哪里、哪些跳过和原因；确认之前什么都不导入", async () => {
  setCommandReply("scanImportFolder", {
    status: "ok",
    data: scan({
      media: ["/Users/me/客户合同/电话.m4a"],
      skipped: [
        { reason: "DOC_UNSUPPORTED: 不支持这种文件。", files: ["图/a.png", "图/b.png"] },
        { reason: "FOLDER_LINK: 这是一个链接，没有跟过去。", files: ["旧版"] },
      ],
    }),
  });
  await open();

  expect(commandMock("scanImportFolder")).toHaveBeenCalledWith(PATH, null);
  const dialog = await screen.findByRole("alertdialog", { name: say("title", { name: "客户合同" }) });
  expect(dialog.textContent).toContain(say("documents", { count: 12 }));
  expect(dialog.textContent).toContain(say("media", { count: 1 }));
  expect(dialog.textContent).toContain(say("skipped", { count: 3 }));
  expect(within(dialog).getByText(say("reason", { count: 2, reason: "不支持这种文件。" }))).toBeTruthy();
  expect(dialog.textContent).toContain("图/a.png");
  expect(dialog.textContent, "机器码不给用户看").not.toContain("DOC_UNSUPPORTED");
  expect(commandMock("importFolder")).not.toHaveBeenCalled();
});

it("默认放进盘点说的那个文件夹；不改就让 Rust 定落点", async () => {
  const onQueued = await open();
  const into = await screen.findByRole<HTMLSelectElement>("combobox", { name: say("into") });
  expect([...into.options].map((option) => option.textContent)).toEqual([
    "工作/Documents",
    "Notes",
    "Notes/合同",
    "工作",
  ]);
  await press(say("start"));
  await waitFor(() => expect(commandMock("importFolder")).toHaveBeenCalledWith(PATH, null, []));
  expect(commandMock("taskEstimate"), "只有文档时不预估转写").not.toHaveBeenCalled();
  expect(onQueued).toHaveBeenCalledTimes(1);
});

it("改了落点：导入放进选的那个文件夹", async () => {
  await open();
  const into = await screen.findByRole("combobox", { name: say("into") });
  await waitFor(() => expect(within(into).getByRole("option", { name: "Notes/合同" })).toBeTruthy());
  fireEvent.change(into, { target: { value: "Notes/合同" } });
  await press(say("start"));
  await waitFor(() => expect(commandMock("importFolder")).toHaveBeenCalledWith(PATH, "Notes/合同", []));
});

it("有音视频：转写设置在同一张卡里选，确认后问额度够不够，选好的原样交给 Rust", async () => {
  const media = ["/Users/me/客户合同/a.m4a", "/Users/me/客户合同/b.mp4"];
  const options = media.map((path) => ({ path, lang: "auto", translate_to: null, asr_model: null }));
  setCommandReply("scanImportFolder", { status: "ok", data: scan({ media }) });
  setCommandReply("mediaImportOptions", { files: options, asr_models: [] });
  setCommandReply("listSettings", { status: "ok", data: [] });
  await open();
  const dialog = await screen.findByRole("alertdialog", { name: say("title", { name: "客户合同" }) });
  expect(
    within(dialog).getByRole("combobox", { name: i18n.t("transcribe:importOptions.langOf", { name: "b.mp4" }) }),
  ).toBeTruthy();
  await press(say("start"));
  await waitFor(() => expect(commandMock("importFolder")).toHaveBeenCalledWith(PATH, null, options));
  expect(commandMock("taskEstimate")).toHaveBeenCalledWith({ kind: "import_media", paths: media });
});

it("从某个文件夹进来：默认就选着它；也能在它里面当场新建", async () => {
  await open("Notes/合同");
  const into = await screen.findByRole<HTMLSelectElement>("combobox", { name: say("into") });
  expect(into.value).toBe("Notes/合同");
  await press(i18n.t("workspace:tree.newFolder"));
  fireEvent.change(screen.getByRole("textbox", { name: say("newName") }), { target: { value: "2026" } });
  await press(say("start"));
  await waitFor(() => expect(commandMock("importFolder")).toHaveBeenCalledWith(PATH, "Notes/合同/2026", []));
});

it("没选文件夹，或在清单上取消：什么都不导入", async () => {
  setCommandReply("pickFolder", { status: "ok", data: null });
  await open();
  expect(commandMock("scanImportFolder")).not.toHaveBeenCalled();
  cleanup();

  setCommandReply("pickFolder", { status: "ok", data: PATH });
  const onQueued = await open();
  await press(i18n.t("common:action.cancel"));
  expect(commandMock("importFolder")).not.toHaveBeenCalled();
  expect(onQueued).not.toHaveBeenCalled();
});

it("这个文件夹不能导入：说明原因，可以换一个", async () => {
  const replies = [
    { status: "error", error: "FOLDER_IN_LIBRARY: 这个文件夹就在当前笔记库里，不用导入。" },
    { status: "ok", data: scan() },
  ];
  setCommandReply("scanImportFolder", () => replies.shift());
  await open();
  const dialog = await screen.findByRole("alertdialog", { name: say("blocked") });
  expect(dialog.textContent).toContain("这个文件夹就在当前笔记库里，不用导入。");
  expect(dialog.textContent).not.toContain("FOLDER_IN_LIBRARY");
  await press(say("another"));
  expect(commandMock("pickFolder")).toHaveBeenCalledTimes(2);
  await screen.findByRole("alertdialog", { name: say("title", { name: "客户合同" }) });
});

it("里面没有一份可以导入：照样列出跳过的原因，但不给「开始导入」", async () => {
  setCommandReply("scanImportFolder", {
    status: "ok",
    data: scan({ documents: 0, skipped: [{ reason: "DOC_LEGACY_PPT: 请另存为 .pptx 后再导入。", files: ["旧.ppt"] }] }),
  });
  await open();
  const dialog = await screen.findByRole("alertdialog", { name: say("nothing") });
  expect(dialog.textContent).toContain("请另存为 .pptx 后再导入。");
  expect(within(dialog).queryByRole("button", { name: say("start") })).toBeNull();
  expect(within(dialog).queryByRole("combobox")).toBeNull();
});

it("确认之后才出的错（落点刚被删掉）同样说明原因，不算已经开始", async () => {
  setCommandReply("importFolder", { status: "error", error: "IMPORT_DESTINATION_MISSING: 笔记库里没有这个文件夹。" });
  const onQueued = await open();
  await press(say("start"));
  const dialog = await screen.findByRole("alertdialog", { name: say("blocked") });
  expect(dialog.textContent).toContain("笔记库里没有这个文件夹。");
  expect(onQueued).not.toHaveBeenCalled();
});
