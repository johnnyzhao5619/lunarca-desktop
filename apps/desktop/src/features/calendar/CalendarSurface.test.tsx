// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { Occurrence, Snapshot } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { WorkspacePrimaryRail } from "../workspace/WorkspacePrimaryRail";
import { CalendarWindow } from "./CalendarSurface";

const today = "2026-12-31";
const snapshot: Snapshot = {
  connections: [], automation_paused: false, has_plans: false,
  revision: 1, today, selected_date: today, previous_month: "2026-11-01", next_month: "2027-01-01",
  first_weekday: 1, days: [{ date: today, day: 31, has_events: false }], events: [], view: "day", range: [],
  draft: {
    title: "", start: today + "T14:30", end: today + "T15:30", zone: "America/Toronto",
    all_day: false, repeat: null, location: "", meeting_url: "", notes: "", reminder_minutes: null,
  },
  defaults: { mode: "off", organize: "off", translation_language: null, start_early_seconds: 0, stop_late_minutes: 0 },
  package_version: "2.0.0", transcribes_on_server: false, presets: [{ id: "bilingual_interview", requires_language: true }],
};

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("calendarWindowDate", null);
  setCommandReply("calendarSnapshot", { status: "ok", data: snapshot });
  setCommandReply("calendarEdit", { status: "ok", data: null });
  setCommandReply("calendarMove", { status: "ok", data: null });
  setCommandReply("calendarSaveMeeting", { status: "ok", data: null });
});
afterEach(cleanup);

it("活动栏只派发完整日历动作，停用后隐藏，不切换空间", () => {
  const onSelect = vi.fn();
  const open = vi.fn();
  const rail = (enabled: boolean) => withI18n(
    <ContextMenuHost><WorkspacePrimaryRail activeSpace="notes" layout={[{ space: "notes", visible: true, locked: true }]}
      forceVisible={new Set()} onSelect={onSelect} onReorder={vi.fn()} onSetVisible={vi.fn()}
      onOpenCalendar={enabled ? open : undefined} /></ContextMenuHost>,
  );
  const view = render(rail(true));
  const label = t("workspace:calendar.full");
  fireEvent.click(view.getByLabelText(label));
  expect(onSelect).not.toHaveBeenCalled();
  expect(open).toHaveBeenCalledTimes(1);
  view.rerender(rail(false));
  expect(view.queryByLabelText(label)).toBeNull();
});

it("方向键跨年，今天与选中日期独立", async () => {
  const view = render(withI18n(<CalendarWindow />));
  const day = await view.findByText("31");
  expect(day.getAttribute("aria-current")).toBe("date");
  const date = snapshot.next_month;
  setCommandReply("calendarSnapshot", { status: "ok", data: {
    ...snapshot, selected_date: date, days: [{ date, day: 1, has_events: true }],
  } });
  fireEvent.keyDown(day, { key: "ArrowRight" });
  const next = await view.findByText("1");
  expect(next.getAttribute("aria-pressed")).toBe("true");
  expect(next.hasAttribute("aria-current")).toBe(false);
  await waitFor(() => expect(document.activeElement).toBe(next));
});

it("全天显示最后一天，存储排他结束日期，切回时保留时分", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  const box = view.getByRole("checkbox");
  const end = () => (view.getByLabelText(t("workspace:calendar.end")) as HTMLInputElement).value;
  fireEvent.click(box);
  expect(end()).toBe(today);
  fireEvent.click(box);
  expect(end()).toBe(snapshot.draft.end);
  fireEvent.click(box);
  fireEvent.change(view.getByLabelText(t("workspace:calendar.eventTitle")), { target: { value: "Meeting" } });
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(commandMock("calendarEdit")).toHaveBeenCalledWith(expect.objectContaining({
    fields: expect.objectContaining({ all_day: true, start: today, end: snapshot.next_month }),
  })));
});

it("只设置日程提醒不启用录音", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  fireEvent.change(view.getByLabelText(t("workspace:calendar.eventTitle")), { target: { value: "Meeting" } });
  fireEvent.click(view.getByText(t("workspace:calendar.more")));
  fireEvent.change(view.getByLabelText(t("workspace:calendar.reminder")), { target: { value: "15" } });
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(commandMock("calendarEdit")).toHaveBeenCalledWith(expect.objectContaining({
    fields: expect.objectContaining({ reminder_minutes: 15 }),
  })));
  expect(commandMock("calendarAutomation")).not.toHaveBeenCalled();
});

it("双语组合等待语言与宿主预览，保存实际返回的设置及版本", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.defaults")));
  const preset = "bilingual_interview";
  const settings = { ...snapshot.defaults, mode: "after_meeting", translation_language: "en" };
  setCommandReply("calendarPreviewPreset", { status: "ok", data: settings });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.preset")), { target: { value: preset } });
  const save = view.getByText(t("workspace:calendar.save")) as HTMLButtonElement;
  expect(save.disabled).toBe(true);
  fireEvent.change(view.getByLabelText(t("workspace:calendar.language")), { target: { value: "en" } });
  await waitFor(() => expect(save.disabled).toBe(false));
  fireEvent.click(save);
  await waitFor(() => expect(commandMock("calendarSaveMeeting")).toHaveBeenCalledWith(expect.objectContaining({
    preset, package_version: snapshot.package_version, settings,
  })));
});

