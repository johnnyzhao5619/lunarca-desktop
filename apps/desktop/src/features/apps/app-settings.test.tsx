// @vitest-environment happy-dom
/** 应用详情页的「设置」一节：只列注册表声明归它的键；一项都没有就不出这一节。 */
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { createSettingSpecFixture } from "../settings/settings-test-fixture";
import { AppSettings } from "./AppSettings";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("只列归这个应用的设置", async () => {
  setCommandReply("shortcutDiagnostics", { status: "ok", data: [] });
  setCommandReply("listSettings", {
    status: "ok",
    data: [
      createSettingSpecFixture({
        key: "diarize.cluster_threshold",
        i18n_key: "settings:diarize.cluster_threshold",
        surface: { kind: "in_place", place: "creator", route: null },
      }),
      createSettingSpecFixture(),
    ],
  });
  const host = (app: string) =>
    withI18n(<ConfirmHost><ContextMenuHost><AppSettings app={app} /></ContextMenuHost></ConfirmHost>);
  const view = render(host("creator"));
  await act(async () => {});
  expect(screen.getByRole("heading", { name: t("workspace:apps.settings") })).toBeTruthy();
  expect(screen.getAllByRole("switch")).toHaveLength(1);
  expect(screen.getByText(t("settings:diarize.cluster_threshold"))).toBeTruthy();

  view.rerender(host("calendar"));
  expect(screen.queryByRole("heading", { name: t("workspace:apps.settings") })).toBeNull();
});
