// @vitest-environment happy-dom
/** 「隐私与数据 › 系统权限」（PRD-09-022）：三样各写现在允没允许，没允许的给去开的按钮。 */
import { createElement } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
const platform = vi.hoisted(() => ({ mac: true }));
vi.mock("@lunarca/editor-core/shortcut-display", async (original) => ({
  ...(await original<object>()),
  get isMacPlatform() {
    return platform.mac;
  },
}));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { SettingsView } from "./SettingsView";
import { createSettingsControllerFixture } from "./settings-test-fixture";

beforeEach(() => {
  resetBindingsDouble();
  platform.mac = true;
});
afterEach(cleanup);

const statuses: Record<string, string> = {};
function show(query = "") {
  setCommandReply("dataFootprint", { status: "ok", data: { entries: [] } });
  setCommandReply("checkPermission", (kind: string) => ({ status: statuses[kind] }));
  const controller = createSettingsControllerFixture({ specs: [], activePage: "privacy", query });
  render(
    withI18n(
      createElement(
        ContextMenuHost,
        null,
        createElement(ConfirmHost, null, createElement(SettingsView, { controller, pagePanels: {}, focus: null })),
      ),
    ),
  );
}
const heading = () => screen.queryByRole("heading", { name: t("settings:section.privacy.permissions") });
const openButton = (kind: string) =>
  screen.findByRole("button", {
    name: t("settings:permissions.open_named", { name: t(`settings:permissions.${kind}.title`) }),
  });

it("允许了的写「已允许」；没允许的一按去开；从系统设置回来就重新看一遍", async () => {
  Object.assign(statuses, { microphone: "denied", accessibility: "granted", screen_recording: "denied" });
  show();
  fireEvent.click(await openButton("microphone"));
  expect(commandMock("openPermissionSettings")).toHaveBeenCalledWith("microphone");
  fireEvent.click(await openButton("screen_recording"));
  expect(commandMock("requestPermission")).toHaveBeenCalledWith("screen_recording");
  const accessibility = screen.getByText(t("settings:permissions.accessibility.title")).closest("li")!;
  expect(within(accessibility).getByText(t("settings:permissions.granted"))).toBeTruthy();

  statuses.microphone = "granted";
  fireEvent.focus(window);
  await waitFor(() => expect(screen.getAllByText(t("settings:permissions.granted"))).toHaveLength(2));
});

it("麦克风还没问过：先让系统弹授权框", async () => {
  Object.assign(statuses, { microphone: "not_determined", accessibility: "granted", screen_recording: "granted" });
  show();
  fireEvent.click(await openButton("microphone"));
  expect(commandMock("requestPermission")).toHaveBeenCalledWith("microphone");
});

it("只有 Mac 有这一节", () => {
  platform.mac = false;
  show();
  expect(heading()).toBeNull();
});

it("搜「权限」找得到这一页", () => {
  show("权限");
  expect(screen.getAllByText(t("settings:group.privacy")).length).toBeGreaterThan(0);
  expect(screen.queryByText(t("settings:search.empty"))).toBeNull();
});
