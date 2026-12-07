// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/cloud-bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble } from "../../ipc/bindings-test-double";
import { AccountConnectedApps } from "./AccountConnectedApps";

const hookup = {
  mcp_url: "https://api.example.test/inference/v1/mcp",
  cursor_link: "cursor://x",
  vscode_link: "vscode:mcp/install?x",
  claude_code_command: "claude mcp add",
  codex_command: "codex mcp add",
  codex_key_env_var: null,
  web_guides: [],
};

const row = {
  id: "c1",
  name: "会议助手",
  kind: "key",
  prefix: "lk_a1b2c3",
  scopes: ["twin_drafts"],
  issued_by: "account",
  created_at: "2026-12-04T08:00:00Z",
  last_used_at: null,
  twin: { last_draft_at: null, receipts_open: false },
};

function apps(credentials: unknown[], extra: Record<string, unknown> = {}) {
  return {
    credentials,
    available_scopes: ["inference", "twin_drafts"],
    default_scope: "inference",
    full: false,
    hookup,
    ...extra,
  };
}

beforeEach(resetBindingsDouble);
afterEach(cleanup);

function renderApps() {
  render(withI18n(<ConfirmHost><AccountConnectedApps /></ConfirmHost>));
}

it("新建：表单平时收起；勾了会议分身时确认框说明回执会给助手，明文只显示一次，完成后列表里只剩名字与前缀", async () => {
  commandMock("accountConnectedApps").mockResolvedValue({ status: "ok", data: apps([]) });
  const issue = commandMock("accountIssueAccessKey").mockResolvedValue({
    status: "ok",
    data: { issued: { ...row, key: "lk_a1b2c3plaintext" }, hookup, apps: apps([row]) },
  });
  renderApps();
  const open = await screen.findByRole("button", { name: t("cloud:connected_apps.issue") });
  expect(screen.queryByRole("textbox", { name: t("cloud:connected_apps.name") })).toBeNull();
  fireEvent.click(open);
  fireEvent.change(screen.getByRole("textbox", { name: t("cloud:connected_apps.name") }), {
    target: { value: "会议助手" },
  });
  fireEvent.click(screen.getByRole("checkbox", { name: t("cloud:connected_apps.scope.inference") }));
  fireEvent.click(screen.getByRole("checkbox", { name: t("cloud:connected_apps.scope.twin_drafts") }));
  fireEvent.click(screen.getByRole("button", { name: t("cloud:connected_apps.create") }));
  const dialog = within(await screen.findByRole("alertdialog", { name: t("cloud:connected_apps.issue_title") }));
  expect(dialog.getByText(t("cloud:connected_apps.twin_disclosure"))).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: t("cloud:connected_apps.issue") }));
  await vi.waitFor(() => expect(issue).toHaveBeenCalledWith("会议助手", ["twin_drafts"]));
  expect((await screen.findByTestId("access-key-plaintext")).textContent).toBe("lk_a1b2c3plaintext");
  expect(screen.queryByRole("textbox", { name: t("cloud:connected_apps.name") })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: t("cloud:connected_apps.done") }));
  expect(screen.queryByTestId("access-key-plaintext")).toBeNull();
  expect(screen.getByText("会议助手")).toBeTruthy();
  expect(
    screen.getByText((text) => text.startsWith(t("cloud:connected_apps.key_prefix", { prefix: "lk_a1b2c3" }))),
  ).toBeTruthy();
  expect(screen.getByRole("button", { name: t("cloud:connected_apps.issue") })).toBeTruthy();
});

it("取消新建：表单收起、填过的名字清空", async () => {
  commandMock("accountConnectedApps").mockResolvedValue({ status: "ok", data: apps([row]) });
  renderApps();
  fireEvent.click(await screen.findByRole("button", { name: t("cloud:connected_apps.issue") }));
  fireEvent.change(screen.getByRole("textbox", { name: t("cloud:connected_apps.name") }), {
    target: { value: "草稿" },
  });
  fireEvent.click(screen.getByRole("button", { name: t("common:action.cancel") }));
  expect(screen.queryByRole("textbox", { name: t("cloud:connected_apps.name") })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: t("cloud:connected_apps.issue") }));
  expect((screen.getByRole("textbox", { name: t("cloud:connected_apps.name") }) as HTMLInputElement).value).toBe("");
});

it("断开一个：确认后照 Rust 回的列表渲染", async () => {
  commandMock("accountConnectedApps").mockResolvedValue({ status: "ok", data: apps([row]) });
  const disconnect = commandMock("accountDisconnectApp").mockResolvedValue({ status: "ok", data: apps([]) });
  renderApps();
  fireEvent.click(await screen.findByRole("button", { name: t("cloud:connected_apps.disconnect") }));
  const dialog = within(
    await screen.findByRole("alertdialog", { name: t("cloud:connected_apps.disconnect_title", { name: "会议助手" }) }),
  );
  fireEvent.click(dialog.getByRole("button", { name: t("cloud:connected_apps.disconnect") }));
  await vi.waitFor(() => expect(disconnect).toHaveBeenCalledWith("c1"));
  expect(await screen.findByText(t("cloud:connected_apps.empty"))).toBeTruthy();
});

it("满额时不给新建，说明先断开一个", async () => {
  commandMock("accountConnectedApps").mockResolvedValue({ status: "ok", data: apps([row], { full: true }) });
  renderApps();
  expect(await screen.findByText(t("cloud:connected_apps.full"))).toBeTruthy();
  expect(screen.queryByRole("button", { name: t("cloud:connected_apps.issue") })).toBeNull();
  expect(screen.queryByRole("textbox", { name: t("cloud:connected_apps.name") })).toBeNull();
});
