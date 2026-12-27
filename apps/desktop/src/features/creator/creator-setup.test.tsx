// @vitest-environment happy-dom
import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { CreatorSetup } from "./CreatorSetup";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

/** 有当前空间时项目建在空间里：这一步写的得是真会用到的那个文件夹（PRD-06-066）。 */
it("「项目放在哪」写的是此刻会用到的文件夹", async () => {
  for (const name of ["creatorChannels", "creatorChannelFavorites"]) setCommandReply(name, { status: "ok", data: [] });
  setCommandReply("noteTypeArchiveDir", { status: "ok", data: "工作/Creator" });
  render(withI18n(<CreatorSetup onDone={() => {}} />));
  expect(await screen.findByText(/工作\/Creator/)).toBeTruthy();
});
