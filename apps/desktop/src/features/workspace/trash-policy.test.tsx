// @vitest-environment happy-dom
/** 回收站页头只有一项设置：留多久。删到哪不再是设置（PRD-06-009）；空着时不摆搜索与清空。 */
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { createSettingSpecFixture } from "../settings/settings-test-fixture";
import { TrashView } from "./TrashView";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("保留多久就在这一页定", async () => {
  const key = "vault.trash_retention_days";
  setCommandReply("listSettings", {
    status: "ok",
    data: [createSettingSpecFixture({ key, i18n_key: `settings:${key}` })],
  });
  render(
    withI18n(
      <ConfirmHost>
        <ContextMenuHost>
          <TrashView entries={[]} onRestored={vi.fn()} onChanged={vi.fn()} onStatus={vi.fn()} />
        </ContextMenuHost>
      </ConfirmHost>,
    ),
  );
  await act(async () => {});
  expect(
    [...document.querySelectorAll("[data-setting-key]")].map((node) => node.getAttribute("data-setting-key")),
  ).toEqual([key]);
  expect(screen.queryByRole("searchbox")).toBeNull();
  expect(document.querySelector(".luna-trash__query, .luna-trash__purge-all")).toBeNull();
});
