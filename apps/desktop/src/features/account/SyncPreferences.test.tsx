// @vitest-environment happy-dom
/**
 * 「同步」一节的「录音怎么同步」（ADR-156）：按注册表声明的选项渲染，改动写回设置，设置变了跟着刷新；
 * 注册表里不可用时不渲染。
 */

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import {
  commandMock,
  emitEvent,
  resetBindingsDouble,
  setCommandReply,
} from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { createSettingSpecFixture } from "../settings/settings-test-fixture";
import { SyncPreferences } from "./SyncPreferences";

const spec = (mode: string, available = true) =>
  createSettingSpecFixture({
    key: "sync.recordings_mode",
    i18n_key: "settings:sync.recordings_mode",
    control: { kind: "select", options: ["on_demand", "full", "off"], style: "dropdown" },
    current_value: { kind: "str", value: mode },
    available,
  });

beforeEach(() => resetBindingsDouble());
afterEach(() => cleanup());

describe("SyncPreferences", () => {
  it("改动写回设置，并随设置变化刷新", async () => {
    setCommandReply("listSettings", { status: "ok", data: [spec("on_demand")] });
    setCommandReply("setSetting", { status: "ok", data: null });
    const view = render(withI18n(<SyncPreferences />));
    const select = (await view.findByRole("combobox", {
      name: t("settings:sync.recordings_mode"),
    })) as HTMLSelectElement;
    expect(select.value).toBe("on_demand");
    expect(view.getByText(t("settings:option.sync.recordings_mode.off"))).toBeTruthy();

    fireEvent.change(select, { target: { value: "full" } });
    expect(commandMock("setSetting")).toHaveBeenCalledWith("sync.recordings_mode", {
      kind: "str",
      value: "full",
    });

    setCommandReply("listSettings", { status: "ok", data: [spec("off")] });
    act(() => emitEvent("settingsChanged", { key: "sync.recordings_mode" }));
    await waitFor(() => expect(select.value).toBe("off"));
  });

  it("这一项不可用时不渲染", async () => {
    setCommandReply("listSettings", { status: "ok", data: [spec("on_demand", false)] });
    const view = render(withI18n(<SyncPreferences />));
    await waitFor(() => expect(commandMock("listSettings")).toHaveBeenCalled());
    expect(view.container.innerHTML).toBe("");
  });
});
