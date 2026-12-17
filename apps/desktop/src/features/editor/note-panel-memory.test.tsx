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
import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { AiResultPanel } from "./AiResultPanel";
import { INITIAL_RESULT, useFloatingMenu, type FloatingMenuResult } from "./use-floating-menu";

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
