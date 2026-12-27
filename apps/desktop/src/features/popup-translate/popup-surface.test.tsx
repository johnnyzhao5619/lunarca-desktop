// @vitest-environment happy-dom
/**
 * 弹窗翻译的表面裁决（ADR-137 H4）：输入模式可固定；有原文选区时「替换原文」是唯一主动作。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: ((event: unknown) => void) | null = null;
  },
}));
vi.mock("../../hooks/use-hud-window-auto-grow", () => ({ useHudWindowAutoGrow: () => {} }));
vi.mock("../../hooks/use-window-drag", () => ({
  useWindowDrag: () => ({ onPointerDown: vi.fn() }),
}));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { createSettingSpecFixture } from "../settings/settings-test-fixture";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { PopupResultSlot } from "./PopupResultSlot";
import { PopupTranslateView } from "./PopupTranslateView";
import { createPopupSlot } from "./popup-slots";
import { ResultActionBar } from "./ResultActionBar";

const session = (screenPermissionMissing = false) => ({
  mode: "input",
  has_source: false,
  source_text: null,
  save_to_translate_space: false,
  draft: null,
  clipboard_not_restored: false,
  screen_permission_missing: screenPermissionMissing,
});

const PRESETS = [{ id: "to_en", name: "英文", group: "target_lang" }];

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("popupSessionState", {
    status: "ok",
    data: session(),
  });
});
afterEach(cleanup);

describe("弹窗翻译表面", () => {
  it("输入模式可固定：图钉走 Rust 的 popup_set_pinned，按下态随返回值", async () => {
    setCommandReply("popupSetPinned", (pinned: boolean) => ({ status: "ok", data: pinned }));
    const view = render(withI18n(createElement(PopupTranslateView, { presets: PRESETS })));
    const pin = await view.findByRole("button", { name: t("popup:action.pin") });
    fireEvent.click(pin);
    await waitFor(() => expect(commandMock("popupSetPinned")).toHaveBeenCalledWith(true));
    expect(await view.findByRole("button", { name: t("popup:action.unpin") })).toBeTruthy();
  });

  describe("输入态说清怎么划词翻译", () => {
    const bindTo = (value: string) =>
      setCommandReply("listSettings", {
        status: "ok",
        data: [createSettingSpecFixture({ key: "shortcuts.popup_translate", current_value: { kind: "str", value } })],
      });
    const settingsButton = t("onboarding:permission_recovery.accessibility.settings");

    it("绑的是双击、又没有辅助功能权限：提示用实际绑定的键，窗里直接给去打开权限的按钮", async () => {
      bindTo("double_tap:cmd_or_ctrl+d");
      setCommandReply("checkPermission", { status: "denied" });
      const view = render(withI18n(createElement(PopupTranslateView, { presets: PRESETS })));
      await view.findByPlaceholderText(
        t("popup:input.placeholder_double", { shortcut: formatShortcut("cmd_or_ctrl+d") }),
      );
      fireEvent.click(await view.findByRole("button", { name: settingsButton }));
      expect(commandMock("openTaskPermissionSettings")).toHaveBeenCalledWith("replace_translation");
    });

    it("开好权限后再打开这扇窗，按钮就没了", async () => {
      bindTo("double_tap:cmd_or_ctrl+c");
      setCommandReply("checkPermission", { status: "denied" });
      const view = render(withI18n(createElement(PopupTranslateView, { presets: PRESETS })));
      await view.findByRole("button", { name: settingsButton });
      setCommandReply("checkPermission", { status: "granted" });
      window.__lunaRefreshPopup?.();
      await waitFor(() => expect(view.queryByRole("group", { name: settingsButton })).toBeNull());
    });

    it("改成按一次的普通键：不提双击，也不催辅助功能权限", async () => {
      bindTo("alt+d");
      setCommandReply("checkPermission", { status: "denied" });
      const view = render(withI18n(createElement(PopupTranslateView, { presets: PRESETS })));
      expect(await view.findByPlaceholderText(t("popup:input.placeholder"))).toBeTruthy();
      await waitFor(() => expect(commandMock("listSettings")).toHaveBeenCalled());
      expect(commandMock("checkPermission")).not.toHaveBeenCalled();
    });
  });

  it("按截屏翻译却没有屏幕录制权限：窗里直接给去开权限的按钮；下次正常打开就没了", async () => {
    setCommandReply("checkPermission", { status: "denied" });
    setCommandReply("popupSessionState", { status: "ok", data: session(true) });
    const view = render(withI18n(createElement(PopupTranslateView, { presets: PRESETS })));
    const open = t("onboarding:permission_recovery.screen_recording.settings");
    fireEvent.click(await view.findByRole("button", { name: open }));
    expect(commandMock("openTaskPermissionSettings")).toHaveBeenCalledWith("screenshot_translation");
    setCommandReply("popupSessionState", { status: "ok", data: session() });
    window.__lunaRefreshPopup?.();
    await waitFor(() => expect(view.queryByRole("button", { name: open })).toBeNull());
  });

  it("有原文选区时「替换原文」是主按钮，复制退为次级；没有选区时复制是主按钮", () => {
    const props = {
      canUseResult: true,
      canSaveNote: true,
      onCopy: vi.fn(),
      onRegenerate: vi.fn(),
      onReplace: vi.fn(),
      onSaveNote: vi.fn(),
      speakText: "hi",
      speakLang: null,
      speakScope: "test",
    };
    const view = render(withI18n(createElement(ResultActionBar, { ...props, showReplace: true })));
    const replace = view.getByText(t("popup:action.replace")).closest("button")!;
    const copy = view.getByText(t("popup:action.copy")).closest("button")!;
    expect(replace.className).toContain("luna-btn--primary");
    expect(copy.className).toContain("luna-btn--secondary");
    cleanup();
    const solo = render(withI18n(createElement(ResultActionBar, { ...props, showReplace: false })));
    expect(solo.getByText(t("popup:action.copy")).closest("button")!.className).toContain("luna-btn--primary");
  });

  it("没翻成是因为缺翻译模型：给去登录与下载；只缺对话模型不算", async () => {
    setCommandReply("listSettings", { status: "ok", data: [] });
    const slot = { ...createPopupSlot(1, "to_en"), status: "failed" as const, failureCode: "MODEL_MISSING", message: "没有模型" };
    const props = { presets: PRESETS, slot, onCopy: vi.fn(), onPresetChange: vi.fn(), onRegenerate: vi.fn(), onOutputChange: vi.fn(), onReplace: vi.fn(), onSaveNote: vi.fn(), showReplace: false };
    for (const [missing, shown] of [["translate", true], ["chat", false]] as const) {
      setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing: [missing] }) });
      await refreshComputeStatus();
      const view = render(withI18n(createElement(PopupResultSlot, props)));
      expect(view.queryByRole("button", { name: t("common:failure.action.sign_in") }) !== null).toBe(shown);
      expect(view.queryByRole("button", { name: t("common:failure.action.download_model") }) !== null).toBe(shown);
      cleanup();
    }
  });
});
