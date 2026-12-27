// @vitest-environment happy-dom
/** 注册与找回口令的验证码（PRD-21-054）：「重新发送」点一下就重发，60 秒内先不让点；邮箱填错了另有一条路。 */

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import { EmailCodePage, RESEND_WAIT_S } from "./EmailCodePage";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const t = (key: string, options?: Record<string, unknown>) => i18n.t(`web:${key}`, options) as string;
const button = (name: string) => screen.getByRole<HTMLButtonElement>("button", { name });
const codeField = () => screen.getByLabelText<HTMLInputElement>(t("signup.code"));
const pass = (seconds: number) => act(() => vi.advanceTimersByTimeAsync(seconds * 1000));
const click = (name: string) => act(async () => void fireEvent.click(button(name)));

async function atCodeStep(purpose: "signup" | "reset" = "signup") {
  const onStart = vi.fn<(email: string) => Promise<string | null>>().mockResolvedValue(null);
  const onVerify = vi.fn(async () => null);
  render(<EmailCodePage purpose={purpose} onBack={vi.fn()} onStart={onStart} onVerify={onVerify} onComplete={vi.fn(async () => null)} />);
  fireEvent.change(screen.getByLabelText(t("signin.email")), { target: { value: "lin@example.com" } });
  await click(t("signup.sendCode"));
  return { onStart, onVerify };
}

it.each(["signup", "reset"] as const)("%s：发完就在验证码框里；60 秒内不让重发，到点了点一下真的重发", async (purpose) => {
  const { onStart } = await atCodeStep(purpose);
  expect(document.activeElement).toBe(codeField());
  expect(button(t("signup.resendIn", { seconds: RESEND_WAIT_S })).disabled).toBe(true);
  await pass(2);
  expect(button(t("signup.resendIn", { seconds: RESEND_WAIT_S - 2 })).disabled).toBe(true);
  await pass(RESEND_WAIT_S - 2);

  fireEvent.change(codeField(), { target: { value: "123" } });
  await click(t("signup.resend"));
  expect(onStart).toHaveBeenCalledTimes(2);
  expect(onStart).toHaveBeenLastCalledWith("lin@example.com");
  expect(screen.getByRole("status").textContent).toContain(t("signup.codeResent", { email: "lin@example.com" }));
  expect([codeField().value, document.activeElement]).toEqual(["", codeField()]);
  expect(button(t("signup.resendIn", { seconds: RESEND_WAIT_S })).disabled).toBe(true);
});

it("重发被拒绝：写明原因，填到一半的验证码还在，也不改口说发出去了", async () => {
  const { onStart } = await atCodeStep();
  await pass(RESEND_WAIT_S);
  fireEvent.change(codeField(), { target: { value: "123" } });
  onStart.mockResolvedValueOnce(t("error.rate_limited"));
  await click(t("signup.resend"));
  expect(screen.getByRole("alert").textContent).toBe(t("error.rate_limited"));
  expect(codeField().value).toBe("123");
  expect(screen.getByRole("status").textContent).toContain(t("signup.codeSent", { email: "lin@example.com" }));
  expect(button(t("signup.resendIn", { seconds: RESEND_WAIT_S })).disabled).toBe(true);
});

it("没发出去（断网）：不用等，马上能再点", async () => {
  const { onStart } = await atCodeStep();
  await pass(RESEND_WAIT_S);
  onStart.mockResolvedValueOnce(t("error.network_unavailable"));
  await click(t("signup.resend"));
  expect(button(t("signup.resend")).disabled).toBe(false);
});

it("换个邮箱：回到第一步，原来填的还在、光标在框里；换了就能马上发", async () => {
  const { onStart } = await atCodeStep();
  await click(t("signup.changeEmail"));
  const email = screen.getByLabelText<HTMLInputElement>(t("signin.email"));
  expect([email.value, document.activeElement]).toEqual(["lin@example.com", email]);
  fireEvent.change(email, { target: { value: "lin2@example.com" } });
  await click(t("signup.sendCode"));
  expect(onStart).toHaveBeenLastCalledWith("lin2@example.com");
  expect(button(t("signup.resendIn", { seconds: RESEND_WAIT_S })).disabled).toBe(true);
});

it("设口令那一步：写着是哪个邮箱、能换，没有「重新发送」，光标在口令框", async () => {
  await atCodeStep();
  fireEvent.change(codeField(), { target: { value: "123456" } });
  await click(t("signup.verify"));
  expect(document.activeElement).toBe(screen.getByLabelText(t("signup.password")));
  expect(screen.getByText(/lin@example\.com/)).toBeTruthy();
  expect(screen.queryByRole("button", { name: new RegExp(t("signup.resend")) })).toBeNull();
  await click(t("signup.changeEmail"));
  expect(screen.getByLabelText(t("signin.email"))).toBeTruthy();
});
