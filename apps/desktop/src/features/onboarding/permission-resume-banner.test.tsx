// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { PermissionResumeBanner } from "./PermissionResumeBanner";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("restores only the feature entry after the user chooses to continue", async () => {
  setCommandReply("pendingTaskPermissionRecovery", "recording");
  render(withI18n(<PermissionResumeBanner />));
  const open = await screen.findByRole("button", { name: t("onboarding:permission_resume.open") });

  expect(commandMock("recordingShowAudioPreparation")).not.toHaveBeenCalled();
  fireEvent.click(open);
  await waitFor(() => {
    expect(commandMock("recordingShowAudioPreparation")).toHaveBeenCalledTimes(1);
    expect(commandMock("clearTaskPermissionRecovery")).toHaveBeenCalledWith("recording");
  });
  expect(commandMock("requestPermission")).not.toHaveBeenCalled();
  expect(commandMock("recordingStart")).not.toHaveBeenCalled();
});
