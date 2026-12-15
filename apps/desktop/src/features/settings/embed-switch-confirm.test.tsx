// @vitest-environment happy-dom
/**
 * 换嵌入模型前如实陈述代价：重建多少篇、正文会不会离开本机。数字与判定来自 Rust
 * （`embed_switch_impact`），这里守的是「有代价就先问、问了说不就不换、别的槽位不问」。
 */

import { createElement, type ReactElement } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";

const confirmMock = vi.fn<(options: unknown) => Promise<boolean>>();
vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("../../components/ConfirmHost", () => ({ useConfirm: () => confirmMock }));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ModelAssignmentDto } from "../../ipc/bindings";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { SlotRow } from "./ModelManagementPanel";

function slot(name: string): ModelAssignmentDto {
  return {
    slot: name,
    setting_key: `ai.assignment.${name}`,
    source: "configured",
    readiness: "ready",
    configured_target: "bge-m3-q8_0-gguf",
    effective_target: "bge-m3-q8_0-gguf",
    effective_name: "BGE-M3",
    required_capability: "embed",
    selection_mode: "model",
    follow_is_server_managed: false,
    server_gate: null,
    candidates: [
      { target_id: "bge-m3-q8_0-gguf", name: "BGE-M3", location: "device" },
      { target_id: "service:bge-m3", name: "", location: "server" },
    ],
  };
}

function mount(name: string) {
  const assign = vi.fn(() => Promise.resolve(true));
  const view = render(
    withI18n(
      createElement(SlotRow, {
        assignment: slot(name),
        assign,
        clearAssignment: () => Promise.resolve(true),
      }),
    ),
  );
  const select = view.container.querySelector("select") as HTMLSelectElement;
  return { assign, select };
}

beforeEach(() => {
  resetBindingsDouble();
  confirmMock.mockReset();
});
afterEach(cleanup);

it("换到服务端：先问，说清重建篇数与外发；说不就不换", async () => {
  setCommandReply("embedSwitchImpact", { status: "ok", data: { rebuild_notes: 40, leaves_device: true } });
  confirmMock.mockResolvedValue(false);
  const { assign, select } = mount("default_embedding");
  fireEvent.change(select, { target: { value: "service:bge-m3" } });
  await waitFor(() => expect(confirmMock).toHaveBeenCalledTimes(1));
  expect(commandMock("embedSwitchImpact")).toHaveBeenCalledWith("service:bge-m3");
  const host = document.createElement("div");
  const { content } = confirmMock.mock.calls[0][0] as { content: ReactElement };
  render(withI18n(content), { container: host });
  expect(host.textContent).toContain("40");
  expect(host.querySelectorAll("p")).toHaveLength(2);
  expect(assign).not.toHaveBeenCalled();
});

it("确认后才换", async () => {
  setCommandReply("embedSwitchImpact", { status: "ok", data: { rebuild_notes: 40, leaves_device: false } });
  confirmMock.mockResolvedValue(true);
  const { assign, select } = mount("default_embedding");
  fireEvent.change(select, { target: { value: "service:bge-m3" } });
  await waitFor(() => expect(assign).toHaveBeenCalledWith("default_embedding", "service:bge-m3"));
});

it("没有代价不打扰；别的槽位根本不查", async () => {
  setCommandReply("embedSwitchImpact", { status: "ok", data: { rebuild_notes: 0, leaves_device: false } });
  const embed = mount("default_embedding");
  fireEvent.change(embed.select, { target: { value: "service:bge-m3" } });
  await waitFor(() => expect(embed.assign).toHaveBeenCalledTimes(1));
  cleanup();
  const chat = mount("default_llm");
  fireEvent.change(chat.select, { target: { value: "service:bge-m3" } });
  await waitFor(() => expect(chat.assign).toHaveBeenCalledTimes(1));
  expect(confirmMock).not.toHaveBeenCalled();
  expect(commandMock("embedSwitchImpact")).toHaveBeenCalledTimes(1);
});