it("从活动栏或面板重复唤起时保留未保存的表单", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  const title = view.getByLabelText(t("workspace:calendar.eventTitle"));
  fireEvent.change(title, { target: { value: "Meeting" } });
  act(() => emitEvent("calendarWindowOpened", { date: snapshot.next_month }));
  expect(view.getByDisplayValue("Meeting")).toBe(title);
  expect(commandMock("calendarSnapshot")).toHaveBeenCalledTimes(1);
});

it("Esc 从表单退回所选日", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  fireEvent.keyDown(view.getByLabelText(t("workspace:calendar.eventTitle")), { key: "Escape" });
  expect(document.activeElement).toBe(view.getByText("31"));
});

it("日期格里的 Esc 只退出这一格、不丢改动，再按一次才关表单", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  fireEvent.change(view.getByLabelText(t("workspace:calendar.eventTitle")), { target: { value: "Meeting" } });
  const start = view.getByLabelText(t("workspace:calendar.start"));
  start.focus();
  fireEvent.keyDown(start, { key: "Escape" });
  expect(view.getByDisplayValue("Meeting")).toBeTruthy();
  expect(document.activeElement).not.toBe(start);
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(view.queryByDisplayValue("Meeting")).toBeNull();
});

it("开始挪到结束之后，结束跟着挪、时长不变；没越过就不动", async () => {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  const value = (key: string) => (view.getByLabelText(t(`workspace:calendar.${key}`)) as HTMLInputElement).value;
  const field = () => view.getByLabelText(t("workspace:calendar.start"));
  const start = (next: string) => fireEvent.change(field(), { target: { value: next } });
  field().focus();
  start("2026-12-31T15:00");
  expect(value("end")).toBe("2026-12-31T15:30");
  start("2027-01-02T23:45");
  expect(value("end")).toBe("2027-01-03T00:45");
  // 键盘一位一位改月份：打到一半是一月，打完才是十二月。
  start("2026-01-02T23:45");
  start("2027-12-02T23:45");
  expect(value("end")).toBe("2027-12-03T00:45");
  start("");
  field().blur();
  field().focus();
  start("2027-12-05T09:00");
  expect(value("end"), "进来时是空的，时长量不出").toBe("2027-12-05T10:00");
  fireEvent.click(view.getByRole("checkbox"));
  field().focus();
  start("2027-12-08");
  expect(value("end")).toBe("2027-12-08");
});

it("单场预约展示声源和截止后需主动确认，取消不调度", async () => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, meet: null, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: false, twin: false, status: "available" as const, start: today + "T14:29:30Z", stop: today + "T15:30:00Z" },
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("calendarAutomation", { status: "ok", data: null });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.schedule")));
  expect(view.getByText(t("workspace:calendar.scopeNotice"))).toBeTruthy();
  fireEvent.click(view.getByText(t("workspace:calendar.cancel")));
  expect(commandMock("calendarAutomation")).not.toHaveBeenCalled();
  fireEvent.click(view.getByText(t("workspace:calendar.schedule")));
  fireEvent.click(view.getByText(t("workspace:calendar.arm")));
  expect(commandMock("calendarAutomation")).toHaveBeenCalledWith(
    { id: "event", occurrence_date: today, revision: 1 }, "arm",
  );
});

it.each([true, false])("还没开始的会预约「开会」：先说清录谁、音频去哪，确认才预约；只录音收在「⋯」里 (服务端 %s)", async (remote) => {
  const fields = { ...snapshot.draft, title: "Planning" };
  const entry = {
    id: "event", source: null, meet: "arm" as const, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "live_and_save" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: remote, twin: false, status: "available" as const, start: today + "T14:29:30Z", stop: today + "T15:30:00Z" },
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, transcribes_on_server: remote, events: [entry] } });
  setCommandReply("calendarAutomation", { status: "ok", data: null });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.meet.arm")));
  const scope = t(remote ? "workspace:calendar.scopeServerAudio" : "workspace:calendar.scopeLocalAudio");
  expect(view.getByText(t("workspace:calendar.meet.scope"), { exact: false }).textContent).toContain(scope);
  expect(commandMock("calendarAutomation")).not.toHaveBeenCalled();
  fireEvent.click(view.getByText(t("workspace:calendar.arm")));
  await waitFor(() => expect(commandMock("calendarAutomation").mock.calls.map((args) => args[1])).toEqual(["arm_meeting"]));
  fireEvent.click(await view.findByLabelText(t("workspace:calendar.more")));
  fireEvent.click(view.getByText(t("workspace:calendar.schedule")));
  expect(view.getByText(scope)).toBeTruthy();
  fireEvent.click(view.getByText(t("workspace:calendar.arm")));
  await waitFor(() => expect(commandMock("calendarAutomation").mock.calls.map((args) => args[1])).toEqual(["arm_meeting", "arm"]));
  expect(commandMock("calendarRecord")).not.toHaveBeenCalled();
});

