// @vitest-environment happy-dom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, emitEvent, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { Snapshot } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { ContextMenuHost } from "../../components/ContextMenuHost";
import { WorkspacePrimaryRail } from "../workspace/WorkspacePrimaryRail";
import { CalendarEntry, CalendarWindow } from "./CalendarSurface";

const today = "2026-12-31";
const snapshot: Snapshot = {
  connections: [], automation_paused: false, has_plans: false,
  revision: 1, today, selected_date: today, previous_month: "2026-11-01", next_month: "2027-01-01",
  first_weekday: 1, days: [{ date: today, day: 31, has_events: false }], events: [],
  draft: {
    title: "", start: today + "T14:30", end: today + "T15:30", zone: "America/Toronto",
    all_day: false, repeat: "never", location: "", meeting_url: "", notes: "", reminder_minutes: null,
  },
  defaults: { mode: "off", organize: "off", translation_language: null, start_early_seconds: 0, stop_late_minutes: 0 },
  package_version: "2.0.0", presets: [{ id: "bilingual_interview", requires_language: true }],
};

beforeEach(() => {
  resetBindingsDouble();
  setCommandReply("calendarWindowDate", null);
  setCommandReply("calendarSnapshot", { status: "ok", data: snapshot });
  setCommandReply("calendarEdit", { status: "ok", data: null });
  setCommandReply("calendarSaveMeeting", { status: "ok", data: null });
});
afterEach(cleanup);

