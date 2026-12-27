// @vitest-environment happy-dom
/** 状态栏左侧那句话：扫描索引时报进度并能取消，扫完回到宿主的状态文案。 */
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../ipc/bindings", () => import("../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../ipc/bindings-test-double";
import { t, withI18n } from "../i18n/i18n-test-fixture";
import { StatusBarMessage } from "./StatusBarIndicators";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("扫描中给进度和取消，结束后两样都收起", async () => {
  setCommandReply("vaultIndexStatus", { scanning: true, indexed: 3, total: 10 });
  render(withI18n(<StatusBarMessage status="就绪" />));
  await act(async () => {});
  expect(screen.getByText(t("workspace:status.indexing", { indexed: 3, total: 10 }))).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: t("workspace:status.cancelIndexing") }));
  expect(commandMock("cancelVaultScan")).toHaveBeenCalledTimes(1);

  act(() => emitEvent("scanProgress", { indexed: 4, total: 10, done: true }));
  expect(screen.getByText("就绪")).toBeTruthy();
  expect(screen.queryByRole("button")).toBeNull();
});