it("到点的会点一下「开会」就开；没试过音就说先试音", async () => {
  const fields = { ...snapshot.draft, title: "Planning" };
  const entry = {
    id: "event", source: null, meet: "start" as const, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: true, automation: null,
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("calendarRecord", { status: "error", error: "CALENDAR_AUDIO_CHECK" });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.meet.start")));
  expect(commandMock("calendarRecord")).toHaveBeenCalledWith({ id: "event", occurrence_date: today, revision: 1 }, true);
  expect(await view.findByText(t("workspace:calendar.audioCheck"))).toBeTruthy();
});

it("正在自动录音的会议允许延长十分钟，沿用原场次", async () => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, meet: null, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: false, twin: false, status: "claimed" as const, start: today + "T14:30:00Z", stop: today + "T15:30:00Z" },
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("calendarAutomation", { status: "ok", data: null });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.extend")));
  expect(commandMock("calendarAutomation")).toHaveBeenCalledWith(
    { id: "event", occurrence_date: today, revision: 1 }, "extend",
  );
  expect(view.queryByText(t("workspace:calendar.recordNow"))).toBeNull();
});

it("同日展示外部只读日程，隐藏编辑、设置和录音操作", async () => {
  const fields = { ...snapshot.draft, title: "Team review" };
  const events = (["google", "outlook"] as const).map((provider) => ({
    id: provider, source: { conflict: true, feeds: [{ provider, synced_at: today + "T12:00:00Z", failed: provider === "google" }] },
    fields, series: fields, occurrence_date: today, settings: snapshot.defaults, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: false, meet: null, results: [], next: false, automation: null,
  }));
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events } });
  const view = render(withI18n(<CalendarWindow />));
  expect(await view.findAllByText("Team review")).toHaveLength(2);
  expect(view.getByText(/Google Calendar/)).toBeTruthy();
  expect(view.getByText(/Outlook/)).toBeTruthy();
  expect(view.getByText(/Google Calendar/).textContent).toContain(t("workspace:calendar.syncFailed", { time: "" }).trim());
  expect(view.getAllByText((_, node) => node?.tagName === "P" && !!node.textContent?.includes(t("workspace:calendar.sourceConflict")))).toHaveLength(2);
  for (const key of ["edit", "meeting", "recordNow", "schedule"]) {
    expect(view.queryByText(t(`workspace:calendar.${key}`))).toBeNull();
  }
});

it("日历来源可切换显示，断开账户须确认且可取消", async () => {
  const feed = { provider: "google", synced_at: today + "T12:00:00Z", failed: false };
  const connections = [{ key: "account", provider: "google", calendars: [{ key: "feed", primary: true, visible: true, feed }] }];
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, connections } });
  setCommandReply("calendarSourceAction", { status: "ok", data: null });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.sources")));
  fireEvent.click(view.getByLabelText(t("workspace:calendar.primary")));
  const action = commandMock("calendarSourceAction");
  await waitFor(() => expect(action).toHaveBeenCalledWith("feed", "hide"));
  const disconnect = t("workspace:calendar.disconnect");
  fireEvent.click(view.getByText(disconnect));
  fireEvent.click(view.getByText(t("workspace:calendar.cancel")));
  expect(action).toHaveBeenCalledTimes(1);
  fireEvent.click(view.getByText(disconnect));
  fireEvent.click(view.getByText(t("workspace:calendar.confirmDisconnect")));
  await waitFor(() => expect(action).toHaveBeenCalledWith("account", "disconnect"));
});

it("本地会议按需加入、开字幕并从已有导航回看录音与纪要", async () => {
  const fields = { ...snapshot.draft, meeting_url: "https://example.test/meet", title: "Review" };
  const entry = {
    id: "event", source: null, meet: null, fields, series: fields, occurrence_date: today, next: true,
    settings: { ...snapshot.defaults, mode: "captions_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: false, automation: null,
    results: [{ recording: "recording://Custom/session.md", minutes: "notes://Notes/review.md", processing: false }],
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("calendarJoin", { status: "error", error: "CALENDAR_STRICT_LOCAL" });
  setCommandReply("calendarRecord", { status: "ok", data: null });
  setCommandReply("openWorkspaceRoute", { status: "ok", data: null });
  const view = render(withI18n(<CalendarWindow />));
  const request = { id: entry.id, occurrence_date: today, revision: 1 };
  const join = await view.findByText(t("workspace:calendar.join"));
  expect(commandMock("calendarJoin")).not.toHaveBeenCalled();
  fireEvent.click(join);
  expect(commandMock("calendarJoin")).toHaveBeenCalledWith(request);
  expect(await view.findByText(t("workspace:calendar.localOnly"))).toBeTruthy();
  fireEvent.click(view.getByText(t("workspace:calendar.captionNow")));
  expect(commandMock("calendarRecord")).toHaveBeenCalledWith(request, false);
  fireEvent.click(view.getByText(t("workspace:calendar.play")));
  fireEvent.click(view.getByText(t("workspace:calendar.minutes")));
  expect(commandMock("openWorkspaceRoute").mock.calls).toEqual([[entry.results[0].recording], [entry.results[0].minutes]]);
});

it("还没开的会可以先查相关笔记；没有标题、已经有录音的不给", async () => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, meet: null, fields, series: fields, occurrence_date: today, next: true,
    settings: snapshot.defaults, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: false, automation: null, results: [],
  };
  const done = { recording: "recording://Custom/session.md", minutes: null, processing: false };
  setCommandReply("calendarPrepare", { status: "ok", data: null });
  for (const [shown, event] of [
    [true, entry],
    [false, { ...entry, fields: { ...fields, title: " " } }],
    [false, { ...entry, results: [done] }],
  ] as const) {
    setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [event] } });
    const view = render(withI18n(<CalendarWindow />));
    await view.findByText(t("workspace:calendar.edit"));
    const prepare = view.queryByText(t("workspace:calendar.prepare"));
    expect(prepare !== null).toBe(shown);
    if (prepare) fireEvent.click(prepare);
    cleanup();
  }
  expect(commandMock("calendarPrepare").mock.calls).toEqual([[{ id: "event", occurrence_date: today, revision: 1 }]]);
});

