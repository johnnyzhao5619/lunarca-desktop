// @vitest-environment happy-dom
/** 首次启动那一屏（PRD-14 §3）：预填的位置点一下就进；换位置、打不开、在别的同步盘里各怎么表现。 */
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { VaultSetup } from "./VaultSetup";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

const SUGGESTED = "/Users/someone/Documents/LunaVault";

async function mount(suggested = { path: SUGGESTED, avoided_drive: null as string | null }) {
  const onReady = vi.fn();
  setCommandReply("defaultVaultPath", { status: "ok", data: suggested });
  if (!suggested.avoided_drive) setCommandReply("syncDriveOf", null);
  render(withI18n(<VaultSetup onReady={onReady} />));
  await screen.findByText(suggested.path);
  return onReady;
}

const start = () => fireEvent.click(screen.getByRole("button", { name: t("onboarding:start") }));

describe("首次启动", () => {
  it("只有「更换」与「开始使用」；点下去绑好库、记下答过了，再进工作区", async () => {
    setCommandReply("createVaultRoot", { status: "ok", data: null });
    setCommandReply("onboardingComplete", { status: "ok", data: null });
    const onReady = await mount();
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual([
      t("onboarding:change"),
      t("onboarding:start"),
    ]);
    start();
    await waitFor(() => expect(onReady).toHaveBeenCalledOnce());
    expect(commandMock("createVaultRoot")).toHaveBeenCalledWith(SUGGESTED);
    expect(commandMock("onboardingComplete")).toHaveBeenCalledOnce();
  });

  it("换了文件夹就用换的那个", async () => {
    setCommandReply("pickFolder", { status: "ok", data: "/Volumes/Notes" });
    setCommandReply("createVaultRoot", { status: "ok", data: null });
    setCommandReply("onboardingComplete", { status: "ok", data: null });
    await mount();
    fireEvent.click(screen.getByRole("button", { name: t("onboarding:change") }));
    await screen.findByText("/Volumes/Notes");
    start();
    await waitFor(() =>
      expect(commandMock("createVaultRoot")).toHaveBeenCalledWith("/Volumes/Notes"),
    );
  });

  it("打不开就说原因，留在这一屏，也不记成答过了", async () => {
    setCommandReply("createVaultRoot", { status: "error", error: "permission denied" });
    const onReady = await mount();
    start();
    await screen.findByRole("alert");
    expect(onReady).not.toHaveBeenCalled();
    expect(commandMock("onboardingComplete")).not.toHaveBeenCalled();
  });

  it("别的同步盘：默认位置改过就说明是哪个盘，选在里面只提示不拦", async () => {
    setCommandReply("syncDriveOf", (path: unknown) => (path === "/Dropbox/Notes" ? "Dropbox" : null));
    setCommandReply("pickFolder", { status: "ok", data: "/Dropbox/Notes" });
    await mount({ path: "/Users/someone/Lunarca", avoided_drive: "iCloud" });
    expect(screen.getByRole("note").textContent).toBe(t("onboarding:moved", { drive: "iCloud" }));
    fireEvent.click(screen.getByRole("button", { name: t("onboarding:change") }));
    await screen.findByText(t("onboarding:in_drive", { drive: "Dropbox" }));
    expect(
      screen.getByRole<HTMLButtonElement>("button", { name: t("onboarding:start") }).disabled,
    ).toBe(false);
  });
});
