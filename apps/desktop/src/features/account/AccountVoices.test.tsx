// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/cloud-bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble } from "../../ipc/bindings-test-double";
import { AccountVoices } from "./AccountVoices";

const print = (state: string, failure_code: string | null = null) => ({ state, failure_code });
const ready = {
  id: "v1",
  label: "Me",
  language: "en-US",
  deleting: false,
  usable_since: "2026-12-01T00:00:00Z",
  cloud: print("ready"),
  replacing: null,
  supports_speed: true,
  cloud_blocked: null,
  created_at: "2026-12-01T00:00:00Z",
};
const deleting = { ...ready, id: "v2", label: "Me too", deleting: true };

beforeEach(resetBindingsDouble);
afterEach(cleanup);

function renderVoices() {
  render(withI18n(<ConfirmHost><AccountVoices /></ConfirmHost>));
}

it("列出本人声线：供应商与状态如实显示，删除中的不再给删除按钮", async () => {
  commandMock("accountVoices").mockResolvedValue({ status: "ok", data: [ready, deleting] });
  renderVoices();
  expect(await screen.findByText("Me")).toBeTruthy();
  expect(screen.getByText((text) => text.includes(t("workspace:voiceClone.voice.status.deleting.label")))).toBeTruthy();
  expect(screen.getAllByRole("button", { name: t("cloud:voices.delete") })).toHaveLength(1);
  // 不依赖语音克隆应用是否安装：不问应用状态、不经应用护栏。
  expect(commandMock("voiceCloneState")).not.toHaveBeenCalled();
});

it("删除我的声音：确认框写明不可恢复，删除后重取列表显示当前处境（不重发）", async () => {
  commandMock("accountVoices")
    .mockResolvedValueOnce({ status: "ok", data: [ready] })
    .mockResolvedValue({ status: "ok", data: [{ ...ready, deleting: true }] });
  const remove = commandMock("accountDeleteVoice").mockResolvedValue({
    status: "ok",
    data: { ...ready, deleting: true },
  });
  renderVoices();
  fireEvent.click(await screen.findByRole("button", { name: t("cloud:voices.delete") }));
  const dialog = within(await screen.findByRole("alertdialog", { name: t("cloud:voices.delete_title") }));
  expect(dialog.getByText(t("cloud:voices.delete_description"))).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: t("cloud:voices.delete") }));
  await vi.waitFor(() => expect(remove).toHaveBeenCalledTimes(1));
  expect(await screen.findByText((text) => text.includes(t("workspace:voiceClone.voice.status.deleting.next")))).toBeTruthy();
  expect(screen.queryByRole("button", { name: t("cloud:voices.delete") })).toBeNull();
});

it("严格本地：Rust 在发请求前拦下，界面显示原因", async () => {
  commandMock("accountVoices").mockResolvedValue({ status: "error", error: { code: "strict_local_blocked" } });
  renderVoices();
  expect(await screen.findByRole("alert")).toBeTruthy();
  expect(screen.getByRole("alert").textContent).toBe(t("cloud:error.strict_local_blocked"));
});

it("创建结果还在核对时删除被拒（409 voice_unavailable）：说明稍后再删，不显示通用错误", async () => {
  commandMock("accountVoices").mockResolvedValue({ status: "ok", data: [{ ...ready, cloud: print("create_unknown") }] });
  commandMock("accountDeleteVoice").mockResolvedValue({
    status: "error",
    error: { code: "server", status: 409, error_code: "voice_unavailable" },
  });
  renderVoices();
  fireEvent.click(await screen.findByRole("button", { name: t("cloud:voices.delete") }));
  const dialog = within(await screen.findByRole("alertdialog", { name: t("cloud:voices.delete_title", { name: "Me" }) }));
  fireEvent.click(dialog.getByRole("button", { name: t("cloud:voices.delete") }));
  expect(await screen.findByText(t("cloud:voices.delete_still_creating", { name: "Me" }))).toBeTruthy();
  expect(screen.queryByRole("alert")).toBeNull();
});

it("删完即撤销的声线不再列出：删除成功后按 Rust 重取的列表显示", async () => {
  const failed = { ...ready, cloud: print("failed", "sample_rejected") };
  commandMock("accountVoices")
    .mockResolvedValueOnce({ status: "ok", data: [failed] })
    .mockResolvedValue({ status: "ok", data: [] });
  commandMock("accountDeleteVoice").mockResolvedValue({ status: "ok", data: { ...failed, deleting: true } });
  renderVoices();
  fireEvent.click(await screen.findByRole("button", { name: t("cloud:voices.delete") }));
  const dialog = within(await screen.findByRole("alertdialog", { name: t("cloud:voices.delete_title", { name: "Me" }) }));
  fireEvent.click(dialog.getByRole("button", { name: t("cloud:voices.delete") }));
  await vi.waitFor(() => expect(commandMock("accountVoices")).toHaveBeenCalledTimes(2));
  await vi.waitFor(() => expect(screen.queryByText("Me")).toBeNull());
});

it("还没有云端声线的声音：写明还没做出来、去哪看原因，照常可删", async () => {
  commandMock("accountVoices").mockResolvedValue({ status: "ok", data: [{ ...ready, cloud: null }] });
  renderVoices();
  expect(await screen.findByText((text) => text.includes(t("workspace:voiceClone.voice.status.no_cloud.next")))).toBeTruthy();
  expect(screen.getByRole("button", { name: t("cloud:voices.delete") })).toBeTruthy();
});
