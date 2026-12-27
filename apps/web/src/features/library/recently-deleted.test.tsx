// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import type { DeletedItem } from "../../worker/protocol";
import type { WorkerClient } from "../../worker/worker-client";
import { RecentlyDeleted } from "./RecentlyDeleted";

afterEach(cleanup);

const item = (file_id: string, path: string | null, name: string | null): DeletedItem => ({
  file_id, rev: 2, last_rev: 1, path, name, deleted_at: "2026-12-20T10:00:00Z", restorable: true,
});

it("一行是不带 .md 的名字与原文件夹；名字读不出的收进最底下一个折叠项，仍能恢复", async () => {
  const items = [item("a", "写作/回收.md", "回收.md"), item("b", null, null), item("c", null, null)];
  const call = vi.fn((cmd: string) =>
    cmd === "deleted" ? Promise.resolve({ items, next_cursor: null }) : Promise.resolve({ file_id: "b", path: "x.md" }),
  );
  render(<RecentlyDeleted client={{ call } as unknown as WorkerClient} canRestore onRestored={vi.fn()} />);

  const named = (await screen.findByText("回收")).closest("li")!;
  expect(named.getAttribute("title")).toBe("写作/回收.md");
  expect(within(named).getByText("写作")).toBeTruthy();

  const group = screen.getByText(i18n.t("trash.unreadableGroup", { count: 2 })).closest("details")!;
  const hidden = within(group).getAllByRole("listitem", { hidden: true });
  expect(hidden).toHaveLength(2);
  fireEvent.click(within(hidden[0]).getByRole("button", { name: i18n.t("trash.restore"), hidden: true }));
  expect(call).toHaveBeenCalledWith("undelete", { file_id: "b", rev: 2, last_rev: 1 });
});
