// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "../../i18n/i18n";
import type { WorkerClient } from "../../worker/worker-client";
import { NoteReader } from "./NoteReader";

afterEach(cleanup);

it("recovers from a failed image fetch or decode and releases superseded blobs", async () => {
  const load = vi.fn().mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce("blob:broken").mockResolvedValueOnce("blob:ready");
  const release = vi.fn().mockResolvedValue(null);
  const client = { call: (cmd: string, args: unknown) => cmd === "asset_url" ? load(args) : release(args) } as WorkerClient;
  const file = { file_id: "id", path: "image.png", name: "image.png", size: 10, mtime_ms: null };
  const view = render(<NoteReader file={file} client={client} revision={0} />);
  expect((await screen.findByRole("alert")).textContent).toContain("image.png");
  expect(screen.getByRole("button", { name: i18n.t("reader.download") })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("common.retry") }));
  fireEvent.error(await screen.findByAltText("image.png"));
  await screen.findByRole("alert");
  fireEvent.click(screen.getByRole("button", { name: i18n.t("common.retry") }));
  expect((await screen.findByAltText("image.png")).getAttribute("src")).toBe("blob:ready");
  expect(release).toHaveBeenCalledWith({ url: "blob:broken" });
  view.unmount();
  expect(release).toHaveBeenCalledWith({ url: "blob:ready" });
});
