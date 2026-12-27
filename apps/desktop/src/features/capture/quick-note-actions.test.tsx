// @vitest-environment happy-dom
/** 速记主区的「整理」栏：图钉把这一篇钉到桌面，再点取消（PRD-06-058 F）。 */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { ConfirmHost } from "../../components/ConfirmHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { QuickNoteActions } from "./QuickNoteActions";

const PATH = "QuickNotes/给老王回电话.md";
const onStatus = vi.fn();

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("processingQueueSnapshot", []);
  onStatus.mockReset();
});
afterEach(cleanup);

async function mount(pinned: boolean) {
  render(
    withI18n(
      <ConfirmHost>
        <QuickNoteActions
          path={PATH}
          pinned={pinned}
          onSettle={vi.fn()}
          onOpenNote={vi.fn()}
          onOpenInNotes={vi.fn()}
          onDelete={vi.fn()}
          onStatus={onStatus}
        />
      </ConfirmHost>,
    ),
  );
  await act(async () => {});
}

const press = (key: string) => act(async () => void fireEvent.click(screen.getByRole("button", { name: t(key) })));

it("没钉的点一下钉到桌面，钉着的再点一下取消", async () => {
  setCommandReply("desktopNotePin", { status: "ok", data: null });
  setCommandReply("desktopNoteUnpin", { status: "ok", data: null });
  await mount(false);
  await press("workspace:desktopNote.pin");
  expect(commandMock("desktopNotePin")).toHaveBeenCalledWith(PATH);
  expect(commandMock("desktopNoteUnpin")).not.toHaveBeenCalled();
  cleanup();

  await mount(true);
  await press("workspace:desktopNote.unpin");
  expect(commandMock("desktopNoteUnpin")).toHaveBeenCalledWith(PATH);
  expect(onStatus).not.toHaveBeenCalled();
});

it("钉不上：把原因放进状态栏", async () => {
  setCommandReply("desktopNotePin", { status: "error", error: "WINDOW_FAILED: 窗口没有打开" });
  await mount(false);
  await press("workspace:desktopNote.pin");
  expect(onStatus).toHaveBeenCalledWith("窗口没有打开");
});
