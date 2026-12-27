// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import { VaultSwitcher } from "./VaultPicker";

afterEach(cleanup);

it("换库菜单只列网页上打得开的库，当前的打勾；点别的库才换", () => {
  const onSwitch = vi.fn();
  render(
    <VaultSwitcher
      vaults={[
        { id: "a", name: "工作", locked_reason: null },
        { id: "b", name: "生活", locked_reason: null },
        { id: "c", name: null, locked_reason: "vault_locked" },
      ]}
      currentId="a"
      currentName="工作"
      onSwitch={onSwitch}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: new RegExp(i18n.t("vaults.switch")) }));
  const items = screen.getAllByRole("menuitemcheckbox");
  expect(items.map((item) => [item.textContent, item.getAttribute("aria-checked")])).toEqual([
    ["工工作", "true"],
    ["生生活", "false"],
  ]);
  fireEvent.click(items[0]!);
  expect(onSwitch).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: new RegExp(i18n.t("vaults.switch")) }));
  fireEvent.click(screen.getAllByRole("menuitemcheckbox")[1]!);
  expect(onSwitch).toHaveBeenCalledWith({ id: "b", name: "生活", locked_reason: null });
});
