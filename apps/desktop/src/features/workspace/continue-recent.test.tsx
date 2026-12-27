// @vitest-environment happy-dom
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ContinueRecent } from "./ContinueRecent";
import { QuickNotesLink, SidebarBottom, SidebarTop } from "./SidebarLinks";
import { locationFor } from "./workspace-ia";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

const entry = (path: string) => ({ path, title: path.replace(/^.*\/|\.md$/g, ""), aliases: [], pinyin: [] });

it("最近几篇按次序列出，已不在库里的跳过，点了就打开", async () => {
  setCommandReply("quickSwitcher", {
    status: "ok",
    data: { entries: ["a.md", "b.md", "c.md", "d.md"].map(entry), recent: ["d.md", "没了.md", "b.md", "a.md", "c.md"] },
  });
  const onOpen = vi.fn();
  const view = render(withI18n(<ContinueRecent revision={0} onOpen={onOpen} />));
  await waitFor(() => expect(view.getAllByRole("button").map((button) => button.textContent)).toEqual(["d", "b", "a"]));
  fireEvent.click(view.getByText("b"));
  expect(onOpen).toHaveBeenCalledWith("b.md");
});

it("没有最近打开过的就什么都不画", async () => {
  setCommandReply("quickSwitcher", { status: "ok", data: { entries: [], recent: [] } });
  const view = render(withI18n(<ContinueRecent revision={0} onOpen={() => {}} />));
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(view.container.textContent).toBe("");
});

it("速记带未处理数，回收站在底下；进了速记顶上是回去的路", () => {
  const onGo = vi.fn();
  const onOpen = vi.fn();
  const view = render(
    withI18n(
      <>
        <SidebarTop location={locationFor("notes")} onGo={onGo} />
        <QuickNotesLink drafts={3} onOpen={onOpen} />
        <SidebarBottom location={locationFor("notes")} onGo={onGo} />
      </>,
    ),
  );
  const label = t("workspace:nav.quickNotes");
  fireEvent.click(view.getByRole("button", { name: t("workspace:draft.navPending", { label, count: 3 }) }));
  fireEvent.click(view.getByText(t("workspace:nav.trash")));
  expect(onOpen).toHaveBeenCalledTimes(1);
  expect(onGo.mock.calls).toEqual([["trash"]]);

  view.rerender(withI18n(<SidebarTop location={locationFor("quick_notes")} onGo={onGo} />));
  fireEvent.click(view.getByText(t("workspace:nav.notes")));
  expect(onGo).toHaveBeenLastCalledWith("notes");
  view.rerender(withI18n(<SidebarTop location={locationFor("recordings")} onGo={onGo} />));
  expect(view.container.textContent).toBe("");
});
