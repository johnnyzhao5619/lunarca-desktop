// @vitest-environment happy-dom
/** 混排清单默认只列当前空间，可换成整个库（PRD-06-066）。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../ipc/bindings", () => import("../ipc/bindings-test-double"));

import { ContextMenuHost } from "./ContextMenuHost";
import { resetBindingsDouble } from "../ipc/bindings-test-double";
import { t, withI18n } from "../i18n/i18n-test-fixture";
import { ListScopeChip, ShowWholeLibrary, useListScope } from "./ListScope";

afterEach(cleanup);
beforeEach(resetBindingsDouble);

const WHOLE = t("workspace:spaces.whole");
const rest = (count: number) => t("workspace:spaces.rest", { count });

function Host({ current, hidden = 0 }: { current: string | null; hidden?: number }) {
  const scope = useListScope(current);
  return (
    <ContextMenuHost>
      <ListScopeChip scope={scope} />
      <output>{String(scope.space)}</output>
      <ShowWholeLibrary scope={scope} hidden={hidden} />
    </ContextMenuHost>
  );
}
const listed = () => screen.getByRole("status").textContent;

it("没有当前空间：列整个库，不出现空间名", () => {
  render(withI18n(<Host current={null} hidden={3} />));
  expect(listed()).toBe("null");
  expect(screen.queryAllByRole("button")).toEqual([]);
});

it("默认只列当前空间；点空间名能换成整个库，也能换回来", async () => {
  render(withI18n(<Host current="工作" />));
  expect(listed()).toBe("工作");
  fireEvent.click(screen.getByRole("button", { name: "工作" }));
  const items = await screen.findAllByRole("menuitemcheckbox");
  expect(items.map((item) => [item.textContent, item.getAttribute("aria-checked")])).toEqual([
    [t("workspace:spaces.here"), "true"],
    [WHOLE, "false"],
  ]);
  fireEvent.click(items[1]!);
  expect(listed()).toBe("null");
  fireEvent.click(screen.getByRole("button", { name: WHOLE }));
  fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: t("workspace:spaces.here") }));
  expect(listed()).toBe("工作");
});

it("末尾写明还有几条没列，点了换成整个库；一条都没藏就不出现", () => {
  const { rerender } = render(withI18n(<Host current="工作" />));
  expect(screen.getAllByRole("button")).toHaveLength(1);
  rerender(withI18n(<Host current="工作" hidden={7} />));
  fireEvent.click(screen.getByRole("button", { name: rest(7) }));
  expect(listed()).toBe("null");
  expect(screen.queryByRole("button", { name: rest(7) })).toBeNull();
});

it("换了当前空间就回到只列当前空间", () => {
  const { rerender } = render(withI18n(<Host current="工作" hidden={7} />));
  fireEvent.click(screen.getByRole("button", { name: rest(7) }));
  rerender(withI18n(<Host current="个人" />));
  expect(listed()).toBe("个人");
});
