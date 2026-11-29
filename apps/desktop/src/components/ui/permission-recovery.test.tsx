// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { withI18n, t } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { PermissionRecovery } from "./PermissionRecovery";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("rechecks permissions on return from settings without restarting recording", async () => {
  setCommandReply("checkPermission", { status: "denied" });
  render(withI18n(<PermissionRecovery kind="microphone" />));
  const settings = await screen.findByRole("button", {
    name: t("onboarding:permission_recovery.microphone.settings"),
  });
  fireEvent.click(settings);
  expect(commandMock("openPermissionSettings")).toHaveBeenCalledWith("microphone");
  expect(commandMock("requestPermission")).not.toHaveBeenCalled();

  setCommandReply("checkPermission", { status: "granted" });
  act(() => window.dispatchEvent(new Event("focus")));
  await screen.findByText(t("onboarding:permission_recovery.ready"));
  await waitFor(() => expect(screen.queryByRole("button")).toBeNull());
  expect(commandMock("recordingStart")).not.toHaveBeenCalled();
});
