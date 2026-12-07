// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import type { WorkerClient } from "../../worker/worker-client";
import { DialogHost } from "../dialog/DialogHost";
import { UnsavedNotice } from "../session/UnsavedNotice";
import { Sidebar } from "./Sidebar";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("标题查询失败时能重试原查询，成功后才显示空结果", async () => {
  const titles = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValueOnce([]);
  const call = (cmd: string, args: object) => cmd === "search_titles"
    ? titles(args)
    : Promise.resolve({ state: "none", done: 0, total: 0 });
  render(<Sidebar client={{ call } as WorkerClient} tree={[]} recent={[]} selectedId={null} selectedPath={null}
    onSelect={vi.fn()} canCreate onNewNote={vi.fn()} onNewFolder={vi.fn()} onRestored={vi.fn()} />);
  fireEvent.change(screen.getByRole("searchbox"), { target: { value: "test" } });
  expect((await screen.findByRole("alert")).textContent).toBe(i18n.t("search.failed"));
  expect(screen.queryByText(i18n.t("search.empty"))).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("common.retry") }));
  await screen.findByText(i18n.t("search.empty"));
  expect(titles.mock.calls).toEqual([[{ query: "test" }], [{ query: "test" }]]);
});

it("被拒绝的复制可重试，未带走的草稿需确认放弃", async () => {
  const next = vi.fn();
  const clipboard = vi.spyOn(navigator.clipboard, "writeText").mockRejectedValueOnce(new Error("denied")).mockResolvedValue(undefined);
  render(<DialogHost><UnsavedNotice drafts={[
    { file_id: "a", path: "a.md", base_rev: 1, saved_text: "", text: "draft body" },
  ]} locked onContinue={next} /></DialogHost>);
  const copy = screen.getByRole("button", { name: i18n.t("unsaved.copy") });
  fireEvent.click(copy);
  await screen.findByRole("alert");
  expect(screen.queryByText("draft body")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("unsaved.continueLocked") }));
  await screen.findByRole("alertdialog");
  fireEvent.click(screen.getByRole("button", { name: i18n.t("common.cancel") }));
  expect(next).not.toHaveBeenCalled();
  fireEvent.click(copy);
  await screen.findByRole("button", { name: i18n.t("unsaved.copied") });
  expect(clipboard).toHaveBeenCalledWith("draft body");
  fireEvent.click(screen.getByRole("button", { name: i18n.t("unsaved.continueLocked") }));
  expect(next).toHaveBeenCalledOnce();
});