it.each([
  ["available", false, ["schedule"]],
  ["available", true, []],
  ["armed", false, ["skip"]],
  ["claimed", false, ["extend", "takeOver"]],
  ["missed", false, []],
  ["skipped", false, []],
  ["changed", false, ["schedule"]],
  ["changed", true, []],
  [null, false, []],
] as const)("预约状态 %s（暂停 %s）的操作排在同一行最前，说明不夹在中间", async (status, paused, first) => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, meet: null, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: status && { audio_to_server: false, twin: false, status, start: today + "T14:30:00Z", stop: today + "T15:30:00Z" },
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, automation_paused: paused, events: [entry] } });
  const view = render(withI18n(<CalendarWindow />));
  const row = (await view.findByText(t("workspace:calendar.edit"))).parentElement!;
  const labels = () => [...row.children].map((node) => node.textContent);
  if (status) expect(view.container.textContent).toContain(t(`workspace:calendar.plan.${status}`));
  expect(labels().slice(0, first.length + 1)).toEqual([...first, "prepare"].map((key) => t(`workspace:calendar.${key}`)));
  expect(row.parentElement!.lastElementChild).toBe(row);
  if (first[0] !== "schedule") return;
  fireEvent.click(view.getByText(t("workspace:calendar.schedule")));
  expect(labels().slice(0, 2)).toEqual([t("workspace:calendar.arm"), t("workspace:calendar.cancel")]);
  expect(row.previousElementSibling?.textContent).toBe(t("workspace:calendar.scopeNotice"));
});

it("能开会时一张卡只有一个主按钮；已约好的写「已预约开会」，暂停自动时约不了", async () => {
  const fields = { ...snapshot.draft, title: "Review", meeting_url: "https://example.test/meet" };
  const entry = {
    id: "event", source: null, meet: "arm" as const, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: false, twin: true, status: "armed" as const, start: today + "T14:30:00Z", stop: today + "T15:30:00Z" },
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, automation_paused: true, events: [entry] } });
  const view = render(withI18n(<CalendarWindow />));
  const meet = (await view.findByText(t("workspace:calendar.meet.arm"))) as HTMLButtonElement;
  expect(meet.disabled).toBe(true);
  expect(meet.parentElement!.querySelectorAll(".luna-btn--primary")).toHaveLength(1);
  expect(view.getByText(new RegExp(t("workspace:calendar.meet.armed")))).toBeTruthy();
});

it.each([
  ["setup", "meet.setup", "voice_clone://"],
  ["install", "meet.install", "apps://voice_clone"],
  [null, "play", "recording://Custom/session.md"],
  [null, "minutes", "notes://Notes/review.md"],
] as const)("跳走的按钮（%s / %s）没跳成就说明，跳成了收起说明", async (meet, label, route) => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, meet, fields, series: fields, occurrence_date: today,
    settings: snapshot.defaults, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: false, automation: null, next: false,
    results: [{ recording: "recording://Custom/session.md", minutes: "notes://Notes/review.md", processing: false }],
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("openWorkspaceRoute", { status: "error", error: "x" });
  const view = render(withI18n(<CalendarWindow />));
  const button = await view.findByText(t(`workspace:calendar.${label}`));
  fireEvent.click(button);
  expect(await view.findByText(t("workspace:calendar.unavailable"))).toBeTruthy();
  setCommandReply("openWorkspaceRoute", { status: "ok", data: null });
  fireEvent.click(button);
  await waitFor(() => expect(view.queryByText(t("workspace:calendar.unavailable"))).toBeNull());
  expect(commandMock("openWorkspaceRoute")).toHaveBeenLastCalledWith(route);
});

const never = { until: null, count: null, monthly: null, weekdays: [] as number[] };

async function newEvent() {
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  fireEvent.change(view.getByLabelText(t("workspace:calendar.eventTitle")), { target: { value: "Sync" } });
  return view;
}

function saved() {
  const calls = commandMock("calendarEdit").mock.calls;
  return calls[calls.length - 1]?.[0].fields.repeat;
}

