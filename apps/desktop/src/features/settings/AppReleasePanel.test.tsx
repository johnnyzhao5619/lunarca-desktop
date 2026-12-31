// @vitest-environment happy-dom
/**
 * 关于与更新（PRD-09-051，客户端分发 D2）。钉这些事：
 * 1. 版本号来自 Rust 的 app_info；
 * 2. 检查更新三种结局都有字：已是最新 / 有新版本（带发布说明与安装按钮）/ 失败按稳定错误码给原因；
 * 3. 严格本地的错误码是大写的 STRICT_LOCAL_BLOCKED，照样认得；
 * 4. 每个错误码的文案中英都在（缺了就是界面上一行裸 key）；
 * 5. 说明是列表，只先露前三条，其余折起来；
 * 6. 查到过的那一版还在就直接显示：从「有新版本」的通知点进来，不用再点一次检查。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { AppReleaseDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import en from "../../i18n/locales/en-US/settings.json";
import zh from "../../i18n/locales/zh-CN/settings.json";
import { AppReleasePanel, RELEASE_ERROR_CODES, releaseErrorCode } from "./AppReleasePanel";
import { RESTART_BLOCK_CODES } from "./restart-block-codes";

const release: AppReleaseDto = {
  version: "1.2.0",
  current_version: "1.1.0",
  notes: ["修好了同步卡顿", "新增 Google 登录"],
  published_ms: null,
};

function mount(pending: AppReleaseDto | null = null) {
  setCommandReply("appInfo", { version: "1.1.0" });
  setCommandReply("appReleasePending", pending);
  return render(withI18n(createElement(AppReleasePanel)));
}

beforeEach(resetBindingsDouble);
afterEach(cleanup);

describe("关于与更新", () => {
  it("显示当前版本；检查后已是最新", async () => {
    setCommandReply("appReleaseCheck", { status: "ok", data: null });
    mount();
    expect(await screen.findByText(t("settings:app_release.version", { version: "1.1.0" }))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.check") }));
    expect(await screen.findByText(t("settings:app_release.up_to_date"))).toBeTruthy();
  });

  it("有新版本：显示版本与发布说明，安装失败如实说明且保留可重试", async () => {
    setCommandReply("appReleaseCheck", { status: "ok", data: release });
    setCommandReply("appReleaseInstall", { status: "error", error: "update_install_failed" });
    mount();
    fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.check") }));
    expect(await screen.findByText(t("settings:app_release.available", { version: "1.2.0" }))).toBeTruthy();
    expect(screen.getByText("新增 Google 登录")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.install") }));
    await waitFor(() => expect(commandMock("appReleaseInstall")).toHaveBeenCalled());
    expect(await screen.findByText(t("settings:app_release.error.update_install_failed"))).toBeTruthy();
  });

  it("说明先露前三条，其余折起来；只有三条就没有折叠", async () => {
    const notes = ["一", "二", "三", "四", "五"];
    setCommandReply("appReleaseCheck", { status: "ok", data: { ...release, notes } });
    mount();
    fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.check") }));
    const more = await screen.findByText(t("settings:app_release.more_notes", { count: 2 }));
    const folded = more.closest("details");
    expect(folded?.open).toBe(false);
    const items = screen.getAllByRole("listitem", { hidden: true }).filter((item) => notes.includes(item.textContent ?? ""));
    expect(items.map((item) => [item.textContent, folded?.contains(item)])).toEqual([
      ["一", false],
      ["二", false],
      ["三", false],
      ["四", true],
      ["五", true],
    ]);

    cleanup();
    setCommandReply("appReleaseCheck", { status: "ok", data: { ...release, notes: notes.slice(0, 3) } });
    const { container } = mount();
    fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.check") }));
    expect(await screen.findByText("三")).toBeTruthy();
    expect(container.querySelector("details")).toBeNull();
  });

  it("后台已经查到新版本：进来就看到说明和安装按钮，不用再查", async () => {
    mount({ ...release, published_ms: Date.UTC(2026, 11, 27, 12) });
    expect(await screen.findByRole("button", { name: t("settings:app_release.install") })).toBeTruthy();
    expect(screen.getByText("新增 Google 登录")).toBeTruthy();
    expect(screen.getByText(/2026/)).toBeTruthy();
    expect(commandMock("appReleaseCheck")).not.toHaveBeenCalled();
  });

  it.each(RESTART_BLOCK_CODES)(
    "%s：说明原因，安装按钮留着可以再点一次",
    async (code) => {
      setCommandReply("appReleaseCheck", { status: "ok", data: release });
      setCommandReply("appReleaseInstall", { status: "error", error: code });
      mount();
      fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.check") }));
      fireEvent.click(await screen.findByRole("button", { name: t("settings:app_release.install") }));
      expect(await screen.findByText(t(`settings:app_release.error.${code}`))).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.install") }));
      await waitFor(() => expect(commandMock("appReleaseInstall")).toHaveBeenCalledTimes(2));
    },
  );

  it("严格本地拦下检查：大写错误码也认得", async () => {
    setCommandReply("appReleaseCheck", { status: "error", error: "STRICT_LOCAL_BLOCKED" });
    mount();
    fireEvent.click(screen.getByRole("button", { name: t("settings:app_release.check") }));
    expect(await screen.findByText(t("settings:app_release.error.strict_local_blocked"))).toBeTruthy();
    expect(releaseErrorCode("something_else")).toBe("unknown");
  });

  it("每个错误码的文案中英都在", () => {
    for (const code of [...RELEASE_ERROR_CODES, "unknown"]) {
      expect(zh.app_release.error[code as keyof typeof zh.app_release.error], code).toBeTruthy();
      expect(en.app_release.error[code as keyof typeof en.app_release.error], code).toBeTruthy();
    }
  });
});
