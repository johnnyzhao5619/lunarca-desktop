// @vitest-environment happy-dom
/** 空库用途卡里的「做视频」（PRD-06-066、PRD-19-036）：确认一次就装好「创作」并打开示例项目。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { AppDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { VideoStarter } from "./VideoStarter";

const say = (key: string) => t(`workspace:apps.starter.${key}`);

function creator(state: "not_installed" | "paused" | "installed"): AppDto {
  return {
    id: "creator",
    state,
    installed: state !== "not_installed",
    enabled: state === "installed",
    action: state === "not_installed" ? "install" : state === "paused" ? "enable" : "open",
    space: "creator",
    components: [],
    store_copy: { privacy_lead: "", install_notes: [], disable_description: null, uninstall_description: null, invite_only: false },
  } as unknown as AppDto;
}

const routes: string[] = [];
const listen = (event: Event) => {
  routes.push(decodeURIComponent(String((event as CustomEvent).detail)));
  event.preventDefault();
};

/** 装好、启用之后 Rust 广播设置变了，清单跟着重取。 */
async function nowEnabled() {
  setCommandReply("appsList", [creator("installed")]);
  await act(async () => emitEvent("settingsChanged", { key: "apps.enabled" }));
}

async function mount(state: Parameters<typeof creator>[0]) {
  setCommandReply("appsList", [creator(state)]);
  render(withI18n(<ConfirmHost><VideoStarter /></ConfirmHost>));
  fireEvent.click(await screen.findByRole("button", { name: say("example") }));
}

beforeEach(() => {
  resetBindingsDouble();
  routes.length = 0;
  window.addEventListener(NAVIGATE_EVENT, listen);
  setCommandReply("appInstallPlan", {
    status: "ok",
    data: { id: "creator", permissions: ["vault_folder"], options: [], downloads: [], present: [], strict_local_blocked: false },
  });
  setCommandReply("appInstall", { status: "ok", data: { limited_by: [] } });
  setCommandReply("appSetEnabled", { status: "ok", data: null });
  setCommandReply("creatorCreateExampleProject", { status: "ok", data: { path: "Creator/示例/示例.md" } });
});
afterEach(() => {
  cleanup();
  window.removeEventListener(NAVIGATE_EVENT, listen);
});

it("没装时确认一次：装好、生效之后才建示例并打开它，不停在应用页", async () => {
  await mount("not_installed");
  const dialog = await screen.findByRole("alertdialog");
  fireEvent.click(within(dialog).getByRole("button", { name: say("confirm") }));
  await waitFor(() => expect(commandMock("appInstall")).toHaveBeenCalledTimes(1));
  expect(commandMock("creatorCreateExampleProject"), "还没生效，建了会被拒").not.toHaveBeenCalled();
  await nowEnabled();
  await waitFor(() => expect(routes).toEqual(["creator://project/Creator/示例/示例.md#overview"]));
  expect(commandMock("creatorCreateExampleProject")).toHaveBeenCalledTimes(1);
});

it("在确认框里取消，什么都不装也不建", async () => {
  await mount("not_installed");
  const dialog = await screen.findByRole("alertdialog");
  fireEvent.click(within(dialog).getByRole("button", { name: t("common:action.cancel") }));
  await act(async () => {});
  expect(commandMock("appInstall")).not.toHaveBeenCalled();
  expect(commandMock("creatorCreateExampleProject")).not.toHaveBeenCalled();
});

it("停用着就先启用再打开示例；已经启用就直接打开，都不再确认", async () => {
  await mount("paused");
  await waitFor(() => expect(commandMock("appSetEnabled")).toHaveBeenCalledWith("creator", true));
  await nowEnabled();
  await waitFor(() => expect(routes).toHaveLength(1));
  cleanup();
  await mount("installed");
  await waitFor(() => expect(routes).toHaveLength(2));
  expect(commandMock("appInstallPlan")).not.toHaveBeenCalled();
});

it("装不上或示例建不成，都在这一行下面说", async () => {
  setCommandReply("appInstall", { status: "error", error: "x" });
  await mount("not_installed");
  fireEvent.click(within(await screen.findByRole("alertdialog")).getByRole("button", { name: say("confirm") }));
  expect((await screen.findByRole("alert")).textContent).toBe(t("workspace:apps.install.failed"));
  cleanup();
  setCommandReply("creatorCreateExampleProject", { status: "error", error: "VAULT_ERROR: 盘满了" });
  await mount("installed");
  expect((await screen.findByRole("alert")).textContent).toContain("盘满了");
});
