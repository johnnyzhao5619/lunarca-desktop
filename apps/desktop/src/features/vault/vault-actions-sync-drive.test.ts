/**
 * 新建库 / 打开文件夹为库时的同步盘提示（PRD-14-040）：「文档」由别的盘同步时，新建库的选择器标题
 * 说明是哪个盘与建议位置；选中的位置在同步盘里先问一句，用户说「仍然使用」就照常建，**不拦**。判定
 * 都在 Rust（`default_vault_path` / `sync_drive_of`），这里只看流程有没有按 Rust 的答复走。
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { pickAndOpenVault, type VaultPickPrompts } from "./vault-actions";

beforeEach(() => {
  setCommandReply("defaultVaultPath", { status: "ok", data: { path: "/Users/me/Documents/LunaVault", avoided_drive: null } });
});

afterEach(() => {
  resetBindingsDouble();
});

const PICKED = "/Users/me/OneDrive/Notes";

function prompts(confirmed: boolean): VaultPickPrompts & { confirmDrive: ReturnType<typeof vi.fn> } {
  return {
    driveTitle: (suggested, drive) => `${drive}:${suggested}`,
    confirmDrive: vi.fn(() => Promise.resolve(confirmed)),
  };
}

describe("别的同步盘里的位置：提示", () => {
  it("「文档」由别的盘同步：新建库的选择器标题带上盘名与建议位置", async () => {
    setCommandReply("defaultVaultPath", { status: "ok", data: { path: "/Users/me/Lunarca", avoided_drive: "iCloud" } });
    setCommandReply("pickFolder", { status: "ok", data: null });
    await pickAndOpenVault(true, prompts(true));
    expect(commandMock("pickFolder")).toHaveBeenCalledWith("iCloud:/Users/me/Lunarca");
  });

  it("默认位置没改过、或是打开已有文件夹：标题照旧", async () => {
    setCommandReply("defaultVaultPath", { status: "ok", data: { path: "/Users/me/Documents/LunaVault", avoided_drive: null } });
    setCommandReply("pickFolder", { status: "ok", data: null });
    await pickAndOpenVault(true, prompts(true));
    await pickAndOpenVault(false, prompts(true));
    expect(commandMock("pickFolder").mock.calls).toEqual([[null], [null]]);
  });

  it("选在同步盘里：先问；用户取消就不建", async () => {
    setCommandReply("pickFolder", { status: "ok", data: PICKED });
    setCommandReply("syncDriveOf", "OneDrive");
    const declined = prompts(false);
    expect(await pickAndOpenVault(true, declined)).toEqual({ kind: "cancelled" });
    expect(declined.confirmDrive).toHaveBeenCalledWith("OneDrive");
    expect(commandMock("createVaultRoot")).not.toHaveBeenCalled();
  });

  it("选在同步盘里、用户说仍然使用：照常建（只提示不拦）", async () => {
    setCommandReply("pickFolder", { status: "ok", data: PICKED });
    setCommandReply("syncDriveOf", "OneDrive");
    expect(await pickAndOpenVault(false, prompts(true))).toEqual({ kind: "done", path: PICKED });
    expect(commandMock("selectVault")).toHaveBeenCalledWith(PICKED);
  });

  it("不在同步盘里：不问", async () => {
    setCommandReply("pickFolder", { status: "ok", data: "/Users/me/Lunarca" });
    setCommandReply("syncDriveOf", null);
    const accepted = prompts(true);
    expect(await pickAndOpenVault(true, accepted)).toEqual({ kind: "done", path: "/Users/me/Lunarca" });
    expect(accepted.confirmDrive).not.toHaveBeenCalled();
  });
});
