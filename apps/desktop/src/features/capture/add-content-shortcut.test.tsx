// @vitest-environment happy-dom
/** 「新建」菜单里的快捷键只照 Rust 给的画：给了才有一枚键帽，没给的行一枚都没有（ADR-095 ⑤）。 */

import { afterEach, expect, it, vi } from "vitest";
import { cleanup, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { AddContentPopover } from "./AddContentPopover";
import type { CreateActionContext } from "./create-actions";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

it("只有带快捷键的那一行显示键帽", async () => {
  const available = { kind: "available" };
  setCommandReply("appsList", []);
  setCommandReply("createActionStates", {
    status: "ok",
    data: {
      revision: 1,
      actions: [
        { id: "text_quick_note", state: available, shortcut: null },
        { id: "start_recording", state: available, shortcut: "cmd_or_ctrl+shift+r" },
      ],
    },
  });
  const view = render(withI18n(<AddContentPopover onClose={() => {}} context={{} as CreateActionContext} tools={[]} />));
  await waitFor(() => expect(view.container.querySelectorAll("kbd")).toHaveLength(1));
  const key = view.container.querySelector("kbd");
  expect(key?.textContent).toBe(formatShortcut("cmd_or_ctrl+shift+r"));
  expect(key?.closest("li")).toBe(view.container.querySelectorAll("li")[1]);
});
