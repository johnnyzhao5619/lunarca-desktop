// @vitest-environment happy-dom
/** 使用现场改设置（`InPlaceSetting`）与 `tools://` 弹窗：写回哪个键、写不进去怎么说、打开的是哪一件。 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { EmbedPreflightDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { TOOLS, toolOfRoute, toolRoute } from "../../lib/tool-routes";
import { InPlaceSetting } from "./InPlaceSetting";
import { ToolDialog } from "./ToolDialog";
import { createSettingSpecFixture } from "./settings-test-fixture";

const ok = (data: unknown) => ({ status: "ok", data });
const flush = () => act(async () => {});

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

describe("InPlaceSetting", () => {
  it("改动写回那个键；写不进去时就地说原因", async () => {
    setCommandReply(
      "listSettings",
      ok([
        createSettingSpecFixture({
          key: "vault.trash_retention_days",
          i18n_key: "settings:vault.trash_retention_days",
          surface: { kind: "in_place", place: "trash", route: null },
          control: { kind: "number", min: 0, max: 365, step: 1, unit: "none", style: "stepper" },
          current_value: { kind: "int", value: 30 },
        }),
      ]),
    );
    setCommandReply("setSetting", { status: "error", error: "SETTING_RANGE: x" });
    render(withI18n(<InPlaceSetting settingKey="vault.trash_retention_days" />));
    await flush();
    const input = screen.getByRole("spinbutton");
    fireEvent.change(input, { target: { value: "31" } });
    fireEvent.blur(input);
    await flush();
    expect(commandMock("setSetting")).toHaveBeenCalledWith("vault.trash_retention_days", { kind: "int", value: 31 });
    const alert = screen.getByRole("alert").textContent ?? "";
    expect(alert).toContain("365");
    expect(alert).not.toContain("{{");
  });

  it("注册表里没有的键什么都不渲染", async () => {
    setCommandReply("listSettings", ok([]));
    const { container } = render(withI18n(<InPlaceSetting settingKey="vault.trash_retention_days" />));
    await flush();
    expect(container.innerHTML).toBe("");
  });
});

const PREFLIGHT: EmbedPreflightDto = {
  model: "bge",
  available: true,
  readiness: "ready",
  pending: 12,
  pending_chunks: 40,
  fresh: 0,
  fresh_chunks: 0,
  empty: 0,
  eta_seconds: 90,
  matrix_bytes: 0,
  running: false,
  server_hosted: true,
  server_blocked: false,
  switch_to_local: null,
};

describe("tools:// 弹窗", () => {
  beforeEach(() => setCommandReply("taskEstimate", null));

  it("每一件的路由都认得回来，别的路由不认", () => {
    for (const tool of TOOLS) expect(toolOfRoute(toolRoute(tool))).toBe(tool);
    expect(toolOfRoute("tools://nope")).toBeNull();
    expect(toolOfRoute("settings://ai")).toBeNull();
  });

  it("语义索引：要把正文发到服务端时，发送这件事写在按钮旁，点了才开始", async () => {
    setCommandReply("embedPreflight", ok(PREFLIGHT));
    setCommandReply("embedRebuildStatus", ok(null));
    setCommandReply("embedRebuildStart", ok(null));
    render(withI18n(<ConfirmHost><ToolDialog tool="semantic" onClose={() => {}} /></ConfirmHost>));
    await flush();
    expect(screen.getByRole("dialog", { name: t("settings:semantic.label") })).toBeTruthy();
    expect(document.body.textContent).toContain(t("settings:semantic.serverHint"));
    expect(commandMock("embedRebuildStart")).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: t("settings:semantic.build", { count: 12 }) }));
    await flush();
    expect(commandMock("embedRebuildStart")).toHaveBeenCalledTimes(1);
  });

  it.each([
    [{ state: "subscription" }, () => t("cloud:estimate.from_subscription")],
    [{ state: "insufficient", reason: "quota", on_device: false }, () => t("cloud:estimate.short.quota.title")],
  ] as const)("语义索引：在云端建之前写明约要多少额度（%o）", async (outcome, said) => {
    setCommandReply("embedPreflight", ok(PREFLIGHT));
    setCommandReply("embedRebuildStatus", ok(null));
    setCommandReply("taskEstimate", { amounts: [{ unit: "dimension", dimension: "tokens_in", amount: 15000 }], outcome });
    render(withI18n(<ConfirmHost><ToolDialog tool="semantic" onClose={() => {}} /></ConfirmHost>));
    await flush();
    expect(commandMock("taskEstimate")).toHaveBeenCalledWith({ kind: "build_index" });
    expect(document.body.textContent).toContain("15,000");
    expect(document.body.textContent).toContain(said());
  });

  it.each([0, 12])("语义索引：选了「本机」而索引在云端（还缺 %i 篇），只给「改用本机并重建」并说明原因", async (pending) => {
    const blocked = { ...PREFLIGHT, pending, server_blocked: true, switch_to_local: { notes: 4, eta_seconds: 5 } };
    setCommandReply("embedPreflight", ok(blocked));
    setCommandReply("embedRebuildStatus", ok(null));
    render(withI18n(<ConfirmHost><ToolDialog tool="semantic" onClose={() => {}} /></ConfirmHost>));
    await flush();
    const text = document.body.textContent ?? "";
    expect(text).toContain(t("settings:semantic.serverBlocked"));
    expect(text).not.toContain(t("settings:semantic.standardReady"));
    expect(text).not.toContain(t("settings:semantic.serverHint"));
    expect(text).not.toContain(t("settings:semantic.switchToLocalHint"));
    expect(screen.queryByRole("button", { name: t("settings:semantic.build", { count: pending }) })).toBeNull();
    expect(screen.getByRole("button", { name: t("settings:semantic.switchToLocal") })).toBeTruthy();
  });
});