it.each([
  ["daily", { ...never, frequency: "daily", interval: 1 }],
  ["weekdays", { ...never, frequency: "weekly", interval: 1, weekdays: [0, 1, 2, 3, 4] }],
  ["weekly", { ...never, frequency: "weekly", interval: 1 }],
  ["monthly", { ...never, frequency: "monthly", interval: 1, monthly: "day" }],
] as const)("一键重复 %s 落到同一种规则对象", async (choice, rule) => {
  const view = await newEvent();
  const repeat = view.getByLabelText(t("workspace:calendar.repeat")) as HTMLSelectElement;
  fireEvent.change(repeat, { target: { value: choice } });
  // 改起始日后仍认得是这一项：每周不存星期，跟着首次走。
  fireEvent.change(view.getByLabelText(t("workspace:calendar.start")), { target: { value: "2027-01-05T14:30" } });
  expect(repeat.value).toBe(choice);
  expect(view.queryByLabelText(t("workspace:calendar.every"))).toBeNull();
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(saved()).toEqual(rule));
});

it("自定义每两周的周一与周四、四次后结束，并显示宿主算出的接下来几次", async () => {
  // 起始日 2026-12-31 是周四。
  setCommandReply("calendarRepeatPreview", { status: "ok", data: { weekday: 3, nth: null, last: true, dates: ["2026-12-31", "2027-01-11"] } });
  const view = await newEvent();
  fireEvent.change(view.getByLabelText(t("workspace:calendar.repeat")), { target: { value: "custom" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.every")), { target: { value: "2" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.unit")), { target: { value: "weekly" } });
  const days = () => [...view.getByRole("group", { name: t("workspace:calendar.repeatOn") }).querySelectorAll("button")];
  await waitFor(() => expect(days()[3].getAttribute("aria-pressed")).toBe("true"));
  // 只剩一个选中的星期时不能再取消。
  expect(days()[3].disabled).toBe(true);
  fireEvent.click(days()[0]);
  expect(days().map((day) => day.getAttribute("aria-pressed"))).toEqual(["true", "false", "false", "true", "false", "false", "false"]);
  expect(days()[3].disabled).toBe(false);
  fireEvent.change(view.getByLabelText(t("workspace:calendar.ends")), { target: { value: "count" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.endCount")), { target: { value: "4" } });
  const rule = { ...never, frequency: "weekly", interval: 2, weekdays: [0, 3], count: 4 };
  await waitFor(() => expect(commandMock("calendarRepeatPreview")).toHaveBeenLastCalledWith(snapshot.draft.start, false, rule));
  const format = new Intl.DateTimeFormat("zh-CN", { month: "short", day: "numeric", weekday: "short", timeZone: "UTC" });
  const dates = ["2026-12-31", "2027-01-11"].map((date) => format.format(new Date(date + "T00:00:00Z"))).join(" · ");
  expect(view.getByRole("status").textContent).toBe(t("workspace:calendar.upcoming", { dates }));
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(saved()).toEqual(rule));
});

it("每月按日或按星期：只提供宿主判定可用的选项，结束日期默认取预览的最后一次", async () => {
  setCommandReply("calendarRepeatPreview", { status: "ok", data: { weekday: 3, nth: null, last: true, dates: ["2026-12-31", "2027-03-31"] } });
  const view = await newEvent();
  fireEvent.change(view.getByLabelText(t("workspace:calendar.repeat")), { target: { value: "custom" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.unit")), { target: { value: "monthly" } });
  const by = view.getByLabelText(t("workspace:calendar.monthlyOn")) as HTMLSelectElement;
  await waitFor(() => expect([...by.options].map((o) => o.value)).toEqual(["day", "last_weekday"]));
  expect(by.options[0].textContent).toBe(t("workspace:calendar.monthlyDay", { day: 31 }));
  fireEvent.change(by, { target: { value: "last_weekday" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.ends")), { target: { value: "until" } });
  expect((view.getByLabelText(t("workspace:calendar.endDate")) as HTMLInputElement).value).toBe("2027-03-31");
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(saved()).toEqual({ ...never, frequency: "monthly", interval: 1, monthly: "last_weekday", until: "2027-03-31" }));
});

it("已有的自定义系列在日程里标出间隔，编辑整个系列时直接展开自定义", async () => {
  const series = { ...snapshot.draft, title: "Retro", repeat: { ...never, frequency: "weekly" as const, interval: 2 } };
  const entry = {
    id: "event", source: null, meet: null, fields: { ...series, repeat: null }, series, occurrence_date: today,
    settings: snapshot.defaults, settings_inherited: true, start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z",
    can_record: false, results: [], next: false, automation: null,
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  const view = render(withI18n(<CalendarWindow />));
  expect(await view.findByText(new RegExp(t("workspace:calendar.everyN.weekly", { n: 2 })))).toBeTruthy();
  fireEvent.click(view.getByText(t("workspace:calendar.edit")));
  expect(view.queryByLabelText(t("workspace:calendar.repeat"))).toBeNull();
  fireEvent.change(view.getByLabelText(t("workspace:calendar.scope")), { target: { value: "series" } });
  expect((view.getByLabelText(t("workspace:calendar.repeat")) as HTMLSelectElement).value).toBe("custom");
  expect((view.getByLabelText(t("workspace:calendar.every")) as HTMLInputElement).value).toBe("2");
});

it.each([["instance", today], ["series", null]] as const)("保存重复日程：范围 %s 交给宿主的单次日期是 %s", async (scope, date) => {
  const series = { ...snapshot.draft, title: "Retro", repeat: { ...never, frequency: "weekly" as const, interval: 1 } };
  const entry = {
    id: "event", source: null, meet: null, fields: { ...series, repeat: null }, series, occurrence_date: today,
    settings: snapshot.defaults, settings_inherited: true, start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z",
    can_record: false, results: [], next: false, automation: null,
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("calendarRepeatPreview", { status: "ok", data: { weekday: 3, nth: null, last: true, dates: [] } });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.edit")));
  fireEvent.change(view.getByLabelText(t("workspace:calendar.scope")), { target: { value: scope } });
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(commandMock("calendarEdit")).toHaveBeenCalledWith(expect.objectContaining({ id: "event", occurrence_date: date })));
});

it.each([
  ["last_weekday", { weekday: 3, nth: null, last: true, dates: [] }, { weekday: 1, nth: 2, last: false, dates: [] }],
  ["weekday", { weekday: 1, nth: 2, last: false, dates: [] }, { weekday: 3, nth: null, last: true, dates: [] }],
] as const)("每月按星期（%s）后改起始日，新起始日不再提供这一项就回到按日", async (by, before, after) => {
  setCommandReply("calendarRepeatPreview", { status: "ok", data: before });
  const view = await newEvent();
  fireEvent.change(view.getByLabelText(t("workspace:calendar.repeat")), { target: { value: "custom" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.unit")), { target: { value: "monthly" } });
  const select = () => view.getByLabelText(t("workspace:calendar.monthlyOn")) as HTMLSelectElement;
  await waitFor(() => expect([...select().options].map((o) => o.value)).toContain(by));
  fireEvent.change(select(), { target: { value: by } });
  expect(select().value).toBe(by);
  setCommandReply("calendarRepeatPreview", { status: "ok", data: after });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.start")), { target: { value: "2027-01-12T14:30" } });
  await waitFor(() => expect(select().value).toBe("day"));
  expect([...select().options].map((o) => o.value)).not.toContain(by);
  fireEvent.click(view.getByText(t("workspace:calendar.save")));
  await waitFor(() => expect(saved()).toMatchObject({ frequency: "monthly", monthly: "day" }));
});

it("宿主还没给出起始日的星期前，星期开关不可操作", async () => {
  let answer: (value: unknown) => void = () => {};
  setCommandReply("calendarRepeatPreview", () => new Promise((resolve) => { answer = resolve; }));
  const view = await newEvent();
  fireEvent.change(view.getByLabelText(t("workspace:calendar.repeat")), { target: { value: "custom" } });
  fireEvent.change(view.getByLabelText(t("workspace:calendar.unit")), { target: { value: "weekly" } });
  const days = () => [...view.getByRole("group", { name: t("workspace:calendar.repeatOn") }).querySelectorAll("button")];
  expect(days().every((day) => day.disabled)).toBe(true);
  fireEvent.click(days()[0]);
  await act(async () => answer({ status: "ok", data: { weekday: 3, nth: null, last: true, dates: [] } }));
  await waitFor(() => expect(days()[3].getAttribute("aria-pressed")).toBe("true"));
  expect(days()[0].getAttribute("aria-pressed")).toBe("false");
  expect(days()[0].disabled).toBe(false);
});

// ── 周 / 月视图（PRD-24-018）──────────────────────────────────────────────────

const eventFields = { ...snapshot.draft, title: "Review" };
function occurrence(over: Partial<Occurrence> = {}): Occurrence {
  return {
    id: "event", source: null, meet: null, fields: eventFields, series: eventFields, occurrence_date: today,
    settings: snapshot.defaults, settings_inherited: true, start_utc: today + "T19:30:00Z", end_utc: today + "T20:30:00Z",
    local_start: today + "T14:30", local_end: today + "T15:30", can_record: false, results: [], next: false, automation: null,
    ...over,
  };
}

/** 2026-12-28（周一）起的一周；日程按它们所在的本地日期放进对应那天。 */
const weekDays = ["2026-12-28", "2026-12-29", "2026-12-30", "2026-12-31", "2027-01-01", "2027-01-02", "2027-01-03"];
function inView(view: "week" | "month", events: Occurrence[], dates = weekDays): Snapshot {
  return { ...snapshot, view, range: dates.map((date) => ({
    date, events: events.filter((entry) => entry.local_start.slice(0, 10) <= date && entry.local_end.slice(0, 10) >= date),
  })) };
}

const slot = (date: string) => document.querySelector(`[data-drop-id="calendar-slot:${date}"]`) as HTMLElement;

/** 每个时间列都按 1 px = 1 分钟摆（列高 1440），落点由 `elementFromPoint` 指定。 */
function dragTo(from: Element, fromY: number, target: Element, toY: number) {
  vi.spyOn(document, "elementFromPoint").mockReturnValue(target);
  fireEvent.pointerDown(from, { button: 0, clientX: 5, clientY: fromY });
  fireEvent.pointerMove(window, { clientX: 40, clientY: toY });
  fireEvent.pointerUp(window, { clientX: 40, clientY: toY });
}

function lastRead() {
  const calls = commandMock("calendarSnapshot").mock.calls;
  return calls[calls.length - 1]?.[0];
}

function lastMove() {
  const calls = commandMock("calendarMove").mock.calls;
  return calls[calls.length - 1]?.[0];
}

beforeEach(() => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({
    x: 0, y: 0, top: 0, left: 0, right: 100, bottom: 1440, width: 100, height: 1440, toJSON: () => ({}),
  } as DOMRect);
});
afterEach(() => vi.restoreAllMocks());

it("日 / 周 / 月的选择记在本机设置里，按界面语言的一周起始取区间", async () => {
  setCommandReply("setSetting", { status: "ok", data: { kind: "str", value: "week" } });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByRole("radio", { name: t("workspace:calendar.views.week") }));
  await waitFor(() => expect(commandMock("setSetting")).toHaveBeenCalledWith("calendar.view", { kind: "str", value: "week" }));
  expect(commandMock("calendarSnapshot")).toHaveBeenCalledWith(null, 1);
  await waitFor(() => expect(commandMock("calendarSnapshot")).toHaveBeenCalledTimes(2));
});

it("周视图点空白时段或拖出一段，表单按 15 分钟吸附预填起止", async () => {
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("week", []) });
  const view = render(withI18n(<CalendarWindow />));
  await view.findByText(t("workspace:calendar.allDay"));
  fireEvent.click(slot(today), { clientY: 610 });
  const value = (key: string) => (view.getByLabelText(t(`workspace:calendar.${key}`)) as HTMLInputElement).value;
  expect([value("start"), value("end")]).toEqual([today + "T10:00", today + "T11:00"]);
  fireEvent.click(view.getByText(t("workspace:calendar.cancel")));
  dragTo(await waitFor(() => slot("2026-12-29")), 545, slot("2026-12-29"), 640);
  expect([value("start"), value("end")]).toEqual(["2026-12-29T09:00", "2026-12-29T10:45"]);
});

it("拖出时段途中按 Esc 取消，松手后的那次点击不新建", async () => {
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("week", []) });
  const view = render(withI18n(<CalendarWindow />));
  await view.findByText(t("workspace:calendar.allDay"));
  const column = slot(today);
  vi.spyOn(document, "elementFromPoint").mockReturnValue(column);
  fireEvent.pointerDown(column, { button: 0, clientX: 5, clientY: 545 });
  fireEvent.pointerMove(window, { clientX: 40, clientY: 640 });
  fireEvent.keyDown(window, { key: "Escape" });
  fireEvent.pointerUp(window, { clientX: 40, clientY: 640 });
  fireEvent.click(column, { clientY: 640 });
  expect(view.queryByLabelText(t("workspace:calendar.start"))).toBeNull();
  // 之后的点选照常。
  await new Promise((resolve) => window.setTimeout(resolve, 0));
  fireEvent.click(column, { clientY: 610 });
  expect(view.getByLabelText(t("workspace:calendar.start"))).toBeTruthy();
});

it("拖动本地日程改期、拉下边改结束，只把看的人的墙钟落点交给 Rust（实例、预期版本、范围）", async () => {
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("week", [occurrence()]) });
  const view = render(withI18n(<CalendarWindow />));
  const block = (await view.findByText("Review")).closest("button")!;
  // 抓在开始后 10 分钟处，放到元旦 11:40 → 起点吸附到 11:30，时长不变。
  dragTo(block, 880, slot("2027-01-01"), 700);
  await waitFor(() => expect(lastMove()).toEqual({
    revision: 1, id: "event", occurrence_date: today, scope: "series",
    start: "2027-01-01T11:30", end: "2027-01-01T12:30",
  }));
  dragTo(block.querySelector("[data-resize]")!, 930, slot(today), 988);
  await waitFor(() => expect(lastMove()).toEqual({
    revision: 1, id: "event", occurrence_date: today, scope: "series",
    start: today + "T14:30", end: today + "T16:30",
  }));
  expect(commandMock("calendarEdit")).not.toHaveBeenCalled();
});

it("拖动重复日程的一次照表单问「仅本次 / 整个系列」，陈旧版本被拒时重取快照", async () => {
  const series = { ...eventFields, start: "2026-12-03T14:30", end: "2026-12-03T15:30", repeat: { frequency: "weekly" as const, interval: 1, weekdays: [], monthly: null, until: null, count: null } };
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("week", [occurrence({ series })]) });
  const view = render(withI18n(<CalendarWindow />));
  const block = (await view.findByText("Review")).closest("button")!;
  const selectedDay = () => view.getAllByRole("button").find((day) => day.getAttribute("aria-pressed") === "true");
  dragTo(block, 870, slot(today), 930);
  expect(commandMock("calendarMove")).not.toHaveBeenCalled();
  fireEvent.click(view.getByRole("button", { name: t("workspace:calendar.instance") }));
  await waitFor(() => expect(lastMove()).toEqual({
    revision: 1, id: "event", occurrence_date: today, scope: "instance",
    start: today + "T15:30", end: today + "T16:30",
  }));
  // 问完焦点回到选中的那一天，不掉到 body。
  expect(document.activeElement).toBe(selectedDay());
  dragTo(block, 870, slot(today), 930);
  fireEvent.keyDown(view.getByRole("button", { name: t("workspace:calendar.series") }), { key: "Escape" });
  expect(view.queryByRole("group", { name: t("workspace:calendar.scope") })).toBeNull();
  expect(document.activeElement).toBe(selectedDay());
  setCommandReply("calendarMove", { status: "error", error: "CALENDAR_CHANGED" });
  const reads = commandMock("calendarSnapshot").mock.calls.length;
  dragTo(block, 870, slot(today), 930);
  fireEvent.click(view.getByRole("button", { name: t("workspace:calendar.series") }));
  await waitFor(() => expect(lastMove()).toEqual({
    revision: 1, id: "event", occurrence_date: today, scope: "series",
    start: today + "T15:30", end: today + "T16:30",
  }));
  expect(commandMock("calendarEdit")).not.toHaveBeenCalled();
  expect(await view.findByText(t("workspace:calendar.changed"))).toBeTruthy();
  await waitFor(() => expect(commandMock("calendarSnapshot").mock.calls.length).toBeGreaterThan(reads));
  // 拖不动时说清是哪一种，不只说「请检查」。
  for (const [error, copy] of [["CALENDAR_RULE", "ruleStuck"], ["CALENDAR_RECORDED", "recordedStay"]] as const) {
    setCommandReply("calendarMove", { status: "error", error });
    dragTo(block, 870, slot(today), 930);
    fireEvent.click(view.getByRole("button", { name: t("workspace:calendar.series") }));
    expect(await view.findByText(t(`workspace:calendar.${copy}`))).toBeTruthy();
  }
});

it("外部日程只读：拖不动、没有拉伸把手，点开回到日视图看详情", async () => {
  const source = { conflict: false, feeds: [{ provider: "google" as const, synced_at: today + "T12:00:00Z", failed: false }] };
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("week", [occurrence({ id: "google", source })]) });
  const view = render(withI18n(<CalendarWindow />));
  const block = (await view.findByText("Review")).closest("button")!;
  expect(block.querySelector("[data-resize]")).toBeNull();
  dragTo(block, 880, slot("2027-01-01"), 700);
  fireEvent.click(block);
  expect(commandMock("calendarMove")).not.toHaveBeenCalled();
  await waitFor(() => expect(commandMock("setSetting")).toHaveBeenCalledWith("calendar.view", { kind: "str", value: "day" }));
  expect(commandMock("calendarSnapshot")).toHaveBeenLastCalledWith(today, 1);
});

