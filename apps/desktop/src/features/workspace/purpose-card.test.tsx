// @vitest-environment happy-dom
/** 空库的用途卡（PRD-06-066、PRD-07-050）：选几个建几个，第一个设为当前空间；可以关掉。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { PromptHost } from "../../components/PromptHost";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { PurposeCard } from "./PurposeCard";

const onError = vi.fn();
const OTHER_START = "别的开始方式";
const say = (key: string, options?: Record<string, unknown>) => t(`workspace:spaces.${key}`, options);
const pick = (name: string) => fireEvent.click(screen.getByRole("button", { name }));

function asks(ask: boolean) {
  setCommandReply("vaultSpaces", { status: "ok", data: { spaces: [], current: null, ask_purpose: ask } });
}

async function mount() {
  render(withI18n(<PromptHost><PurposeCard onError={onError}>{OTHER_START}</PurposeCard></PromptHost>));
  await act(async () => {});
}

beforeEach(() => {
  resetBindingsDouble();
  onError.mockReset();
  asks(true);
});
afterEach(cleanup);

it("后台说不用问就什么都不画", async () => {
  asks(false);
  await mount();
  expect(commandMock("vaultSpaces")).toHaveBeenCalled();
  expect(screen.queryByRole("region")).toBeNull();
  expect(screen.queryByText(OTHER_START)).toBeNull();
});

it("宿主给的开始方式排在卡片里", async () => {
  await mount();
  expect(screen.getByRole("region", { name: say("purpose") }).textContent).toContain(OTHER_START);
});

it("可以多选，也能取消；按卡片上的先后建，自己起的名字排在后面", async () => {
  setCommandReply("addSpaces", { status: "ok", data: { spaces: ["x"], current: "x", ask_purpose: false } });
  await mount();
  expect(screen.getByRole("region", { name: say("purpose") })).toBeTruthy();
  expect(screen.queryByRole("button", { name: say("create", { count: 1 }) }), "没选就没得建").toBeNull();

  pick(say("own"));
  fireEvent.change(await screen.findByRole("textbox"), { target: { value: "读书会" } });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: say("addConfirm") }));
  });
  pick(say("preset.study"));
  pick(say("preset.personal"));
  pick(say("preset.work"));
  pick(say("preset.study"));
  expect(screen.getByRole("button", { name: say("preset.work") }).getAttribute("aria-pressed")).toBe("true");
  expect(screen.getByRole("button", { name: say("preset.study") }).getAttribute("aria-pressed")).toBe("false");
  expect(commandMock("addSpaces"), "点「建」之前什么都不建").not.toHaveBeenCalled();

  pick(say("create", { count: 3 }));
  await waitFor(() => expect(screen.queryByRole("region")).toBeNull());
  expect(commandMock("addSpaces")).toHaveBeenCalledWith([say("preset.work"), say("preset.personal"), "读书会"], true);
});

it("建不成时说原因，选好的还在", async () => {
  setCommandReply("addSpaces", { status: "error", error: "SPACE_TYPE_FOLDER: 换一个" });
  await mount();
  pick(say("preset.work"));
  pick(say("create", { count: 1 }));
  await waitFor(() => expect(onError).toHaveBeenCalledWith("换一个"));
  expect(screen.getByRole("button", { name: say("preset.work") }).getAttribute("aria-pressed")).toBe("true");
});

it("关掉就不再出现", async () => {
  setCommandReply("stopAskingPurpose", { status: "ok", data: { spaces: [], current: null, ask_purpose: false } });
  await mount();
  pick(say("dismiss"));
  await waitFor(() => expect(screen.queryByRole("region")).toBeNull());
  expect(commandMock("stopAskingPurpose")).toHaveBeenCalledTimes(1);
});
