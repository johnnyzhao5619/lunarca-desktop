// @vitest-environment happy-dom
/** 换好方案回来点「重新检查」（PRD-21-003 / 060）：不用刷新页面；还没开通、没连上各有说法。 */

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../i18n/i18n";
import { WorkerError } from "../worker/worker-client";
import { PlanRecheck } from "./plan-recheck";

afterEach(cleanup);

const t = (key: string) => i18n.t(`web:${key}`) as string;
const button = () => screen.getByRole<HTMLButtonElement>("button", { name: t("plan.recheck") });

it("检查时置灰转圈；还没开通写「方案还没变」，没连上写原因，再查一次前面的话就收走", async () => {
  let answer: (value: boolean) => void = () => {};
  const check = vi.fn(() => new Promise<boolean>((resolve) => (answer = resolve)));
  render(<PlanRecheck check={check} />);
  fireEvent.click(button());
  expect([button().disabled, button().getAttribute("aria-busy")]).toEqual([true, "true"]);
  await act(async () => answer(false));
  expect(screen.getByRole("status").textContent).toBe(t("plan.unchanged"));

  check.mockRejectedValueOnce(new WorkerError("network_unavailable"));
  await act(async () => void fireEvent.click(button()));
  expect(screen.getByRole("alert").textContent).toBe(t("error.network_unavailable"));
  expect(screen.getByRole("status").textContent).toBe("");

  fireEvent.click(button());
  expect(screen.queryByRole("alert")).toBeNull();
  await act(async () => answer(true));
  expect(screen.getByRole("status").textContent).toBe("");
});
