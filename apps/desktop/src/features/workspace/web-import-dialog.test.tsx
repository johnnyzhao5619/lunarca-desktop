// @vitest-environment happy-dom
/** 「导入 ▸ 网页链接…」（PRD-06-065）：贴链接、看清放进哪里；视频链接与关着的开关都给下一步。 */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { WebImportDialog } from "./WebImportDialog";

const PAGE = "https://example.com/article";
const VIDEO = "https://youtu.be/abc";
const ok = (data: unknown) => ({ status: "ok", data });
const handlers = { onClose: vi.fn(), onQueued: vi.fn(), onVideo: vi.fn() };

const app = (id: string, enabled: boolean) => ({
  id,
  enabled,
  space: null,
  note_types: [],
  permissions: [],
  contributions: [],
});

beforeEach(() => {
  resetBindingsDouble();
  Object.values(handlers).forEach((handler) => handler.mockReset());
  setCommandReply("appsList", [app("link_import", true)]);
  setCommandReply("materialImportPlan", ok({ documents: [], media: [], documents_dir: "工作/Documents", media_dir: "工作/Transcripts" }));
  setCommandReply("vaultTree", ok({ name: "", path: "", is_dir: true, children: [{ name: "合同", path: "合同", is_dir: true, children: [] }] }));
  setCommandReply("importWebPage", ok(null));
});
afterEach(cleanup);

async function open(into?: string) {
  render(withI18n(<WebImportDialog into={into} {...handlers} />));
  await act(async () => {});
}

async function submit(url: string) {
  fireEvent.change(screen.getByLabelText(t("workspace:creator.addSources.webLabel")), { target: { value: url } });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: t("workspace:create.importMaterial") }));
  });
}

const place = () => screen.getByRole("combobox", { name: t("workspace:folderImport.into") }) as HTMLSelectElement;

it("默认放进资料文件夹；没贴链接不能点，导入了就关上", async () => {
  await open();
  expect(place().value).toBe("工作/Documents");
  expect((screen.getByRole("button", { name: t("workspace:create.importMaterial") }) as HTMLButtonElement).disabled).toBe(true);
  await submit(PAGE);
  expect(commandMock("importWebPage")).toHaveBeenCalledWith(PAGE, null);
  expect(handlers.onQueued).toHaveBeenCalledTimes(1);
  expect(handlers.onClose).toHaveBeenCalledTimes(1);
});

it("从某个文件夹进来：默认就选着它，也能改", async () => {
  await open("合同");
  expect(place().value).toBe("合同");
  await submit(PAGE);
  expect(commandMock("importWebPage")).toHaveBeenCalledWith(PAGE, "合同");
});

it("贴的是视频链接：装了「从链接导入」就带着链接转过去", async () => {
  setCommandReply("importWebPage", { status: "error", error: "WEB_CLIP_VIDEO: 这是视频链接" });
  await open();
  await submit(VIDEO);
  expect(handlers.onVideo).toHaveBeenCalledWith(VIDEO);
  expect(handlers.onQueued).not.toHaveBeenCalled();
});

it("没装「从链接导入」：说明原因，给去装它的按钮", async () => {
  setCommandReply("appsList", [app("link_import", false)]);
  setCommandReply("importWebPage", { status: "error", error: "WEB_CLIP_VIDEO: 这是视频链接" });
  const routes: unknown[] = [];
  const listen = (event: Event) => {
    routes.push((event as CustomEvent).detail);
    event.preventDefault();
  };
  window.addEventListener(NAVIGATE_EVENT, listen);
  await open();
  await submit(VIDEO);
  expect(handlers.onVideo).not.toHaveBeenCalled();
  expect(screen.getByRole("alert").textContent).toContain("这是视频链接");
  fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.addSources.videoOpenApp") }));
  window.removeEventListener(NAVIGATE_EVENT, listen);
  expect(routes).toEqual(["apps://link_import"]);
  expect(handlers.onClose).toHaveBeenCalledTimes(1);
});

it("开关关着：就地打开并接着导入；别的失败留在对话框里说清楚", async () => {
  setCommandReply("importWebPage", { status: "error", error: "WEB_CLIP_DISABLED: 「导入网页」关着" });
  setCommandReply("setSetting", ok(null));
  await open();
  await submit(PAGE);
  setCommandReply("importWebPage", { status: "error", error: "WEB_CLIP_URL: 这不是网页链接" });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: t("workspace:creator.addSources.enableClip") }));
  });
  expect(commandMock("setSetting")).toHaveBeenCalledWith("privacy.web_clip", { kind: "bool", value: true });
  expect(commandMock("importWebPage")).toHaveBeenCalledTimes(2);
  expect(screen.getByRole("alert").textContent).toBe("这不是网页链接");
  expect(handlers.onClose).not.toHaveBeenCalled();
});