it("月视图每天最多列三条，其余折成「还有 N 个」，点它到日视图看那一天", async () => {
  const month = Array.from({ length: 35 }, (_, i) => new Date(Date.UTC(2026, 10, 30 + i)).toISOString().slice(0, 10));
  const events = ["A", "B", "C", "D", "E"].map((title, i) => occurrence({
    id: title, fields: { ...eventFields, title }, local_start: `2026-12-15T0${i}:00`, local_end: `2026-12-15T0${i}:30`,
  }));
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("month", events, month) });
  const view = render(withI18n(<CalendarWindow />));
  await view.findByText("A");
  expect(view.queryByText("D")).toBeNull();
  fireEvent.click(view.getByText(t("workspace:calendar.moreEvents", { count: 2 })));
  await waitFor(() => expect(commandMock("setSetting")).toHaveBeenCalledWith("calendar.view", { kind: "str", value: "day" }));
  expect(commandMock("calendarSnapshot")).toHaveBeenLastCalledWith("2026-12-15", 1);
});

it("周 / 月视图键盘：方向键按天按周、PageUp/PageDown 按周按月、Enter 在空白日新建、N 新建", async () => {
  const month = Array.from({ length: 35 }, (_, i) => new Date(Date.UTC(2026, 10, 30 + i)).toISOString().slice(0, 10));
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("month", [], month) });
  const view = render(withI18n(<CalendarWindow />));
  const day = await view.findByRole("button", { pressed: true });
  const moved = (key: string) => {
    fireEvent.keyDown(day, { key });
    return lastRead();
  };
  expect(moved("ArrowRight")).toBe("2027-01-01");
  expect(moved("ArrowUp")).toBe("2026-12-24");
  expect(moved("PageDown")).toBe("2027-01-31");
  expect(moved("PageUp")).toBe("2026-11-30");
  fireEvent.keyDown(day, { key: "Enter" });
  expect((view.getByLabelText(t("workspace:calendar.start")) as HTMLInputElement).value).toBe(snapshot.draft.start);
  fireEvent.click(view.getByText(t("workspace:calendar.cancel")));
  setCommandReply("calendarSnapshot", { status: "ok", data: inView("week", []) });
  act(() => emitEvent("calendarChanged", null));
  const header = await waitFor(() => {
    const pressed = view.getByRole("button", { pressed: true });
    expect(slot(today)).toBeTruthy();
    return pressed;
  });
  fireEvent.keyDown(header, { key: "PageDown" });
  expect(lastRead()).toBe("2027-01-07");
  fireEvent.keyDown(header, { key: "n" });
  expect(view.getByLabelText(t("workspace:calendar.eventTitle"))).toBeTruthy();
});
