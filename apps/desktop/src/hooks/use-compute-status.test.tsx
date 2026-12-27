// @vitest-environment happy-dom
// 「AI 在哪跑」快照跟着引擎状态走：停了、又起来了，界面都要自己换说法，不等人重进页面。
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commandMock, emitEvent, listenerCount, resetBindingsDouble, setCommandReply } from "../ipc/bindings-test-double";

vi.mock("../ipc/bindings", () => import("../ipc/bindings-test-double"));

import { useComputeStatus } from "./use-compute-status";

beforeEach(resetBindingsDouble);
afterEach(() => vi.clearAllMocks());

it.each(["settingsChanged", "accountChanged", "computeChanged", "localEngineChanged"])("%s 到达后重取", async (event) => {
  setCommandReply("computeStatus", { status: "ok", data: { location: "on_device" } });
  const { result, unmount } = renderHook(() => useComputeStatus());
  await waitFor(() => expect(result.current).toEqual({ location: "on_device" }));

  setCommandReply("computeStatus", { status: "ok", data: { location: "strict_local" } });
  act(() => emitEvent(event, {}));
  await waitFor(() => expect(result.current).toEqual({ location: "strict_local" }));
  expect(commandMock("computeStatus")).toHaveBeenCalledTimes(2);

  unmount();
  await waitFor(() => expect(listenerCount(event)).toBe(0));
});