it("活动栏只派发完整日历动作，停用后隐藏，不切换空间", () => {
  const onSelect = vi.fn();
  const open = vi.fn();
  const rail = (enabled: boolean) => withI18n(
    <ContextMenuHost><WorkspacePrimaryRail activeSpace="notes" layout={[{ space: "notes", visible: true, locked: true }]}
      forceVisible={new Set()} badges={{}} onSelect={onSelect} onReorder={vi.fn()} onSetVisible={vi.fn()}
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

it("方向键跨年，今天与选中日期独立，展开保留日期", async () => {
  const view = render(withI18n(<CalendarEntry enabled />));
  fireEvent.click(view.getByLabelText(t("workspace:calendar.quick")));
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
  // 小面板只有 `__body` 滚动：标题行（含「完整日历」）须在它外面，自动滚到下一场时才不会被带走。
  expect(view.getByText(t("workspace:calendar.full")).closest(".luna-calendar__body")).toBeNull();
  expect(next.closest(".luna-calendar-popover > .luna-calendar--overview > .luna-calendar__body")).not.toBeNull();
  setCommandReply("calendarOpen", { status: "ok", data: null });
  fireEvent.click(view.getByText(t("workspace:calendar.full")));
  await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
  expect(commandMock("calendarOpen")).toHaveBeenCalledWith(date);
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

it("Esc 从表单退回所选日，再关闭面板并恢复启动按钮焦点", async () => {
  const view = render(withI18n(<CalendarEntry enabled />));
  const trigger = view.getByLabelText(t("workspace:calendar.quick"));
  fireEvent.click(trigger);
  fireEvent.click(await view.findByText(t("workspace:calendar.add")));
  fireEvent.keyDown(view.getByLabelText(t("workspace:calendar.eventTitle")), { key: "Escape" });
  const day = view.getByText("31");
  expect(document.activeElement).toBe(day);
  fireEvent.keyDown(day, { key: "Escape" });
  expect(view.queryByRole("dialog")).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

it("单场预约展示声源和截止后需主动确认，取消不调度", async () => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, twin: null, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: false, status: "available" as const, start: today + "T14:29:30Z", stop: today + "T15:30:00Z" },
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

it.each([true, false])("同场分别预约分身和实时转写，按音频去向提示并可单独取消分身 (服务端 %s)", async (remote) => {
  const fields = { ...snapshot.draft, title: "Planning" };
  const entry = {
    id: "event", source: null, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "live_and_save" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: remote, status: "available" as const, start: today + "T14:29:30Z", stop: today + "T15:30:00Z" },
  };
  const show = (twin: "arm" | "cancel") => setCommandReply("calendarSnapshot", {
    status: "ok", data: { ...snapshot, events: [{ ...entry, twin }] },
  });
  show("arm");
  setCommandReply("calendarAutomation", { status: "ok", data: null });
  const view = render(withI18n(<CalendarWindow />));
  fireEvent.click(await view.findByText(t("workspace:calendar.twin.arm")));
  show("cancel");
  await act(async () => emitEvent("calendarChanged", null));
  await view.findByText(t("workspace:calendar.twin.cancel"));
  fireEvent.click(view.getByText(t("workspace:calendar.schedule")));
  expect(view.getByText(t(remote ? "workspace:calendar.scopeServerAudio" : "workspace:calendar.scopeLocalAudio"))).toBeTruthy();
  fireEvent.click(view.getByText(t("workspace:calendar.arm")));
  fireEvent.click(await view.findByText(t("workspace:calendar.twin.cancel")));
  expect(commandMock("calendarAutomation").mock.calls.map((args) => args[1])).toEqual(["arm_twin", "arm", "skip_twin"]);
  expect(commandMock("calendarRecord")).not.toHaveBeenCalled();
});

it("正在自动录音的会议允许延长十分钟，沿用原场次", async () => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, twin: null, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: { audio_to_server: false, status: "claimed" as const, start: today + "T14:30:00Z", stop: today + "T15:30:00Z" },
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
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: false, twin: null, results: [], next: false, automation: null,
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
    id: "event", source: null, twin: null, fields, series: fields, occurrence_date: today, next: true,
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
  expect(commandMock("calendarRecord")).toHaveBeenCalledWith(request);
  fireEvent.click(view.getByText(t("workspace:calendar.play")));
  fireEvent.click(view.getByText(t("workspace:calendar.minutes")));
  expect(commandMock("openWorkspaceRoute").mock.calls).toEqual([[entry.results[0].recording], [entry.results[0].minutes]]);
});

it.each([
  ["available", false, ["schedule"]],
  ["available", true, []],
  ["armed", false, ["skip"]],
  ["claimed", false, ["extend", "takeOver"]],
  ["missed", false, []],
  ["skipped", false, []],
  [null, false, []],
] as const)("预约状态 %s（暂停 %s）的操作排在同一行最前，说明不夹在中间", async (status, paused, first) => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, twin: "arm" as const, fields, series: fields, occurrence_date: today,
    settings: { ...snapshot.defaults, mode: "audio_only" as const }, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: true, results: [], next: false,
    automation: status && { audio_to_server: false, status, start: today + "T14:30:00Z", stop: today + "T15:30:00Z" },
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, automation_paused: paused, events: [entry] } });
  const view = render(withI18n(<CalendarWindow />));
  const row = (await view.findByText(t("workspace:calendar.edit"))).parentElement!;
  const labels = () => [...row.children].map((node) => node.textContent);
  expect(labels().slice(0, first.length + 1)).toEqual([...first, "twin.arm"].map((key) => t(`workspace:calendar.${key}`)));
  expect(row.parentElement!.lastElementChild).toBe(row);
  if (first[0] !== "schedule") return;
  fireEvent.click(view.getByText(t("workspace:calendar.schedule")));
  expect(labels().slice(0, 2)).toEqual([t("workspace:calendar.arm"), t("workspace:calendar.cancel")]);
  expect(row.previousElementSibling?.textContent).toBe(t("workspace:calendar.scopeNotice"));
});

it.each([
  ["view", "twin.view", "voice_clone://"],
  ["setup", "twin.setup", "voice_clone://"],
  ["install", "twin.install", "apps://voice_clone"],
  [null, "play", "recording://Custom/session.md"],
  [null, "minutes", "notes://Notes/review.md"],
] as const)("小面板里跳走的按钮（%s / %s）跳成才收起，没跳成留着说明", async (twin, label, route) => {
  const fields = { ...snapshot.draft, title: "Review" };
  const entry = {
    id: "event", source: null, twin, fields, series: fields, occurrence_date: today,
    settings: snapshot.defaults, settings_inherited: false,
    start_utc: today + "T14:30:00Z", end_utc: today + "T15:30:00Z", can_record: false, automation: null, next: false,
    results: [{ recording: "recording://Custom/session.md", minutes: "notes://Notes/review.md", processing: false }],
  };
  setCommandReply("calendarSnapshot", { status: "ok", data: { ...snapshot, events: [entry] } });
  setCommandReply("openWorkspaceRoute", { status: "error", error: "x" });
  const view = render(withI18n(<CalendarEntry enabled />));
  fireEvent.click(view.getByRole("button", { name: t("workspace:calendar.quick") }));
  const button = await view.findByText(t(`workspace:calendar.${label}`));
  fireEvent.click(button);
  expect(await view.findByText(t("workspace:calendar.unavailable"))).toBeTruthy();
  setCommandReply("openWorkspaceRoute", { status: "ok", data: null });
  fireEvent.click(button);
  await waitFor(() => expect(view.queryByRole("dialog")).toBeNull());
  expect(commandMock("openWorkspaceRoute")).toHaveBeenLastCalledWith(route);
});
