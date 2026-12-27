// @vitest-environment happy-dom
// 笔记 AI 面板的记忆透明行（ADR-185 ⑥）：带不带由 Rust 按动作定（只有 Ask），这里只验渲染与「这次不用」重跑。
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: ((event: unknown) => void) | null = null;
  },
}));

import type { MemoryInfoDto, TranslateEvent } from "../../ipc/bindings";
import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { LibraryNotes } from "../../components/LibraryNotes";
import { AiResultPanel } from "./AiResultPanel";
import { FloatingMenu } from "./FloatingMenu";
import { INITIAL_RESULT } from "@lunarca/editor-core/floating-menu-state";
import { useFloatingMenu, type FloatingMenuResult } from "./use-floating-menu";

const MEMORY: MemoryInfoDto = {
  items: [
    { id: "m1", section: "preference", text: "回复先给结论", source_path: null, handwritten: true, evidence: null },
  ],
  truncated: 0,
  excluded: [],
};

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("submitFloatingMenu", { status: "ok", data: null });
});
afterEach(cleanup);

describe("笔记 AI 面板带上的记忆", () => {
  it("透明行列出带上的条目，「这次不用」交给面板重跑，不给「忘掉」", () => {
    const onSkipMemory = vi.fn();
    const result: FloatingMenuResult = { ...INITIAL_RESULT, status: "done", output: "好", action: "ask", memory: MEMORY };
    const { getByRole, queryByRole } = render(withI18n(
      <AiResultPanel scope="selection" result={result} originalText="原文" candidateIndex={0} candidateCount={1}
        onSelectCandidate={() => {}} routeLabel={null} acceptShortcut="⌘↵" onStop={() => {}} onRetry={() => {}}
        onReject={() => {}} onCopy={() => {}} onSaveNote={() => {}} onLand={() => {}} onFollowUp={() => {}}
        onSavePreset={null} onExplain={async () => ""} onBackground={null} fitTarget={null}
        onSkipMemory={onSkipMemory} />,
    ));
    fireEvent.click(getByRole("button", { name: /已带上 1 条记忆/ }));
    fireEvent.click(getByRole("button", { name: "这次不用「回复先给结论」，重答" }));
    expect(onSkipMemory).toHaveBeenCalledWith("m1");
    expect(queryByRole("button", { name: /忘掉/ })).toBeNull();
  });

  it("没带记忆的一轮不出透明行", () => {
    const result: FloatingMenuResult = { ...INITIAL_RESULT, status: "done", output: "好", action: "summarize" };
    const { container } = render(withI18n(
      <AiResultPanel scope="selection" result={result} originalText="原文" candidateIndex={0} candidateCount={1}
        onSelectCandidate={() => {}} routeLabel={null} acceptShortcut="⌘↵" onStop={() => {}} onRetry={() => {}}
        onReject={() => {}} onCopy={() => {}} onSaveNote={() => {}} onLand={() => {}} onFollowUp={() => {}}
        onSavePreset={null} onExplain={async () => ""} onBackground={null} fitTarget={null}
        onSkipMemory={() => {}} />,
    ));
    expect(container.querySelector(".luna-chat-sources")).toBeNull();
  });

  it("「这次不用」同一请求带上排除的条目再提交一次", async () => {
    const { result } = renderHook(() => useFloatingMenu());
    await act(() => result.current.run("选中的话", "ask", { scope: "selection", instruction: "改短" }));
    const channel = commandMock("submitFloatingMenu").mock.calls[0][7] as {
      onmessage: (event: TranslateEvent) => void;
    };
    act(() => {
      channel.onmessage({ kind: "memory", data: MEMORY });
      channel.onmessage({ kind: "done", data: "改好了" });
    });
    expect(result.current.result.memory).toEqual(MEMORY);
    await act(async () => result.current.skipMemory("m1"));
    const again = commandMock("submitFloatingMenu").mock.calls[1];
    expect(again.slice(0, 4)).toEqual(["选中的话", "ask", "selection", "改短"]);
    expect(again[6]).toMatchObject({ excluded_memory: ["m1"] });
  });

  it("追问照旧带上笔记路径：标了「只在本机处理」的笔记，第二轮也不能出去", async () => {
    const { result } = renderHook(() => useFloatingMenu());
    await act(() =>
      result.current.run("选中的话", "optimize", { scope: "selection", noteRel: "Notes/甲.md" }));
    const channel = commandMock("submitFloatingMenu").mock.calls[0][7] as {
      onmessage: (event: TranslateEvent) => void;
    };
    act(() => channel.onmessage({ kind: "done", data: "改好了" }));
    await act(() => result.current.followUp("再短一点"));
    const paths = commandMock("submitFloatingMenu").mock.calls.map((call) => call[4]);
    expect(paths).toEqual(["Notes/甲.md", "Notes/甲.md"]);
  });
});

describe("参考笔记库", () => {
  beforeEach(() => {
    setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture() });
    setCommandReply("floatingPresetsList", { status: "ok", data: [] });
    setCommandReply("appsList", []);
  });

  function openPanel(scope: "selection" | "cursor") {
    return render(withI18n(
      <FloatingMenu aiShortcut="cmd_or_ctrl+j" scope={scope} selectedText="选中的话" context={null}
        anchorBox={{ top: 0, left: 0, bottom: 10, right: 10 }} editorSize={{ width: 800, height: 600 }}
        notePath="Notes/甲.md" contextEnabled={false} onToggleContext={() => {}} onLand={() => {}} onClose={() => {}} />,
    ));
  }

  it("选了一段默认不找，起草默认找；点开关就换过来，随指令一起提交", async () => {
    for (const [scope, toggle, expected] of [
      ["selection", false, false],
      ["selection", true, true],
      ["cursor", false, true],
    ] as const) {
      const { container, getByRole } = openPanel(scope);
      const button = getByRole("button", { name: "参考笔记" });
      if (toggle) fireEvent.click(button);
      expect(button.getAttribute("aria-pressed")).toBe(String(expected));
      const input = container.querySelector<HTMLInputElement>("input")!;
      fireEvent.change(input, { target: { value: "补上预算" } });
      await act(async () => void fireEvent.keyDown(input, { key: "Enter" }));
      expect(commandMock("submitFloatingMenu").mock.lastCall![6]).toMatchObject({ use_library: expected });
      cleanup();
    }
  });

  it("用了哪几篇按篇列出；没找到、检索出错各说各的", () => {
    const note = { path: "会议/立项.md", title: "立项" };
    const { getByRole, getAllByText, rerender } = render(
      withI18n(<LibraryNotes library={{ sources: [note, note], failed: false }} />),
    );
    fireEvent.click(getByRole("button", { name: /参考了 1 篇笔记/ }));
    expect(getAllByText("立项")).toHaveLength(1);
    rerender(withI18n(<LibraryNotes library={{ sources: [], failed: false }} />));
    expect(getByRole("button", { name: "没找到相关笔记" })).toHaveProperty("disabled", true);
    rerender(withI18n(<LibraryNotes library={{ sources: [], failed: true }} />));
    expect(getByRole("button", { name: /没用上笔记/ })).toBeTruthy();
  });
});
