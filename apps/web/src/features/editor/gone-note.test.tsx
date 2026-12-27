// @vitest-environment happy-dom
/** 正在看的笔记在别处被删了（PRD-21-030）：给一颗「恢复这篇」，没改过字也能恢复；不能写的时候没有这颗按钮。 */

import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { FILE, mountNoteEditor } from "../../app/mount-note-editor";
import i18n from "../../i18n/i18n";

afterEach(cleanup);

const restore = () => screen.queryByRole("button", { name: i18n.t("web:note.restore") });

async function deletedElsewhere(readOnly: string | null) {
  const mounted = mountNoteEditor("正文", {
    props: { readOnly },
    reply: { head: () => null, save: (args) => ({ kind: "saved", file_id: FILE.file_id, path: FILE.path, rev: 3, ...args }) },
  });
  await screen.findByRole("heading", { level: 1 });
  await act(async () => mounted.registry.remoteChanged([FILE.file_id]));
  expect((await screen.findByTestId("gone-banner")).textContent).toContain(i18n.t("web:note.gone"));
  return mounted;
}

it("点「恢复这篇」：以看到的这一版存回去，提示收走", async () => {
  const { call } = await deletedElsewhere(null);
  fireEvent.click(restore()!);
  await waitFor(() => expect(screen.queryByTestId("gone-banner")).toBeNull());
  expect(call.mock.calls.filter(([cmd]) => cmd === "save").map(([, args]) => args)).toMatchObject([{ file_id: FILE.file_id, base_rev: 1, text: "正文" }]);
});

it("只读：只说明，没有按钮", async () => {
  await deletedElsewhere("sync_read_only");
  expect(restore()).toBeNull();
});
