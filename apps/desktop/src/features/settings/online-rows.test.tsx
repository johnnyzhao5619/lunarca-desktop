// @vitest-environment happy-dom
/** 「现在会联网的」（PRD-09-021、PRD-19-048）：连着 YouTube 频道时这里要说，并带去能断开它的那一页。 */
import { createElement } from "react";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { settleYouTube } from "../../hooks/use-youtube";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import type { YouTubeStatus } from "../../ipc/bindings";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { NAVIGATE_EVENT } from "../../lib/navigate";
import { OnlineRows } from "./OnlineRows";

beforeEach(resetBindingsDouble);
afterEach(cleanup);

async function show(status: YouTubeStatus | null) {
  setCommandReply("youtubeStatus", status);
  await settleYouTube();
  render(withI18n(createElement(OnlineRows)));
  await act(async () => {});
}
const row = () => screen.queryByText(t("settings:online.youtube.title"));

it("没连 YouTube 就不提它", async () => {
  await show(null);
  expect(screen.getByText(t("settings:online.ai.title"))).toBeTruthy();
  expect(row()).toBeNull();
});

it("连着时列出来，「更改」去「我的频道」", async () => {
  await show({ connected: true, strict_local: false, channel: null, due: false } as YouTubeStatus);
  expect(row()).not.toBeNull();
  expect(screen.getByText(t("settings:online.youtube.on"))).toBeTruthy();
  const went = vi.fn();
  const onNavigate = (event: Event) => {
    event.preventDefault();
    went((event as CustomEvent).detail);
  };
  window.addEventListener(NAVIGATE_EVENT, onNavigate);
  const name = t("settings:online.change_named", { name: t("settings:online.youtube.title") });
  screen.getByRole("button", { name }).click();
  window.removeEventListener(NAVIGATE_EVENT, onNavigate);
  expect(went).toHaveBeenCalledWith("creator://channel");
});
