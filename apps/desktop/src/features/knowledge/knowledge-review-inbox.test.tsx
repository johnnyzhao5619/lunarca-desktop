// @vitest-environment happy-dom
/**
 * 知识库首页「待你看」（PRD-16-059）：判定全在 Rust，这里只验渲染与回传——批量接受只碰低风险
 * 的那几页、原样回传操作 ID 与结果指纹，「不采用」走随库决定，空时整块不出现。
 */

import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { TOPIC_DRAFT_REQUEST_EVENT } from "./topic-draft";
import { KnowledgeReviewInbox, useReviewInbox } from "./KnowledgeReviewInbox";
import { recallApplyUndo } from "./apply-undo-memory";

afterEach(cleanup);
beforeEach(resetBindingsDouble);

function item(text: string, extra: Record<string, unknown> = {}) {
  return {
    action: "append",
    text,
    sources: [{ path: "Notes/周会.md", title: "周会", evidence_index: 0 }],
    transcript_record: false,
    quick_note_record: false,
    low_risk: true,
    related_text: null,
    ...extra,
  };
}

const INBOX = {
  groups: [
    {
      topic_path: "Knowledge/项目甲.md",
      topic_title: "项目甲",
      operation_id: "op-a",
      before_hash: "before-a",
      result_hash: "result-a",
      items: [item("后端改用 PostgreSQL")],
      low_risk: true,
      input_complete: true,
    },
    {
      topic_path: "Knowledge/项目乙.md",
      topic_title: "项目乙",
      operation_id: "op-b",
      before_hash: "before-b",
      result_hash: "result-b",
      items: [item("内测推迟到十二月", { action: "conflict", low_risk: false, related_text: "十月底内测" })],
      low_risk: false,
      input_complete: false,
    },
  ],
  new_topics: [],
  omitted: 0,
};

const onOpenPath = vi.fn();

function Inbox() {
  return createElement(KnowledgeReviewInbox, { review: useReviewInbox(), onOpenPath });
}

function mount() {
  onOpenPath.mockReset();
  return render(withI18n(createElement(Inbox)));
}

