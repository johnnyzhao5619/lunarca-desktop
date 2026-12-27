// @vitest-environment happy-dom
/**
 * 设置主区（ADR-130）：普通行就地可改；搬到现场的只指路；折在页底的，深链一到就展开；
 * 没有说明文案的键就没有那一句。
 */
import { createElement } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { commandMock, resetBindingsDouble } from "../../ipc/bindings-test-double";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { SettingsView } from "./SettingsView";
import type { SettingsController } from "./use-settings-controller";
import { createSettingSpecFixture, createSettingsControllerFixture } from "./settings-test-fixture";

beforeEach(resetBindingsDouble);
afterEach(cleanup);

const vaultRoot = createSettingSpecFixture({
  key: "knowledge.auto_organize",
  page: "notes",
  section: "vault",
  i18n_key: "settings:knowledge.auto_organize",
  desc_i18n_key: "settings:knowledge.auto_organize_desc",
});
const notesDir = createSettingSpecFixture({
  key: "vault.notes_dir",
  page: "notes",
  section: "advanced",
  folded: true,
  i18n_key: "settings:vault.notes_dir",
  desc_i18n_key: "settings:vault.notes_dir_desc",
});
const typewriter = createSettingSpecFixture({
  key: "editor.typewriter_mode",
  page: null,
  section: null,
  surface: { kind: "in_place", place: "editor", route: "notes://" },
  i18n_key: "settings:editor.typewriter_mode",
  desc_i18n_key: "settings:editor.typewriter_mode_desc",
});

function show(overrides: Partial<SettingsController>, focus: { route: string; nonce: number } | null = null) {
  const controller = createSettingsControllerFixture({
    specs: [vaultRoot, notesDir, typewriter],
    activePage: "notes",
    ...overrides,
  });
  return render(
    withI18n(
      createElement(
        ContextMenuHost,
        null,
        createElement(ConfirmHost, null, createElement(SettingsView, { controller, pagePanels: {}, focus })),
      ),
    ),
  );
}
const row = (key: string) => document.querySelector<HTMLElement>(`[data-setting-key="${key}"]`);

it("折叠节平时不画内容；点开才画", () => {
  show({});
  expect(row("knowledge.auto_organize")).not.toBeNull();
  expect(row("vault.notes_dir")).toBeNull();
  const details = document.querySelector("details")!;
  details.open = true;
  fireEvent(details, new Event("toggle"));
  expect(row("vault.notes_dir")).not.toBeNull();
});

it("深链目标折在页底：自动展开并聚焦到那一行", async () => {
  show({}, { route: "settings://notes/vault.notes_dir", nonce: 1 });
  await waitFor(() => expect(document.activeElement).toBe(row("vault.notes_dir")));
});

it("搜到在现场改的设置：说在哪改并带过去，不画第二个控件", () => {
  show({ query: "editor.typewriter_mode" });
  expect(screen.getByText(t("settings:place.editor"))).toBeTruthy();
  expect(screen.queryByRole("switch")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: t("settings:search.open_panel") }));
  // 没有工作区壳接管导航时，`goTo` 经 Rust 转发。
  expect(commandMock("openWorkspaceRoute")).toHaveBeenCalledWith("notes://");
});

it("没有说明文案的键不显示那一句，也不露出 key", () => {
  show({});
  expect(document.body.textContent).not.toContain("_desc");
});
