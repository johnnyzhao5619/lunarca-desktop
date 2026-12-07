// @vitest-environment happy-dom
/**
 * 录制我的声音（PRD-22-012–019 / 057，TDD-18 §6.6）：判定全在 Rust，本页只按快照渲染。
 *
 * 钉住：页上只写时长要求、不写接收方名称（名称只在提交确认的数据去向里）；没有名称输入框；提交按钮只随
 * Rust 的 `can_submit` 启用（结果未知时只能重新查询），不能提交时按钮旁照写 Rust 给的原因；电平条按 Rust
 * 给的合适区间画；提交后的进度卡按 Rust 给的进展逐态显示（失败只在样本问题时说重录），开页 / 离页通知
 * Rust 启停自动刷新；没做成的记录折叠、可移除，靠时间区分；提交前的确认页逐条写明用途、接收方、留存与
 * 留存例外，重新录制时另写明旧声音的去留，确认后才发提交命令；名额、权益等拒绝码各有文案且说明样本保留。
 */
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    onmessage: ((frame: unknown) => void) | null = null;
  },
}));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { ScriptLineDto, StatusCard, TrainingSnapshot, VoiceProgress, VoiceRow } from "../../ipc/bindings";
import { ConfirmHost } from "../../components/ConfirmHost";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { TrainingPanel } from "./TrainingPanel";

function line(take: ScriptLineDto["take"] = null): ScriptLineDto {
  return { text: "Good morning.", take };
}

function snapshot(overrides: Partial<TrainingSnapshot> = {}): TrainingSnapshot {
  return {
    provider: "cartesia",
    lines: [line(), line()],
    recording: null,
    previewing: null,
    progress: {
      voiced_ms: 4_000,
      total_ms: 5_000,
      longest_run_ms: 3_000,
      requirements: { min_voiced_ms: 10_000, max_total_ms: 60_000, min_segment_ms: 0, min_continuous_ms: 0 },
      ready: false,
      over_limit: false,
    },
    status_card: null,
    can_submit: false,
    submit_blocker: { kind: "need_more_speech", missing_seconds: 6 },
    level_zone: { low: 77, high: 255 },
    failed_voices: [],
    notice: null,
    ...overrides,
  };
}

function reply(data: TrainingSnapshot) {
  for (const name of [
    "voiceCloneTrainingState",
    "voiceCloneTrainingRefresh",
    "voiceCloneTrainingSubmit",
    "voiceCloneTrainingClear",
  ]) {
    setCommandReply(name, { status: "ok", data });
  }
}

function renderPanel(replacing = false) {
  return render(
    withI18n(
      <ConfirmHost>
        <TrainingPanel onDirtyChange={() => {}} replacing={replacing} />
      </ConfirmHost>,
    ),
  );
}

/** 接收方名称：页上不出现，只在提交确认的数据去向里。 */
const RECIPIENT_NAMES = /ElevenLabs|Cartesia|DeepInfra|百炼/;

beforeEach(resetBindingsDouble);
afterEach(cleanup);