describe("KnowledgeReviewInbox", () => {
  it("没有待确认的建议时整块不出现", async () => {
    setCommandReply("knowledgeReviewInbox", { status: "ok", data: { groups: [], new_topics: [], omitted: 0 } });
    const view = mount();
    await vi.waitFor(() => expect(commandMock("knowledgeReviewInbox")).toHaveBeenCalled());
    expect(view.container.textContent).toBe("");
  });

  it("按主题列出每一句与来源；只有动到已有内容的才带标签", async () => {
    const [work, loose] = INBOX.groups;
    setCommandReply("knowledgeReviewInbox", {
      status: "ok",
      data: { ...INBOX, groups: [{ ...work, space: "工作" }, loose] },
    });
    mount();
    expect(await screen.findByText("后端改用 PostgreSQL")).toBeTruthy();
    expect(screen.getByText("内测推迟到十二月")).toBeTruthy();
    // 在空间里的页标出空间名，不在的不标。
    expect(screen.getAllByText("工作").map((badge) => badge.closest("li")!.textContent!.includes("项目甲"))).toEqual([true]);
    expect(screen.queryByText(t("workspace:topicEvidence.action.append"))).toBeNull();
    expect(screen.getByText(t("workspace:topicEvidence.action.conflict"))).toBeTruthy();
    expect(screen.getByText(t("workspace:reviewInbox.partialInput"))).toBeTruthy();
    fireEvent.click(screen.getByText("项目甲"));
    expect(onOpenPath).toHaveBeenCalledWith("Knowledge/项目甲.md");
    fireEvent.click(screen.getAllByText(t("workspace:reviewInbox.from", { title: "周会" }))[0]);
    expect(commandMock("openSealedPlanSource")).toHaveBeenCalledWith("op-a", 0);
  });

  it("「写进主题页」原样回传操作 ID 与结果指纹，并记下撤销凭据", async () => {
    setCommandReply("knowledgeReviewInbox", { status: "ok", data: INBOX });
    setCommandReply("confirmSealedIngestPlan", {
      status: "ok",
      data: { status: "queued", operation_id: "op-a", target_path: "Knowledge/项目甲.md" },
    });
    mount();
    await screen.findByText("后端改用 PostgreSQL");
    // 只有一页低风险：不摆「一次接受几页」，它与那一页自己的按钮是同一件事。
    expect(screen.queryByText(t("workspace:reviewInbox.acceptLowRisk", { count: 1 }))).toBeNull();
    fireEvent.click(screen.getAllByText(t("workspace:reviewInbox.apply"))[0]);
    expect(await screen.findByText(t("workspace:reviewInbox.queued", { count: 1 }))).toBeTruthy();
    expect(commandMock("confirmSealedIngestPlan").mock.calls).toEqual([["op-a", "result-a"]]);
    expect(recallApplyUndo("Knowledge/项目甲.md")).toEqual({ before: "before-a", after: "result-a" });
  });

  it("批量接受只碰低风险的那几页", async () => {
    const third = { ...INBOX.groups[0], topic_title: "项目丙", topic_path: "Knowledge/项目丙.md", operation_id: "op-c", result_hash: "result-c" };
    setCommandReply("knowledgeReviewInbox", {
      status: "ok",
      data: { ...INBOX, groups: [...INBOX.groups, third] },
    });
    setCommandReply("confirmSealedIngestPlan", { status: "ok", data: { status: "queued" } });
    mount();
    fireEvent.click(
      await screen.findByText(t("workspace:reviewInbox.acceptLowRisk", { count: 2 })),
    );
    expect(await screen.findByText(t("workspace:reviewInbox.queued", { count: 2 }))).toBeTruthy();
    expect(commandMock("confirmSealedIngestPlan").mock.calls.map(([id]) => id)).toEqual(["op-a", "op-c"]);
  });

  it("够格新建的主题也在这里：不采用即不再建议，备好了初稿就直接看", async () => {
    const topic = { tag: "发布节奏", space: null, notes: ["a.md"], note_count: 7, draft_items: null };
    setCommandReply("knowledgeReviewInbox", {
      status: "ok",
      data: { groups: [], new_topics: [topic, { ...topic, space: "工作", draft_items: 4 }], omitted: 0 },
    });
    mount();
    // 同一个标签在两个空间是两条建议，各管各的（ADR-195 ⑧）。
    await vi.waitFor(() => expect(screen.getAllByText("发布节奏")).toHaveLength(2));
    // 名字一样，靠空间名分得清是哪一条。
    const rows = screen.getAllByText("发布节奏").map((name) => name.closest("li")!.textContent!.includes("工作"));
    expect(rows).toEqual([false, true]);
    expect(screen.getAllByText(t("workspace:reviewInbox.newTopic", { count: 7 }))).toHaveLength(2);
    const requested = vi.fn();
    window.addEventListener(TOPIC_DRAFT_REQUEST_EVENT, requested, { once: true });
    fireEvent.click(screen.getByText(t("workspace:reviewInbox.viewDraft")));
    expect(requested.mock.calls[0][0].detail).toEqual({ tag: "发布节奏", space: "工作" });
    fireEvent.click(screen.getAllByText(t("workspace:reviewInbox.ignore"))[1]);
    await vi.waitFor(() =>
      expect(commandMock("ignoreTopicSuggestion")).toHaveBeenCalledWith("发布节奏", "工作"),
    );
  });

  it("后台那一件从在跑到结束时重取一次；同一件的进度不重取", async () => {
    setCommandReply("knowledgeReviewInbox", { status: "ok", data: INBOX });
    mount();
    await screen.findByText("后端改用 PostgreSQL");
    const task = (state: string, done: number) => ({
      items: [{ id: "1", status: { state, data: { step: "filing", done, total: 9 } } }],
    });
    emitEvent("processingQueue", task("running", 1));
    const calls = commandMock("knowledgeReviewInbox").mock.calls.length;
    emitEvent("processingQueue", task("running", 2));
    expect(commandMock("knowledgeReviewInbox").mock.calls.length).toBe(calls);
    emitEvent("processingQueue", task("done", 9));
    expect(commandMock("knowledgeReviewInbox").mock.calls.length).toBe(calls + 1);
  });

  it("「不采用」把这一页的计划记为忽略", async () => {
    setCommandReply("knowledgeReviewInbox", { status: "ok", data: INBOX });
    setCommandReply("decideSealedIngestPlan", { status: "ok", data: { status: "recorded" } });
    mount();
    await screen.findByText("内测推迟到十二月");
    fireEvent.click(screen.getAllByText(t("workspace:reviewInbox.ignore"))[1]);
    await vi.waitFor(() =>
      expect(commandMock("decideSealedIngestPlan")).toHaveBeenCalledWith("op-b", "ignored"),
    );
  });
});
