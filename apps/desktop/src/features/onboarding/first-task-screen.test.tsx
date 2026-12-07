// @vitest-environment happy-dom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { registerEditorSave } from "../editor/editor-save-guard";
import { FirstTaskScreen } from "./FirstTaskScreen";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: () => Promise.resolve(() => {}) }),
}));
vi.mock("../editor/VaultEditor", () => ({
  VaultEditor: ({ path }: { path: string }) => <div>{path}</div>,
}));

const root = "/tmp/first-task-vault";
const bound = { open: true, root, missing_root: null, missing_in_cloud: false };
const note = "Transcripts/Sample.md";

function setup() {
  const enter = vi.fn(async () => true);
  setCommandReply("defaultVaultPath", { status: "ok", data: { path: root, avoided_onedrive: false } });
  setCommandReply("onboardingSampleAvailable", true);
  setCommandReply("pendingTaskPermissionRecovery", null);
  setCommandReply("vaultStatus", bound);
  setCommandReply("onboardingTranscribeFirst", { status: "ok", data: "12" });
  setCommandReply("processingQueueSnapshot", []);
  render(withI18n(<FirstTaskScreen onEnter={enter} onSetup={() => {}} />));
  return enter;
}

function done(id: string, path: string) {
  return { id, note_rel: path, status: { state: "done", data: { note_rel: path } } };
}

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("lets the user enter meeting preparation without binding a vault or starting capture", async () => {
  setup();
  setCommandReply("recordingShowAudioPreparation", { status: "ok", data: null });
  expect(commandMock("recordingShowAudioPreparation")).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: t("onboarding:first_screen.prepare_recording") }));
  await waitFor(() => expect(commandMock("recordingShowAudioPreparation")).toHaveBeenCalledTimes(1));
  expect(commandMock("requestPermission")).not.toHaveBeenCalled();
  expect(commandMock("recordingCheckSound")).not.toHaveBeenCalled();
  expect(commandMock("recordingStart")).not.toHaveBeenCalled();
});

it("opens only the artifact returned by the submitted task, and coalesces double clicks", async () => {
  const enter = setup();
  const button = screen.getByRole<HTMLButtonElement>("button", {
    name: t("onboarding:first_screen.transcribe"),
  });
  await waitFor(() => expect(button.disabled).toBe(false));
  fireEvent.click(button);
  fireEvent.click(button);
  await waitFor(() => expect(commandMock("onboardingTranscribeFirst")).toHaveBeenCalledWith(null, root));
  expect(commandMock("onboardingTranscribeFirst")).toHaveBeenCalledTimes(1);

  act(() => emitEvent("processingQueue", { items: [done("11", "Transcripts/Other.md")] }));
  expect(screen.queryByText("Transcripts/Other.md")).toBeNull();

  act(() => emitEvent("processingQueue", { items: [done("12", note)] }));
  await screen.findByText(note);
  fireEvent.click(screen.getByRole("button", { name: t("onboarding:first_screen.continue") }));
  await waitFor(() => expect(enter).toHaveBeenCalledWith(note));
  expect(commandMock("requestPermission")).not.toHaveBeenCalled();
});

it("allows reminders for the active task with the bound vault and task ID", async () => {
  setup();
  const button = screen.getByRole<HTMLButtonElement>("button", {
    name: t("onboarding:first_screen.transcribe"),
  });
  await waitFor(() => expect(button.disabled).toBe(false));
  fireEvent.click(button);
  await waitFor(() => expect(commandMock("onboardingTranscribeFirst")).toHaveBeenCalledTimes(1));
  act(() => emitEvent("processingQueue", { items: [
    { id: "12", status: { state: "queued" }, notify_in_background: false },
  ] }));
  const toggle = await screen.findByRole("button", { name: t("onboarding:first_screen.completion_reminder") });
  fireEvent.click(toggle);
  await waitFor(() => expect(commandMock("onboardingSetTaskNotification")).toHaveBeenCalledWith("12", root, true));
  expect(commandMock("openPermissionSettings")).not.toHaveBeenCalled();
});

it("enters directly without transcribing or requesting permissions", async () => {
  const enter = setup();
  const button = screen.getByRole("button", { name: t("onboarding:first_screen.continue") });
  fireEvent.click(button);
  fireEvent.click(button);
  await waitFor(() => expect(enter).toHaveBeenCalledTimes(1));
  expect(commandMock("onboardingTranscribeFirst")).not.toHaveBeenCalled();
  expect(commandMock("requestPermission")).not.toHaveBeenCalled();
});

it("allows entering the workspace after the task has been queued", async () => {
  const enter = setup();
  const transcribe = screen.getByRole<HTMLButtonElement>("button", { name: t("onboarding:first_screen.transcribe") });
  await waitFor(() => expect(transcribe.disabled).toBe(false));
  fireEvent.click(transcribe);
  await waitFor(() => expect(commandMock("onboardingTranscribeFirst")).toHaveBeenCalledOnce());
  act(() => emitEvent("processingQueue", { items: [{ id: "12", status: { state: "queued" } }] }));
  const open = screen.getByRole<HTMLButtonElement>("button", { name: t("onboarding:first_screen.continue") });
  await waitFor(() => expect(open.disabled).toBe(false));
  fireEvent.click(open);
  await waitFor(() => expect(enter).toHaveBeenCalledWith(undefined));
  expect(commandMock("onboardingTranscribeFirst")).toHaveBeenCalledOnce();
});

it("stays on the page and explains a blocked editor save", async () => {
  const enter = setup();
  const unregister = registerEditorSave(async () => false);
  try {
    fireEvent.click(screen.getByRole("button", { name: t("onboarding:first_screen.continue") }));
    expect((await screen.findByRole("alert")).textContent).toBe(t("onboarding:first_screen.save_blocked"));
    expect(enter).not.toHaveBeenCalled();
  } finally {
    unregister();
  }
});