describe("录制我的声音", () => {
  it("页上只写时长要求、不写接收方名称；进度写明「已录 X / 至少 Y」，未达下限不可提交", async () => {
    reply(snapshot());
    const view = renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.progress", { recorded: 4, min: 10 }))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.requirement.cartesia"))).toBeTruthy();
    expect(view.container.textContent).not.toMatch(RECIPIENT_NAMES);
    const submit = screen.getByRole("button", { name: t("workspace:voiceClone.record.submit.button") });
    expect((submit as HTMLButtonElement).disabled).toBe(true);
  });

  it("暂停录制新的声音时照写，不提接收方", async () => {
    reply(snapshot({ provider: null, submit_blocker: { kind: "training_closed" } }));
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.paused"))).toBeTruthy();
  });

  it("阿里云百炼写明时长与审核要求；确认页写明接收方与去向", async () => {
    const base = snapshot();
    reply(
      snapshot({
        provider: "bailian",
        progress: { ...base.progress!, voiced_ms: 12_000, longest_run_ms: 6_000, ready: true },
        can_submit: true,
        submit_blocker: null,
      }),
    );
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.requirement.bailian"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.record.submit.button") }));
    expect(await screen.findByText(t("workspace:voiceClone.record.confirm.recipient.bailian"))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.confirm.exception"))).toBeTruthy();
  });

  it("超过上限提示删减且不可提交", async () => {
    const base = snapshot();
    reply(
      snapshot({
        progress: { ...base.progress!, voiced_ms: 70_000, total_ms: 70_000, ready: false, over_limit: true },
      }),
    );
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.over_limit", { max: 60 }))).toBeTruthy();
  });

  it("够了才可提交；没有名称输入框；确认页逐条写明用途、接收方、留存与例外，确认后才提交", async () => {
    const base = snapshot();
    reply(snapshot({ progress: { ...base.progress!, voiced_ms: 12_000, ready: true }, can_submit: true, submit_blocker: null }));
    renderPanel();
    const submit = await screen.findByRole("button", { name: t("workspace:voiceClone.record.submit.button") });
    expect((submit as HTMLButtonElement).disabled).toBe(false);
    expect(screen.queryByRole("textbox")).toBeNull();
    fireEvent.click(submit);
    expect(await screen.findByText(t("workspace:voiceClone.record.confirm.title"))).toBeTruthy();
    expect(screen.queryByText(t("workspace:voiceClone.record.confirm.replace"))).toBeNull();
    for (const key of ["purpose", "recipient.cartesia", "retention", "exception"]) {
      expect(await screen.findByText(t(`workspace:voiceClone.record.confirm.${key}`))).toBeTruthy();
    }
    expect(commandMock("voiceCloneTrainingSubmit")).not.toHaveBeenCalled();
    const confirmSubmit = screen.getAllByRole("button", { name: t("workspace:voiceClone.record.confirm.submit") });
    fireEvent.click(confirmSubmit[confirmSubmit.length - 1]!);
    await waitFor(() =>
      expect(commandMock("voiceCloneTrainingSubmit")).toHaveBeenCalledWith(
        t("workspace:voiceClone.record.submit.label_default"),
        "cartesia",
      ),
    );
  });

  it("重新录制：确认页标题换成「换成新的声音」，并写明旧声音在新声音可用后才删除", async () => {
    const base = snapshot();
    reply(snapshot({ progress: { ...base.progress!, voiced_ms: 12_000, ready: true }, can_submit: true, submit_blocker: null }));
    renderPanel(true);
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.record.submit.button") }));
    expect(await screen.findByText(t("workspace:voiceClone.record.confirm.title_replace"))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.confirm.replace"))).toBeTruthy();
  });

  it.each<[TrainingSnapshot["submit_blocker"], string]>([
    [{ kind: "need_more_speech", missing_seconds: 49 }, t("workspace:voiceClone.record.submit.blocked.need_more_speech", { seconds: 49 })],
    [{ kind: "over_limit", excess_seconds: 3 }, t("workspace:voiceClone.record.submit.blocked.over_limit", { seconds: 3 })],
    [
      { kind: "need_continuous_speech", seconds: 5 },
      t("workspace:voiceClone.record.submit.blocked.need_continuous_speech", { seconds: 5 }),
    ],
    [{ kind: "recording" }, t("workspace:voiceClone.record.submit.blocked.recording")],
    [{ kind: "submitting" }, t("workspace:voiceClone.record.submit.blocked.submitting")],
    [{ kind: "unknown" }, t("workspace:voiceClone.record.submit.blocked.unknown")],
    [{ kind: "training_closed" }, t("workspace:voiceClone.record.submit.blocked.training_closed")],
  ])("不能提交时按钮旁照写 Rust 给的原因：%o", async (blocker, text) => {
    reply(snapshot({ submit_blocker: blocker }));
    renderPanel();
    expect(await screen.findByText(text)).toBeTruthy();
    expect(text).not.toMatch(/\{\{/);
  });

  it("可以提交时按钮旁不写原因", async () => {
    reply(snapshot({ can_submit: true, submit_blocker: null }));
    renderPanel();
    await screen.findByRole("button", { name: t("workspace:voiceClone.record.submit.button") });
    expect(screen.queryByText(t("workspace:voiceClone.record.submit.blocked.need_more_speech", { seconds: 6 }))).toBeNull();
  });

  it("录音时电平条标出 Rust 给的合适区间，并说明区间的意思", async () => {
    reply(snapshot({ recording: 0, submit_blocker: { kind: "recording" } }));
    renderPanel();
    const meter = await screen.findByRole("meter", { name: t("workspace:voiceClone.record.line.level") });
    expect(meter.style.getPropertyValue("--meter-zone-start")).toBe(`${(77 / 255) * 100}%`);
    expect(meter.style.getPropertyValue("--meter-zone-end")).toBe("100%");
    expect(screen.getByText(t("workspace:voiceClone.record.line.level_zone"))).toBeTruthy();
  });

  it.each([
    "voice_limit_reached",
    "workspace_voice_limit_reached",
    "provider_operations_exhausted",
    "capability_not_allowed",
    "account_frozen",
    // 同一操作 ID 异体重放（422）：说明不一致、需重录或重提，不静默重试。
    "idempotency_key_reused",
  ])("拒绝码 %s 有自己的文案，并说明样本保留", async (code) => {
    reply(snapshot({ notice: { kind: "submit_rejected", code } }));
    renderPanel();
    expect(await screen.findByText(t(`workspace:voiceClone.record.notice.rejected.${code}`))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.notice.samples_kept"))).toBeTruthy();
  });

  it("没收到声音的段写明检查麦克风与授权，不给「仍然保留」", async () => {
    reply(
      snapshot({
        lines: [
          line({
            script_index: 0,
            duration_ms: 14_800,
            voiced_ms: 0,
            hints: ["no_signal"],
            too_short: false,
            keep_clipped: false,
            gain_db: 0,
          }),
        ],
      }),
    );
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.hint.no_signal"))).toBeTruthy();
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.record.line.keep_clipped") })).toBeNull();
  });

  it("结果未知可重新查询；削波段默认建议重录、可坚持保留", async () => {
    reply(
      snapshot({
        status_card: {
          provider: "cartesia",
          progress: { kind: "unknown", submitted_at: null, settle_after: null, manual_after: null },
          samples_kept: true,
        },
        submit_blocker: { kind: "unknown" },
        lines: [
          line({
            script_index: 0,
            duration_ms: 6_000,
            voiced_ms: 5_000,
            hints: ["clipped"],
            too_short: false,
            keep_clipped: false,
            gain_db: 0,
          }),
        ],
      }),
    );
    renderPanel();
    expect(
      ((await screen.findByRole("button", { name: t("workspace:voiceClone.record.submit.button") })) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    fireEvent.click(await screen.findByRole("button", { name: t("workspace:voiceClone.record.submission.recheck") }));
    await waitFor(() => expect(commandMock("voiceCloneTrainingRefresh")).toHaveBeenCalledTimes(2));
    expect(screen.getByText(t("workspace:voiceClone.record.hint.clipped"))).toBeTruthy();
    expect(screen.queryByText(/dB/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("workspace:voiceClone.record.line.keep_clipped") }));
    await waitFor(() => expect(commandMock("voiceCloneTrainingKeepClipped")).toHaveBeenCalledWith(0, true));
  });

  function card(progress: VoiceProgress, samples_kept = false): StatusCard {
    return { provider: "cartesia", progress, samples_kept };
  }

  const AT = 1_796_040_000;
  const timeOf = (secs: number) => new Date(secs * 1000).toLocaleString("zh-CN");

  it.each<[VoiceProgress, string]>([
    [{ kind: "submitting" }, "submitting"],
    [{ kind: "processing" }, "processing"],
    [{ kind: "ready" }, "ready"],
    [{ kind: "pending_verification" }, "pending_verification"],
    [{ kind: "deleting" }, "deleting"],
    [{ kind: "disabled" }, "disabled"],
    [{ kind: "revoked" }, "revoked"],
  ])("进度卡：%o 有自己的标题与说明", async (progress, key) => {
    reply(snapshot({ status_card: card(progress) }));
    renderPanel();
    expect(await screen.findByText(t(`workspace:voiceClone.record.card.title.${key}`))).toBeTruthy();
    expect(screen.getByText(t(`workspace:voiceClone.record.card.body.${key}`))).toBeTruthy();
  });

  it("进度卡：待定状态说明会自动刷新；提交中不给重新查询", async () => {
    reply(snapshot({ status_card: card({ kind: "processing" }) }));
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.card.auto_refresh"))).toBeTruthy();
    cleanup();

    reply(snapshot({ status_card: card({ kind: "submitting" }) }));
    renderPanel();
    await screen.findByText(t("workspace:voiceClone.record.card.title.submitting"));
    expect(screen.queryByRole("button", { name: t("workspace:voiceClone.record.submission.recheck") })).toBeNull();
    cleanup();

    reply(snapshot({ status_card: card({ kind: "ready" }) }));
    renderPanel();
    await screen.findByText(t("workspace:voiceClone.record.card.title.ready"));
    expect(screen.queryByText(t("workspace:voiceClone.record.card.auto_refresh"))).toBeNull();
  });

  it("进度卡：结果待确认写出送出时间、预计有结论的时间与转人工的时限", async () => {
    reply(
      snapshot({
        status_card: card({ kind: "unknown", submitted_at: AT, settle_after: AT + 600, manual_after: AT + 86_400 }),
      }),
    );
    renderPanel();
    expect(await screen.findByText(t("workspace:voiceClone.record.card.unknown.sent", { time: timeOf(AT) }))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.card.unknown.settle", { time: timeOf(AT + 600) }))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.card.unknown.manual", { time: timeOf(AT + 86_400) }))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.card.body.unknown"))).toBeTruthy();
  });

  it.each<[VoiceProgress & { kind: "failed" }, string]>([
    [{ kind: "failed", reason: { kind: "sample" } }, "sample"],
    [{ kind: "failed", reason: { kind: "verification" } }, "verification"],
    [{ kind: "failed", reason: { kind: "not_permitted" } }, "not_permitted"],
    [{ kind: "failed", reason: { kind: "provider_voice_limit" } }, "provider_voice_limit"],
    [{ kind: "failed", reason: { kind: "provider_busy" } }, "provider_busy"],
    [{ kind: "failed", reason: { kind: "generic", code: null } }, "generic"],
  ])("状态卡：失败按原因说下一步（%o），样本保留时说可直接再提交", async (progress, key) => {
    reply(snapshot({ status_card: card(progress, true) }));
    renderPanel();
    expect(await screen.findByText(t(`workspace:voiceClone.record.card.failed.${key}`))).toBeTruthy();
    expect(screen.getByText(t("workspace:voiceClone.record.card.samples_kept"))).toBeTruthy();
  });

  it("进度卡：归运营处理的码与不认识的码都带上原码；只有样本问题才让重录", async () => {
    reply(snapshot({ status_card: card({ kind: "failed", reason: { kind: "operator", code: "provider_unauthorized" } }) }));
    renderPanel();
    expect(
      await screen.findByText(t("workspace:voiceClone.record.card.failed.operator", { code: "provider_unauthorized" })),
    ).toBeTruthy();
    cleanup();
    reply(snapshot({ status_card: card({ kind: "failed", reason: { kind: "generic", code: "plan_limit_reached" } }) }));
    renderPanel();
    expect(
      await screen.findByText(t("workspace:voiceClone.record.card.failed.generic_with_code", { code: "plan_limit_reached" })),
    ).toBeTruthy();
    const notSample = ["not_permitted", "provider_voice_limit", "provider_busy", "operator", "generic", "generic_with_code"];
    for (const key of [...notSample, "verification"]) {
      // 「不必重录」是允许的；不得让用户去重录。
      expect(t(`workspace:voiceClone.record.card.failed.${key}`, { code: "x" }).replace("不必重录", "")).not.toMatch(/重录/);
    }
    for (const key of ["not_permitted", "provider_voice_limit", "operator"]) {
      expect(t(`workspace:voiceClone.record.card.failed.${key}`, { code: "x" })).toMatch(/不是你/);
    }
    expect(t("workspace:voiceClone.record.card.failed.sample")).toMatch(/重录/);
  });

  it("开页通知 Rust 开始自动刷新，离页通知停", async () => {
    reply(snapshot());
    const { unmount } = renderPanel();
    await waitFor(() => expect(commandMock("voiceCloneTrainingWatch")).toHaveBeenCalledWith(true));
    unmount();
    expect(commandMock("voiceCloneTrainingWatch")).toHaveBeenLastCalledWith(false);
  });

  it("没做成的记录折叠在一处、靠时间区分，确认后才移除", async () => {
    const row = (id: string, progress: VoiceProgress, created_at: number | null): VoiceRow => ({
      id,
      provider: "elevenlabs",
      label: "John",
      created_at,
      progress,
      supports_speed: true,
      needs_rerecord: false,
    });
    reply(
      snapshot({
        failed_voices: [
          row("bad1", { kind: "failed", reason: { kind: "sample" } }, AT + 60),
          row("bad2", { kind: "failed", reason: { kind: "sample" } }, AT + 120),
        ],
      }),
    );
    setCommandReply("voiceCloneTrainingRemoveFailed", { status: "ok", data: snapshot() });
    renderPanel();
    const summary = await screen.findByText(t("workspace:voiceClone.record.voices.failed_summary", { count: 2 }));
    const details = summary.closest("details") as HTMLDetailsElement;
    expect(details.open).toBe(false);
    expect(details.textContent).toContain(timeOf(AT + 60));
    expect(details.textContent).toContain(timeOf(AT + 120));
    const removes = screen.getAllByRole("button", { name: t("workspace:voiceClone.record.voices.remove"), hidden: true });
    expect(removes).toHaveLength(2);
    fireEvent.click(removes[1]);
    expect(await screen.findByText(t("workspace:voiceClone.record.voices.remove_title"))).toBeTruthy();
    expect(commandMock("voiceCloneTrainingRemoveFailed")).not.toHaveBeenCalled();
    // 等结果期间按钮写明正在移除并锁住，不像点了没反应。
    commandMock("voiceCloneTrainingRemoveFailed").mockReturnValueOnce(new Promise(() => {}));
    const confirmButtons = screen.getAllByRole("button", { name: t("workspace:voiceClone.record.voices.remove") });
    fireEvent.click(confirmButtons[confirmButtons.length - 1]);
    await waitFor(() => expect(commandMock("voiceCloneTrainingRemoveFailed")).toHaveBeenCalledWith("bad2"));
    const pending = await screen.findByRole("button", { name: t("workspace:voiceClone.record.voices.removing"), hidden: true });
    expect((pending as HTMLButtonElement).disabled).toBe(true);
  });

  it("移除没成功的提示写在没建成的记录旁边，不在页顶", async () => {
    const failed: VoiceRow = {
      id: "bad1",
      provider: "elevenlabs",
      label: "John",
      created_at: AT,
      progress: { kind: "failed", reason: { kind: "sample" } },
      supports_speed: true,
      needs_rerecord: false,
    };
    const other: VoiceRow = { ...failed, id: "bad2", created_at: AT + 60 };
    reply(snapshot({ failed_voices: [failed, other], notice: { kind: "remove_failed", voice_id: "bad1", code: null } }));
    renderPanel();
    const text = await screen.findByText(t("workspace:voiceClone.record.notice.remove_failed.generic"));
    expect(text.closest("details")).not.toBeNull();
    expect(text.closest("li")?.textContent).toContain(timeOf(AT));
    expect(text.closest("li")?.textContent).not.toContain(timeOf(AT + 60));
    expect(screen.getAllByText(t("workspace:voiceClone.record.notice.remove_failed.generic"))).toHaveLength(1);
  });

  it.each<[string | null, string, Record<string, unknown>]>([
    [null, "generic", {}],
    ["voice_unavailable", "voice_unavailable", {}],
    ["provider_unavailable", "other", { code: "provider_unavailable" }],
  ])("移除没成功（码 %s）各有说法", async (code, key, options) => {
    const failed: VoiceRow = {
      id: "bad1",
      provider: "elevenlabs",
      label: "John",
      created_at: AT,
      progress: { kind: "failed", reason: { kind: "sample" } },
      supports_speed: true,
      needs_rerecord: false,
    };
    reply(snapshot({ failed_voices: [failed], notice: { kind: "remove_failed", voice_id: "bad1", code } }));
    renderPanel();
    const text = t(`workspace:voiceClone.record.notice.remove_failed.${key}`, options);
    expect(text).not.toContain("voiceClone.record");
    expect(await screen.findByText(text)).toBeTruthy();
  });
});
