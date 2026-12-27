// @vitest-environment happy-dom
/** 回答只有一个「存为笔记」（PRD-16-010）：有没有引用笔记都是它，存什么由 Rust 决定。 */
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    onmessage: (event: unknown) => void = () => {};
  },
}));

import { ConfirmHost } from "../../components/ConfirmHost";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { PromptHost } from "../../components/PromptHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { ChatPanel } from "./ChatPanel";

const SOURCE = {
  index: 1,
  path: "会议/供应商.md",
  title: "供应商会议",
  note_type: "note",
  source_material: false,
  draft: false,
  snippet: "3 月交付",
  page: null,
  anchor: { heading_path: [], quote: "3 月交付", prefix: "" },
};
const message = (role: "user" | "assistant", content: string, extra: Record<string, unknown> = {}) => ({
  role,
  content,
  sources: [],
  answer_meta: null,
  ...extra,
});

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("listChatPresets", []);
  setCommandReply("listModels", { status: "ok", data: [] });
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("vaultSpaces", { status: "ok", data: { spaces: [], current: null } });
  setCommandReply("computeStatus", { status: "error", error: "" });
  setCommandReply("chatHistoryList", { status: "error", error: "" });
  setCommandReply("chatPrefillTake", { status: "ok", data: null });
  setCommandReply("chatAttach", {
    status: "ok",
    data: {
      scope: "panel",
      messages: [
        message("user", "什么时候交付？"),
        message("assistant", "3 月交付。", {
          sources: [SOURCE],
          answer_meta: {
            segments: [{ kind: "knowledge_evidence", markdown: "3 月交付。" }],
            sources: [SOURCE],
            grounding_outcome: "grounded_only",
          },
        }),
        message("user", "你好"),
        message("assistant", "你好！"),
      ],
      busy: false,
      temporary: false,
      preset_id: null,
      note_path: null,
      grounding: true,
      space: null,
    },
  });
  setCommandReply("chatSaveMessageToNote", { status: "ok", data: "Notes/洞见.md" });
});
afterEach(cleanup);

it("引用过笔记的和没引用过的回答，各只有一个「存为笔记」", async () => {
  render(
    withI18n(
      <ContextMenuHost>
        <ConfirmHost>
          <PromptHost>
            <ChatPanel />
          </PromptHost>
        </ConfirmHost>
      </ContextMenuHost>,
    ),
  );
  const answer = async (text: string) => (await screen.findByText(text)).closest("article")!;
  for (const [text, index] of [["3 月交付。", 1], ["你好！", 3]] as const) {
    const more = within(await answer(text)).getByRole("button", { name: t("chat:action.more") });
    // 最后一条下面就是输入框：菜单往上开，才不会被它盖住。
    expect(more.closest("[data-side]")?.getAttribute("data-side")).toBe(text === "你好！" ? "top" : "bottom");
    fireEvent.click(more);
    const saves = screen.getAllByRole("menuitem").filter((item) => /存/.test(item.textContent ?? ""));
    expect(saves.map((item) => item.textContent)).toEqual([t("chat:action.save_message")]);
    await act(async () => {
      fireEvent.click(saves[0]);
    });
    expect(commandMock("chatSaveMessageToNote")).toHaveBeenLastCalledWith("panel", index);
  }
});
