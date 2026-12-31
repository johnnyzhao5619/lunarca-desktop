import { useCallback, useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { isImeKeyEvent } from "@lunarca/editor-core/ime-key-event";
import { CalendarIcon, ChevronLeftIcon, ChevronRightIcon, PlusIcon } from "@lunarca/editor-core/Icon";
import { commands, events, type BookingAction, type CalendarView, type EventFields, type MeetingSettings, type Occurrence, type Recurrence, type RepeatPreview, type Snapshot, type SourceAction } from "../../ipc/bindings";
import { SelectBox } from "../../components/ui/SelectBox";
import { SegmentedControl } from "../../components/ui/SegmentedControl";
import { weekStartsOn } from "../../lib/format-datetime";
import { shiftMonth } from "./calendar-time";
import { MonthView, WeekView, type CalendarViewProps } from "./CalendarViews";
import { HudActionMenu } from "../../components/ui/HudActionMenu";
import { IconButton } from "../../components/ui/IconButton";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { CALENDAR_REFRESH_SETTINGS } from "./refresh-settings";
import { Loading } from "../../components/ui/Loading";
import { EmptyState } from "../../components/ui/EmptyState";

type Change = { occurrence?: Occurrence; fields: EventFields };
type Scope = "series" | "instance";

type CalendarCopy = ReturnType<typeof useTranslation<"workspace">>["t"];

function calendarError(t: CalendarCopy, code: string) {
  return t(code === "CALENDAR_CHANGED" ? "calendar.changed"
    : code === "CALENDAR_LOCK_UNKNOWN" ? "calendar.lockUnknown"
    : code === "CALENDAR_CAPTURE_UNAVAILABLE" ? "calendar.captureUnavailable"
    : code === "CALENDAR_AUDIO_CHECK" ? "calendar.audioCheck"
    : code === "CALENDAR_STRICT_LOCAL" ? "calendar.localOnly"
    : code === "CALENDAR_RULE" ? "calendar.ruleStuck"
    : code === "CALENDAR_RECORDED" ? "calendar.recordedStay"
    : code === "CALENDAR_INVALID" ? "calendar.invalid" : "calendar.unavailable");
}

type RepeatChoice = "never" | "daily" | "weekdays" | "weekly" | "monthly" | "custom";
type RepeatShape = Pick<Recurrence, "frequency" | "weekdays" | "monthly">;

/** 一键规则。不选星期的每周 = 首次所在的星期，改起始日时跟着走（PRD-24-018）。 */
const REPEAT_PRESETS: Record<Exclude<RepeatChoice, "never" | "custom">, RepeatShape> = {
  daily: { frequency: "daily", weekdays: [], monthly: null },
  weekdays: { frequency: "weekly", weekdays: [0, 1, 2, 3, 4], monthly: null },
  weekly: { frequency: "weekly", weekdays: [], monthly: null },
  monthly: { frequency: "monthly", weekdays: [], monthly: "day" },
};

const UNIT_SHAPES: Record<Recurrence["frequency"], RepeatShape> = {
  daily: REPEAT_PRESETS.daily, weekly: REPEAT_PRESETS.weekly, monthly: REPEAT_PRESETS.monthly,
};

function repeatChoice(rule: Recurrence | null): RepeatChoice {
  if (!rule) return "never";
  const preset = (Object.keys(REPEAT_PRESETS) as (keyof typeof REPEAT_PRESETS)[]).find((id) => {
    const shape = REPEAT_PRESETS[id];
    return shape.frequency === rule.frequency && shape.monthly === rule.monthly
      && shape.weekdays.join() === rule.weekdays.join();
  });
  return rule.interval === 1 && preset ? preset : "custom";
}

function repeatLabel(t: CalendarCopy, rule: Recurrence) {
  const choice = repeatChoice(rule);
  if (rule.interval !== 1) return t(`calendar.everyN.${rule.frequency}`, { n: rule.interval });
  return t(`calendar.repeatOptions.${choice === "custom" ? rule.frequency : choice}`);
}

function shiftDay(value: string, by: number) {
  const date = new Date(value + "T00:00:00Z");
  date.setUTCDate(date.getUTCDate() + by);
  return Number.isNaN(date.getTime()) ? value : date.toISOString().slice(0, 10);
}

const eventTime = (value: string, allDay: boolean) => Date.parse(allDay ? value : value + "Z");

/** 开始挪到结束或更晚时，结束跟着挪、时长（毫秒）不变；时长量不出就按一天或一小时。 */
function endFollowing(start: string, { end, all_day }: EventFields, length: number) {
  if (!start || !end || start < end) return end;
  const next = new Date(eventTime(start, all_day) + (length > 0 ? length : (all_day ? 24 : 1) * 3_600_000));
  return Number.isNaN(next.getTime()) ? end : next.toISOString().slice(0, all_day ? 10 : 16);
}

export function CalendarWindow() {
  const { t } = useTranslation("workspace");
  const [initial, setInitial] = useState<string | null | undefined>();
  useEffect(() => {
    let alive = true;
    void commands.calendarWindowDate().then((date) => { if (alive) setInitial(date); });
    return () => { alive = false; };
  }, []);
  if (initial === undefined) return <Loading />;
  return (
    <main className="luna-calendar-window" aria-label={t("calendar.title")}>
      <CalendarSurface initialDate={initial} />
    </main>
  );
}

function CalendarSurface({ initialDate }: { initialDate: string | null }) {
  const { t, i18n } = useTranslation("workspace");
  const [date, setDate] = useState(initialDate);
  const editingRef = useRef(false);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [generation, setGeneration] = useState(0);
  const [change, setChange] = useState<Change | null>(null);
  const [disconnect, setDisconnect] = useState<string | null>(null);
  const [sourceBusy, setSourceBusy] = useState(false);
  const [confirmPlan, setConfirmPlan] = useState<{ entry: Occurrence; action: "arm" | "arm_meeting" } | null>(null);
  const [meeting, setMeeting] = useState<Occurrence | "defaults" | null>(null);
  const [error, setError] = useState("");
  /** 拖动了重复日程的一次，等用户选「仅本次 / 整个系列」（PRD-24-004）。 */
  const [moving, setMoving] = useState<{ entry: Occurrence; start: string; end: string; revision: number } | null>(null);
  const scopeChoice = useRef<HTMLButtonElement>(null);
  useEffect(() => { if (moving) scopeChoice.current?.focus(); }, [moving]);
  // 一周从哪天起跟界面语言走。
  const weekStart = weekStartsOn(i18n.resolvedLanguage ?? i18n.language);

  useEffect(() => {
    const off = events.calendarWindowOpened.listen(({ payload }) => {
      // 指定日期的唤起不能覆盖未保存的表单。
      if (payload.date && !editingRef.current) {
        setError("");
        setDate(payload.date);
      }
    });
    return () => { void off.then((dispose) => dispose()); };
  }, []);

  useVaultReload(() => setGeneration((value) => value + 1));

  useEffect(() => {
    let refresh: ReturnType<typeof setTimeout> | undefined;
    const refreshResults = () => {
      clearTimeout(refresh);
      refresh = setTimeout(() => setGeneration((v) => v + 1), 250);
    };
    window.addEventListener("focus", refreshResults);
    const offVaults = events.vaultsChanged.listen(refreshResults);
    let queueState = "";
    const offQueue = events.processingQueue.listen(({ payload }) => {
      const next = payload.items
        .filter((item) => item.kind === "retranscribe" || item.kind === "distill")
        .map((item) => `${item.id}:${item.status.state}`).join(",");
      if (next !== queueState) refreshResults();
      queueState = next;
    });
    const offCalendar = events.calendarChanged.listen(() => setGeneration((value) => value + 1));
    const offSettings = events.settingsChanged.listen(({ payload }) => {
      if (CALENDAR_REFRESH_SETTINGS.includes(payload.key)) {
        setGeneration((value) => value + 1);
      }
    });
    return () => {
      clearTimeout(refresh);
      window.removeEventListener("focus", refreshResults);
      void offVaults.then((dispose) => dispose());
      void offQueue.then((dispose) => dispose());
      void offCalendar.then((dispose) => dispose());
      void offSettings.then((dispose) => dispose());
    };
  }, []);

  useEffect(() => {
    let live = true;
    void commands.calendarSnapshot(date, weekStart).then((result) => {
      if (!live) return;
      if (result.status === "ok") {
        setSnapshot(result.data);
      } else {
        setSnapshot(null);
        setError(calendarError(t, result.error));
      }
    });
    return () => { live = false; };
  }, [date, generation, t, weekStart]);

  const nextMeeting = useRef<HTMLLIElement>(null);
  const focusDate = useRef<string | null>(null);
  const [inProgress, setInProgress] = useState(false);
  useEffect(() => {
    const entry = snapshot?.events.find((item) => item.next);
    if (!entry?.start_utc || !entry.end_utc) return;
    const now = Date.now();
    const start = Date.parse(entry.start_utc);
    setInProgress(start <= now);
    const delay = (start > now ? start : Date.parse(entry.end_utc)) - now;
    if (delay <= 0) return;
    const timer = setTimeout(() => setGeneration((value) => value + 1), Math.min(delay, 86_400_000));
    return () => clearTimeout(timer);
  }, [snapshot]);
  useEffect(() => {
    if (!editingRef.current && !focusDate.current) nextMeeting.current?.scrollIntoView?.({ block: "nearest" });
  }, [snapshot?.selected_date]);
  const selectedDay = useRef<HTMLButtonElement>(null);
  const editor = useRef<HTMLDivElement>(null);
  const editing = !!(change || meeting);
  useEffect(() => {
    editingRef.current = editing;
    if (editing) {
      editor.current?.querySelector<HTMLElement>("input,select")?.focus();
    } else if (snapshot && focusDate.current === snapshot.selected_date) {
      selectedDay.current?.focus();
      focusDate.current = null;
    }
  }, [editing, snapshot?.selected_date]);

  const pickDate = (next: string | null) => {
    setError("");
    setDate(next);
  };
  /** 方向键按天按周，PageUp / PageDown 按周（周视图）或按月；Enter 交给这一天自己。 */
  const dayKeys = (event: KeyboardEvent<HTMLButtonElement>, day: string, onEnter?: () => void) => {
    if (event.altKey || event.metaKey || event.ctrlKey || isImeKeyEvent(event.nativeEvent)) return;
    if (event.key === "Enter" && onEnter) {
      event.preventDefault();
      onEnter();
      return;
    }
    const page = event.key === "PageDown" ? 1 : event.key === "PageUp" ? -1 : 0;
    const offset = new Map([["ArrowLeft", -1], ["ArrowRight", 1], ["ArrowUp", -7], ["ArrowDown", 7]]).get(event.key);
    if (!offset && !page) return;
    event.preventDefault();
    focusDate.current = offset ? shiftDay(day, offset)
      : snapshot?.view === "week" ? shiftDay(day, 7 * page) : shiftMonth(day, page);
    pickDate(focusDate.current);
  };
  const finished = () => {
    focusDate.current = snapshot?.selected_date ?? null;
    setChange(null);
    setMeeting(null);
    setError("");
    setGeneration((value) => value + 1);
  };
  if (!snapshot) return (
    <div className="luna-calendar">
      {error ? <p className="luna-field-error" role="alert">{error}</p> : <Loading />}
      {error && <button type="button" className="luna-btn luna-btn--secondary" onClick={() => {
        pickDate(null);
        finished();
      }}>{t("calendar.today")}</button>}
    </div>
  );

  const locale = i18n.resolvedLanguage ?? i18n.language;
  const format = (value: string, options: Intl.DateTimeFormatOptions) =>
    new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" }).format(new Date(value));
  const displayDate = format(snapshot.selected_date, { month: "long", day: "numeric", weekday: "short" });
  const time = new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "numeric" });
  const planTime = new Intl.DateTimeFormat(locale, {
    month: "short", day: "numeric", hour: "numeric", minute: "2-digit", second: "2-digit",
  });
  const manageSource = async (key: string, action: SourceAction) => {
    setSourceBusy(true);
    setDisconnect(null);
    setError("");
    try {
      const result = await commands.calendarSourceAction(key, action);
      if (result.status === "error") setError(calendarError(t, result.error));
    } catch {
      setError(t("calendar.unavailable"));
    } finally {
      setSourceBusy(false);
    }
  };
  const openResult = async (route: string) => {
    const result = await commands.openWorkspaceRoute(route);
    setError(result.status === "error" ? t("calendar.unavailable") : "");
  };
  const book = async (action: BookingAction, entry?: Occurrence) => {
    setConfirmPlan(null);
    const result = await commands.calendarAutomation(entry ? {
      revision: snapshot.revision, id: entry.id, occurrence_date: entry.occurrence_date,
    } : null, action);
    setError(result.status === "error" ? calendarError(t, result.error) : "");
  };
  const record = async (entry: Occurrence, twin: boolean) => {
    const result = await commands.calendarRecord({
      revision: snapshot.revision, id: entry.id, occurrence_date: entry.occurrence_date,
    }, twin);
    setError(result.status === "error" ? calendarError(t, result.error) : "");
  };
  const meet = (entry: Occurrence) => {
    if (entry.meet === "install") void openResult("apps://voice_clone");
    else if (entry.meet === "setup") void openResult("voice_clone://");
    else if (entry.meet === "start") void record(entry, true);
    else setConfirmPlan({ entry, action: "arm_meeting" });
  };
  /** 只录音、不带会议分身的两个入口。能「开会」时收进「⋯」，卡上只留一个最该点的。 */
  const recordOnly = (entry: Occurrence) => [
    ...((entry.automation?.status === "available" || entry.automation?.status === "changed") && !snapshot.automation_paused ? [{
      id: "schedule", label: t("calendar.schedule"), primary: false,
      onSelect: () => setConfirmPlan({ entry, action: "arm" }),
    }] : []),
    ...((entry.can_record || entry.settings.mode === "captions_only") && entry.automation?.status !== "claimed" ? [{
      id: "record", label: t(entry.settings.mode === "captions_only" ? "calendar.captionNow" : "calendar.recordNow"),
      primary: true, onSelect: () => void record(entry, false),
    }] : []),
  ];
  const view: CalendarView = snapshot.view;
  const chooseView = async (next: CalendarView) => {
    const result = await commands.setSetting("calendar.view", { kind: "str", value: next });
    setError(result.status === "error" ? t("calendar.unavailable") : "");
    setGeneration((value) => value + 1);
  };
  const showDay = (day: string) => {
    pickDate(day);
    void chooseView("day");
  };
  /** 问完「仅本次 / 整个系列」（或 Esc）焦点回到选中的那一天。 */
  const closeScope = () => {
    setMoving(null);
    selectedDay.current?.focus();
  };
  /** 拖动改期：只交实例引用、拖动时的版本、范围与看的人的墙钟落点，换算与改规则归 Rust（TDD-20 §1）。 */
  const move = async (change: NonNullable<typeof moving>, scope?: Scope) => {
    const { entry, start, end, revision } = change;
    if (entry.series.repeat && !scope) {
      setMoving(change);
      return;
    }
    if (scope) closeScope();
    const result = await commands.calendarMove({
      revision, id: entry.id, occurrence_date: entry.occurrence_date, scope: scope ?? "series", start, end,
    });
    // 被拒（多半是版本已旧）就按 Rust 现在的样子重画，不停在拖到的位置。
    setError(result.status === "error" ? calendarError(t, result.error) : "");
    setGeneration((value) => value + 1);
  };
  const viewProps: CalendarViewProps = {
    snapshot, locale, weekStart, selectedDay, onDayKey: dayKeys, onPick: pickDate, onShowDay: showDay,
    onOpen: (entry, day) => entry.source ? showDay(day) : setChange({ occurrence: entry, fields: entry.fields }),
    onCreate: (start, end) => setChange({ fields: { ...snapshot.draft, start, end } }),
    onMove: (entry, start, end) => void move({ entry, start, end, revision: snapshot.revision }),
  };
  const first = snapshot.range[0]?.date ?? snapshot.selected_date;
  const last = snapshot.range[snapshot.range.length - 1]?.date ?? snapshot.selected_date;
  const step = (by: number) => view === "week" ? shiftDay(snapshot.selected_date, 7 * by)
    : by < 0 ? snapshot.previous_month : snapshot.next_month;
  if (editing) return (
    <div className="luna-calendar" ref={editor} tabIndex={-1} onKeyDown={(event) => {
      if (event.key !== "Escape" || isImeKeyEvent(event.nativeEvent)) return;
      event.stopPropagation();
      // 收起系统小日历的那一下 Esc 也会传到这里，页面看不出它开着：在日期格里只退出这一格。
      const { target } = event;
      if (target instanceof HTMLInputElement && target.type.startsWith("date")) editor.current?.focus();
      else finished();
    }}>
      {error && <p role="alert">{error}</p>}
      {change
        ? <EventEditor value={change} revision={snapshot.revision} close={finished} onError={setError} />
        : meeting && <MeetingEditor target={meeting} snapshot={snapshot} close={finished} onError={setError} />}
    </div>
  );
  return (
    <div className="luna-calendar" onKeyDown={(event) => {
      // N 新建（PRD-24 §5 键盘可完成全部操作）；输入框里的 n 是字。
      if (event.key.toLowerCase() !== "n" || event.altKey || event.metaKey || event.ctrlKey
        || isImeKeyEvent(event.nativeEvent) || event.target instanceof HTMLInputElement) return;
      event.preventDefault();
      setChange({ fields: snapshot.draft });
    }}>
      <header className="luna-calendar__heading">
        <CalendarIcon />
        <h2>{t("calendar.title")}</h2>
        <SegmentedControl label={t("calendar.view")} value={view}
          options={(["day", "week", "month"] as const).map((id) => ({ value: id, label: t(`calendar.views.${id}`) }))}
          onChange={(next) => void chooseView(next)} />
        <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => setMeeting("defaults")}>{t("calendar.defaults")}</button>
        {(snapshot.has_plans || snapshot.automation_paused) && <button type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void book(snapshot.automation_paused ? "resume" : "pause")}>
          {t(snapshot.automation_paused ? "calendar.resume" : "calendar.pause")}
        </button>}
      </header>
      {error && <p role="alert">{error}</p>}
      {view !== "day" ? <section className="luna-calendar__views">
        <div className="luna-calendar__heading">
          <h3 aria-live="polite">{view === "week"
            ? new Intl.DateTimeFormat(locale, { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" })
              .formatRange(new Date(first), new Date(last))
            : format(snapshot.selected_date, { month: "long", year: "numeric" })}</h3>
          <IconButton label={t(view === "week" ? "calendar.previousWeek" : "calendar.previous")} icon={<ChevronLeftIcon />}
            onClick={() => pickDate(step(-1))} />
          <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => pickDate(snapshot.today)}>{t("calendar.today")}</button>
          <IconButton label={t(view === "week" ? "calendar.nextWeek" : "calendar.next")} icon={<ChevronRightIcon />}
            onClick={() => pickDate(step(1))} />
          <button type="button" className="luna-btn luna-btn--primary luna-btn--sm"
            onClick={() => setChange({ fields: snapshot.draft })}>
            <PlusIcon />{t("calendar.add")}
          </button>
        </div>
        {moving && <div className="luna-calendar__heading" role="group" aria-label={t("calendar.scope")} onKeyDown={(event) => {
          if (event.key === "Escape" && !isImeKeyEvent(event.nativeEvent)) {
            event.stopPropagation();
            closeScope();
          }
        }}>
          <span>{t("calendar.scope")}</span>
          <button ref={scopeChoice} type="button" className="luna-btn luna-btn--primary luna-btn--sm"
            onClick={() => void move(moving, "instance")}>{t("calendar.instance")}</button>
          <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={() => void move(moving, "series")}>{t("calendar.series")}</button>
          <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
            onClick={closeScope}>{t("calendar.cancel")}</button>
        </div>}
        {view === "week" ? <WeekView {...viewProps} /> : <MonthView {...viewProps} />}
      </section> : <div className="luna-calendar__body">
        <div className="luna-calendar__month">
          <div className="luna-calendar__heading">
            <h3>{format(snapshot.selected_date, { month: "long", year: "numeric" })}</h3>
            <IconButton label={t("calendar.previous")} icon={<ChevronLeftIcon />}
              onClick={() => pickDate(snapshot.previous_month)} />
            <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
              onClick={() => pickDate(snapshot.today)}>{t("calendar.today")}</button>
            <IconButton label={t("calendar.next")} icon={<ChevronRightIcon />}
              onClick={() => pickDate(snapshot.next_month)} />
          </div>
          <div className="luna-calendar__grid">
            {Array.from({ length: 7 }, (_, day) => (
              <span key={day} aria-hidden="true">{format(`2024-01-0${day + 1}`, { weekday: "short" })}</span>
            ))}
            {Array.from({ length: snapshot.first_weekday }, (_, day) => <span key={`empty-${day}`} aria-hidden="true" />)}
            {snapshot.days.map((day) => {
              const selected = snapshot.selected_date === day.date;
              const label = format(day.date, { dateStyle: "full" });
              return (
                <button key={day.date} type="button" ref={selected ? selectedDay : null}
                  aria-current={snapshot.today === day.date ? "date" : undefined}
                  aria-pressed={selected} tabIndex={selected ? 0 : -1}
                  data-events={day.has_events || undefined}
                  aria-label={day.has_events ? t("calendar.withEvents", { date: label }) : label}
                  onKeyDown={(event) => dayKeys(event, day.date)}
                  onClick={() => pickDate(day.date)}
                >{day.day}</button>
              );
            })}
          </div>
          {snapshot.connections.length > 0 && (
            <details className="luna-calendar__sources" onToggle={() => setDisconnect(null)}>
              <summary>{t("calendar.sources")}</summary>
              <ul className="luna-calendar__agenda">
                {snapshot.connections.map((account, index) => (
                  <li key={account.key}>
                    <div className="luna-calendar__heading">
                      <strong>{t(`calendar.provider.${account.provider}`)}
                        {snapshot.connections.length > 1 && ` · ${index + 1}`}
                      </strong>
                      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        disabled={sourceBusy}
                        onClick={() => disconnect === account.key
                          ? void manageSource(account.key, "disconnect") : setDisconnect(account.key)}>
                        {t(disconnect === account.key ? "calendar.confirmDisconnect" : "calendar.disconnect")}
                      </button>
                      {disconnect === account.key && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        onClick={() => setDisconnect(null)}>{t("calendar.cancel")}</button>}
                    </div>
                    {account.calendars.map((sub, i) => (
                      <div key={sub.key}>
                        <label className="luna-calendar__check">
                          <input type="checkbox" checked={sub.visible} disabled={sourceBusy}
                            onChange={(e) => void manageSource(sub.key, e.target.checked ? "show" : "hide")} />
                          {sub.primary ? t("calendar.primary") : t("calendar.secondary", { number: i + 1 })}
                        </label>
                        <p>{t(sub.feed.failed ? "calendar.syncFailed" : "calendar.synced", {
                          time: planTime.format(new Date(sub.feed.synced_at)),
                        })}</p>
                      </div>
                    ))}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
        <section className="luna-calendar__day">
          <div className="luna-calendar__heading">
            <h3 aria-live="polite">{displayDate}</h3>
            <button type="button" className="luna-btn luna-btn--primary luna-btn--sm"
              onClick={() => setChange({ fields: snapshot.draft })}>
              <PlusIcon />{t("calendar.add")}
            </button>
          </div>
          {snapshot.events.length === 0 ? <EmptyState title={t("calendar.empty")} /> :
            <ul className="luna-calendar__agenda">
              {snapshot.events.map((entry) => {
                const confirming = confirmPlan?.entry === entry ? confirmPlan.action : null;
                const canMeet = entry.meet === "arm" || entry.meet === "start";
                const others = recordOnly(entry);
                return (
                <li key={`${entry.id}/${entry.occurrence_date}`} ref={entry.next ? nextMeeting : null}>
                  <strong>{entry.fields.title || t("calendar.untitled")}</strong>
                  <p>{entry.fields.all_day ? t("calendar.allDay")
                    : entry.start_utc && entry.end_utc
                      ? time.formatRange(new Date(entry.start_utc), new Date(entry.end_utc))
                      : t("calendar.invalidTime")}
                    {entry.next && <span aria-current="time"> · {t(inProgress ? "calendar.inProgress" : "calendar.nextMeeting")}</span>}
                    {entry.source?.conflict && <> · {t("calendar.sourceConflict")}</>}
                    {entry.settings.translation_language && <> · {t(`calendar.languages.${entry.settings.translation_language}`)}</>}
                    {entry.settings.organize !== "off" && <> · {t(`calendar.organizers.${entry.settings.organize}`)}</>}
                    {entry.series.repeat && <> · {repeatLabel(t, entry.series.repeat)}</>}
                    {entry.settings.mode !== "off" && <> · {t(`calendar.modes.${entry.settings.mode}`)}</>}
                  </p>
                  {entry.source?.feeds.map((feed, index) => (
                    <p key={index}>
                      {t(`calendar.provider.${feed.provider}`)} · {t(feed.failed ? "calendar.syncFailed" : "calendar.synced", {
                        time: planTime.format(new Date(feed.synced_at)),
                      })}
                    </p>
                  ))}
                  {entry.automation && <p>{t(entry.automation.twin && entry.automation.status === "armed"
                    ? "calendar.meet.armed" : `calendar.plan.${entry.automation.status}`)}
                    {!["missed", "skipped", "changed"].includes(entry.automation.status) && <> · {planTime.formatRange(
                      new Date(entry.automation.start), new Date(entry.automation.stop),
                    )}</>}
                  </p>}
                  {entry.fields.location && <p>{entry.fields.location}</p>}
                  {entry.fields.notes && <details><summary>{t("calendar.notes")}</summary><p>{entry.fields.notes}</p></details>}
                  {entry.results.map((result, index) => (
                    <div key={result.recording} className="luna-calendar__heading">
                      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        onClick={() => void openResult(result.recording)}>
                        {t("calendar.play")}{entry.results.length > 1 && ` ${index + 1}`}
                      </button>
                      {result.minutes && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        onClick={() => result.minutes && void openResult(result.minutes)}>{t("calendar.minutes")}</button>}
                      {result.processing && <span role="status">{t("calendar.processing")}</span>}
                    </div>
                  ))}
                  {confirming === "arm_meeting" ? <p>{t(snapshot.transcribes_on_server
                    ? "calendar.scopeServerAudio" : "calendar.scopeLocalAudio")} {t("calendar.meet.scope")}</p>
                    : confirming === "arm" && entry.automation && <p>{t(entry.settings.mode === "audio_only" ? "calendar.scopeNotice"
                      : entry.automation.audio_to_server ? "calendar.scopeServerAudio" : "calendar.scopeLocalAudio")}</p>}
                  {!entry.source && <div className="luna-calendar__heading">
                    {confirming ? <>
                      <button type="button" className="luna-btn luna-btn--primary luna-btn--sm"
                        onClick={() => void book(confirming, entry)}>{t("calendar.arm")}</button>
                      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        onClick={() => setConfirmPlan(null)}>{t("calendar.cancel")}</button>
                    </> : <>
                      {entry.meet && <button type="button"
                        className={`luna-btn ${canMeet ? "luna-btn--primary" : "luna-btn--secondary"} luna-btn--sm`}
                        disabled={entry.meet === "arm" && snapshot.automation_paused}
                        onClick={() => meet(entry)}>{t(`calendar.meet.${entry.meet}`)}</button>}
                      {!canMeet && others.filter((item) => !item.primary).map((item) => <button key={item.id} type="button"
                        className="luna-btn luna-btn--secondary luna-btn--sm" onClick={item.onSelect}>{item.label}</button>)}
                    </>}
                    {entry.automation?.status === "armed" && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={() => void book("skip", entry)}>{t("calendar.skip")}</button>}
                    {entry.automation?.status === "claimed" && <>
                      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        onClick={() => void book("extend", entry)}>{t("calendar.extend")}</button>
                      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                        onClick={() => void book("take_over", entry)}>{t("calendar.takeOver")}</button>
                    </>}
                    {entry.fields.title.trim() && entry.results.length === 0 && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={async () => {
                        const result = await commands.calendarPrepare({ revision: snapshot.revision, id: entry.id, occurrence_date: entry.occurrence_date });
                        setError(result.status === "error" ? calendarError(t, result.error) : "");
                      }}>{t("calendar.prepare")}</button>}
                    {entry.fields.meeting_url && <button type="button" className={`luna-btn ${canMeet ? "luna-btn--secondary" : "luna-btn--primary"} luna-btn--sm`} onClick={async () => {
                      const result = await commands.calendarJoin({ revision: snapshot.revision, id: entry.id, occurrence_date: entry.occurrence_date });
                      setError(result.status === "error" ? calendarError(t, result.error) : "");
                    }}>{t("calendar.join")}</button>}
                    <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={() => setChange({ occurrence: entry, fields: entry.fields })}>{t("calendar.edit")}</button>
                    <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={() => setMeeting(entry)}>{t("calendar.meeting")}</button>
                    {canMeet
                      ? others.length > 0 && <HudActionMenu label={t("calendar.more")} density="sm" side="bottom" items={others} />
                      : others.filter((item) => item.primary).map((item) => <button key={item.id} type="button"
                        className="luna-btn luna-btn--primary luna-btn--sm" onClick={item.onSelect}>{item.label}</button>)}
                  </div>}
                </li>
                );
              })}
            </ul>}
        </section>
      </div>}
    </div>
  );
}

function EventEditor({ value, revision, close, onError }: {
  value: Change;
  revision: number;
  close: () => void;
  onError: (message: string) => void;
}) {
  const { t } = useTranslation("workspace");
  const repeated = !!value.occurrence?.series.repeat;
  const [scope, setScope] = useState<Scope>(repeated ? "instance" : "series");
  const [fields, setFields] = useState(value.fields);
  const [custom, setCustom] = useState(() => repeatChoice(value.fields.repeat) === "custom");
  const times = useRef({ start: "09:00", end: "10:00", midnight: false });
  // 点进开始那一格时的时长。键盘一位一位改月份、年份会经过半截的日期，按那时量就全错了。
  const length = useRef(0);
  const [deleting, setDeleting] = useState(false);
  const [expectedRevision] = useState(revision);
  const [busy, setBusy] = useState(false);
  const patch = (delta: Partial<EventFields>) => setFields((current) => ({ ...current, ...delta }));
  const setRepeat = useCallback((repeat: Recurrence | null) => setFields((current) => ({ ...current, repeat })), []);
  const submit = async (remove: boolean) => {
    if (busy) return;
    setBusy(true);
    const result = await commands.calendarEdit({
      revision: expectedRevision, id: value.occurrence?.id ?? null, fields: remove ? null : fields,
      occurrence_date: scope === "instance" ? value.occurrence?.occurrence_date ?? null : null,
    });
    setBusy(false);
    if (result.status === "ok") close();
    else onError(calendarError(t, result.error));
  };
  return (
    <form className="luna-calendar__form" onSubmit={(event) => { event.preventDefault(); void submit(false); }}>
      <h3>{t(value.occurrence ? "calendar.edit" : "calendar.add")}</h3>
      {repeated && <label>{t("calendar.scope")}
        <SelectBox value={scope} onChange={(event) => {
          const next = event.currentTarget.value as Scope;
          times.current = { start: "09:00", end: "10:00", midnight: false };
          setDeleting(false);
          setScope(next); setFields(next === "series" && value.occurrence ? value.occurrence.series : value.fields);
          setCustom(next === "series" && repeatChoice(value.occurrence?.series.repeat ?? null) === "custom");
        }}>
          <option value="instance">{t("calendar.instance")}</option>
          <option value="series">{t("calendar.series")}</option>
        </SelectBox>
      </label>}
      <label>{t("calendar.eventTitle")}<input className="luna-input" required maxLength={160}
        value={fields.title} onChange={(event) => patch({ title: event.currentTarget.value })} /></label>
      <label className="luna-calendar__check"><input type="checkbox" checked={fields.all_day} onChange={(event) => {
        const allDay = event.currentTarget.checked;
        const start = fields.start.slice(0, 10);
        const end = fields.end.slice(0, 10);
        if (allDay) {
          const midnight = fields.end.endsWith("T00:00") && end > start;
          times.current = { start: fields.start.slice(11), end: fields.end.slice(11), midnight };
          patch({ all_day: true, start, end: midnight ? end : shiftDay(end, 1) });
        } else {
          const last = times.current.midnight ? end : shiftDay(end, -1);
          patch({ all_day: false, start: start && `${start}T${times.current.start || "09:00"}`,
            end: last && `${last}T${times.current.end || "10:00"}` });
        }
      }} />{t("calendar.allDay")}</label>
      <label>{t("calendar.start")}<input className="luna-input" required type={fields.all_day ? "date" : "datetime-local"}
        value={fields.start} onChange={(event) => {
          const start = event.currentTarget.value;
          patch({ start, end: endFollowing(start, fields, length.current) });
        }} onFocus={() => {
          length.current = eventTime(fields.end, fields.all_day) - eventTime(fields.start, fields.all_day);
        }} /></label>
      <label>{t("calendar.end")}<input className="luna-input" required type={fields.all_day ? "date" : "datetime-local"}
        value={fields.all_day ? shiftDay(fields.end, -1) : fields.end} onChange={(event) => {
          const end = event.currentTarget.value;
          patch({ end: fields.all_day ? shiftDay(end, 1) : end });
        }} /></label>
      {scope === "series" && <RepeatEditor fields={fields} custom={custom} setCustom={setCustom}
        onChange={setRepeat} />}
      <details>
        <summary>{t("calendar.more")}</summary>
        <label>{t(fields.all_day ? "calendar.reminderMorning" : "calendar.reminder")}
          <SelectBox value={fields.reminder_minutes ?? ""} onChange={(event) => {
            const minutes = event.currentTarget.value;
            patch({ reminder_minutes: minutes === "" ? null : Number(minutes) });
          }}>
            <option value="">{t("calendar.reminderOff")}</option>
            <option value="0">{t("calendar.reminderAt")}</option>
            {[5, 15, 30].map((minutes) => <option key={minutes} value={minutes}>
              {t("calendar.reminderEarly", { minutes })}
            </option>)}
          </SelectBox>
        </label>
        <label>{t("calendar.zone")}<input className="luna-input" required value={fields.zone} onChange={(event) => patch({ zone: event.currentTarget.value })} /></label>
        <label>{t("calendar.location")}<input className="luna-input" value={fields.location} onChange={(event) => patch({ location: event.currentTarget.value })} /></label>
        <label>{t("calendar.link")}<input className="luna-input" type="url" value={fields.meeting_url}
          onChange={(event) => patch({ meeting_url: event.currentTarget.value })} /></label>
        <label>{t("calendar.notes")}<textarea className="luna-input" value={fields.notes} onChange={(event) => patch({ notes: event.currentTarget.value })} /></label>
      </details>
      <div className="luna-calendar__actions">
        <button type="button" className="luna-btn luna-btn--secondary" disabled={busy} onClick={close}>{t("calendar.cancel")}</button>
        <button type="submit" className="luna-btn luna-btn--primary" disabled={busy}>{t("calendar.save")}</button>
        {value.occurrence && <button type="button" className="luna-btn luna-btn--danger-subtle" disabled={busy}
          onClick={() => deleting ? void submit(true) : setDeleting(true)}>
          {t(deleting ? "calendar.confirmDelete" : "calendar.delete")}
        </button>}
      </div>
    </form>
  );
}

function MeetingEditor({ target, snapshot, close, onError }: {
  target: Occurrence | "defaults";
  snapshot: Snapshot;
  close: () => void;
  onError: (message: string) => void;
}) {
  const { t } = useTranslation("workspace");
  const repeated = target !== "defaults" && !!target.series.repeat;
  const [scope, setScope] = useState<Scope>(repeated ? "instance" : "series");
  const [settings, setSettings] = useState(target === "defaults" ? snapshot.defaults : target.settings);
  const [choice, setChoice] = useState("");
  const [expectedRevision] = useState(snapshot.revision);
  const [applied, setApplied] = useState<{ id: string; version: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const preset = snapshot.presets.find((option) => option.id === choice);
  const pending = !!choice && !applied;
  const update = (delta: Partial<MeetingSettings>) => {
    setChoice("");
    setSettings((current) => ({ ...current, ...delta }));
    setApplied(null);
  };
  const apply = async (id: string, language: string | null) => {
    setChoice(id);
    setApplied(null);
    onError("");
    const option = snapshot.presets.find((item) => item.id === id);
    if (!option || (option.requires_language && !language)) return;
    setBusy(true);
    const version = snapshot.package_version;
    const result = await commands.calendarPreviewPreset(id, version, { ...settings, translation_language: language });
    setBusy(false);
    if (result.status === "ok") {
      setSettings(result.data);
      setApplied({ id, version });
    } else {
      setChoice("");
      onError(calendarError(t, result.error));
    }
  };
  const save = async (inherit: boolean) => {
    setBusy(true);
    const result = await commands.calendarSaveMeeting({
      revision: expectedRevision,
      id: target === "defaults" ? null : target.id,
      occurrence_date: target !== "defaults" && scope === "instance" ? target.occurrence_date : null,
      settings: inherit ? null : settings,
      preset: inherit ? null : applied?.id ?? null,
      package_version: inherit ? null : applied?.version ?? null,
    });
    setBusy(false);
    if (result.status === "ok") close();
    else onError(calendarError(t, result.error));
  };
  const submit = (event: FormEvent<HTMLFormElement>) => { event.preventDefault(); if (!busy && !pending) void save(false); };
  const mode = settings.mode;
  return (
    <form className="luna-calendar__form" onSubmit={submit}>
      <h3>{t(target === "defaults" ? "calendar.defaults" : "calendar.meeting")}</h3>
      {target !== "defaults" && <strong>{target.fields.title}</strong>}
      {repeated && <label>{t("calendar.scope")}<SelectBox value={scope}
        onChange={(event) => setScope(event.currentTarget.value as Scope)}>
        <option value="instance">{t("calendar.instance")}</option>
        <option value="series">{t("calendar.series")}</option>
      </SelectBox></label>}
      <label>{t("calendar.preset")}<SelectBox disabled={busy} value={choice} onChange={(event) => void apply(event.currentTarget.value, settings.translation_language)}>
        <option value="">{t("calendar.choosePreset")}</option>
        {snapshot.presets.map((option) => <option key={option.id} value={option.id}>{t(`calendar.presets.${option.id}`)}</option>)}
      </SelectBox></label>
      <label>{t("calendar.mode")}<SelectBox disabled={busy || pending} value={mode} onChange={(event) => {
        const next = event.currentTarget.value as MeetingSettings["mode"];
        update({
          mode: next,
          translation_language: next === "off" || next === "audio_only" ? null : settings.translation_language,
          organize: next === "after_meeting" || next === "live_and_save" ? settings.organize : "off",
        });
      }}>
        {(["off", "audio_only", "after_meeting", "live_and_save", "captions_only"] as const)
          .map((id) => <option key={id} value={id}>{t(`calendar.modes.${id}`)}</option>)}
      </SelectBox></label>
      {(preset?.requires_language || (mode !== "off" && mode !== "audio_only")) && <label>{t("calendar.language")}
        <SelectBox disabled={busy} value={settings.translation_language ?? ""} onChange={(event) => {
          const language = event.currentTarget.value || null;
          if (preset?.requires_language && language) void apply(choice, language);
          else update({ translation_language: language });
        }}>
          <option value="" disabled={pending}>{t(pending ? "calendar.chooseLanguage" : "calendar.modes.off")}</option>
          {["en", "zh", "es", "fr", "ja", "ko", "de"].map((id) =>
            <option key={id} value={id}>{t(`calendar.languages.${id}`)}</option>)}
        </SelectBox>
      </label>}
      {(mode === "after_meeting" || mode === "live_and_save") && <label>{t("calendar.organize")}
        <SelectBox disabled={busy || pending} value={settings.organize} onChange={(event) => update({ organize: event.currentTarget.value as MeetingSettings["organize"] })}>
          {(["off", "prompt", "meeting_minutes"] as const).map((id) =>
            <option key={id} value={id}>{t(`calendar.organizers.${id}`)}</option>)}
        </SelectBox>
      </label>}
      {(mode === "audio_only" || mode === "after_meeting" || mode === "live_and_save") && <p>{t("calendar.timingHint")}</p>}
      {(mode === "audio_only" || mode === "after_meeting" || mode === "live_and_save") && <details>
        <summary>{t("calendar.timing")}</summary>
        <label>{t("calendar.early")}<input className="luna-input" disabled={busy || pending} type="number" min={0} max={600} required value={settings.start_early_seconds}
          onChange={(event) => update({ start_early_seconds: Number(event.currentTarget.value) })} /></label>
        <label>{t("calendar.late")}<input className="luna-input" disabled={busy || pending} type="number" min={0} max={120} required value={settings.stop_late_minutes}
          onChange={(event) => update({ stop_late_minutes: Number(event.currentTarget.value) })} /></label>
      </details>}
      <div className="luna-calendar__actions">
        <button type="button" className="luna-btn luna-btn--secondary" disabled={busy} onClick={close}>{t("calendar.cancel")}</button>
        <button type="submit" className="luna-btn luna-btn--primary" disabled={busy || pending}>{t("calendar.save")}</button>
        {target !== "defaults" && !target.settings_inherited && <button type="button" className="luna-btn luna-btn--secondary" disabled={busy} onClick={() => void save(true)}>
          {t("calendar.inherit")}
        </button>}
      </div>
    </form>
  );
}

function RepeatEditor({ fields, custom, setCustom, onChange }: {
  fields: EventFields;
  custom: boolean;
  setCustom: (custom: boolean) => void;
  onChange: (rule: Recurrence | null) => void;
}) {
  const { t, i18n } = useTranslation("workspace");
  const rule = fields.repeat;
  const [preview, setPreview] = useState<RepeatPreview | null>(null);
  useEffect(() => {
    if (!rule) return;
    let live = true;
    void commands.calendarRepeatPreview(fields.start, fields.all_day, rule).then((result) => {
      if (!live) return;
      const next = result.status === "ok" ? result.data : null;
      setPreview(next);
      // 改了起始日后宿主不再提供原来的「第几个 / 最后一个」，回到按日，免得下拉停在一个不存在的选项上。
      if (next && ((rule.monthly === "weekday" && !next.nth) || (rule.monthly === "last_weekday" && !next.last))) {
        onChange({ ...rule, monthly: "day" });
      }
    });
    return () => { live = false; };
  }, [fields.start, fields.all_day, rule, onChange]);
  const locale = i18n.resolvedLanguage ?? i18n.language;
  const format = (value: string, options: Intl.DateTimeFormatOptions) =>
    new Intl.DateTimeFormat(locale, { ...options, timeZone: "UTC" }).format(new Date(value + "T00:00:00Z"));
  // 2024-01-01 是周一：与规则里 0 = 周一 对齐。
  const weekdayName = (day: number, weekday: "short" | "long") => format(`2024-01-0${day + 1}`, { weekday });
  const startDate = fields.start.slice(0, 10);
  const choice: RepeatChoice = custom ? "custom" : repeatChoice(rule);
  const update = (delta: Partial<Recurrence>) => rule && onChange({ ...rule, ...delta });
  const choose = (next: RepeatChoice) => {
    setCustom(next === "custom");
    if (next === "never") onChange(null);
    else if (next !== "custom") onChange({ until: null, count: null, ...rule, ...REPEAT_PRESETS[next], interval: 1 });
    else if (!rule) onChange({ until: null, count: null, ...REPEAT_PRESETS.daily, interval: 1 });
  };
  const end = !rule ? "never" : rule.until !== null ? "until" : rule.count !== null ? "count" : "never";
  const effective = rule?.weekdays.length ? rule.weekdays : preview ? [preview.weekday] : [];
  return <>
    <label>{t("calendar.repeat")}
      <SelectBox value={choice} onChange={(event) => choose(event.currentTarget.value as RepeatChoice)}>
        {(["never", "daily", "weekdays", "weekly", "monthly", "custom"] as const).map((id) =>
          <option key={id} value={id}>{t(`calendar.repeatOptions.${id}`)}</option>)}
      </SelectBox>
    </label>
    {rule && custom && <>
      <div className="luna-calendar__inline">
        <label>{t("calendar.every")}<input className="luna-input" type="number" min={1} max={99} required value={rule.interval}
          onChange={(event) => update({ interval: Number(event.currentTarget.value) })} /></label>
        <SelectBox ariaLabel={t("calendar.unit")} value={rule.frequency} onChange={(event) =>
          update(UNIT_SHAPES[event.currentTarget.value as Recurrence["frequency"]])}>
          {(["daily", "weekly", "monthly"] as const).map((id) =>
            <option key={id} value={id}>{t(`calendar.units.${id}`)}</option>)}
        </SelectBox>
      </div>
      {rule.frequency === "weekly" && <div role="group" aria-label={t("calendar.repeatOn")} className="luna-calendar__weekdays">
        {Array.from({ length: 7 }, (_, day) => {
          const pressed = effective.includes(day);
          return <button key={day} type="button" className="luna-pill-toggle" aria-pressed={pressed}
            aria-label={weekdayName(day, "long")} disabled={!preview || (pressed && effective.length === 1)}
            onClick={() => update({ weekdays: pressed ? effective.filter((d) => d !== day) : [...effective, day].sort((a, b) => a - b) })}>
            {weekdayName(day, "short")}
          </button>;
        })}
      </div>}
      {rule.frequency === "monthly" && <label>{t("calendar.monthlyOn")}
        <SelectBox value={rule.monthly ?? "day"} onChange={(event) => update({ monthly: event.currentTarget.value as Recurrence["monthly"] })}>
          <option value="day">{t("calendar.monthlyDay", { day: Number(startDate.slice(8)) })}</option>
          {preview?.nth ? <option value="weekday">{t("calendar.monthlyWeekday", {
            ordinal: t(`calendar.ordinals.${preview.nth}`), weekday: weekdayName(preview.weekday, "long"),
          })}</option> : null}
          {preview?.last && <option value="last_weekday">{t("calendar.monthlyLast", { weekday: weekdayName(preview.weekday, "long") })}</option>}
        </SelectBox>
      </label>}
    </>}
    {rule && <>
      <label>{t("calendar.ends")}
        <SelectBox value={end} onChange={(event) => {
          const next = event.currentTarget.value;
          update({ until: next === "until" ? preview?.dates[preview.dates.length - 1] ?? startDate : null, count: next === "count" ? 10 : null });
        }}>
          {(["never", "until", "count"] as const).map((id) =>
            <option key={id} value={id}>{t(`calendar.endOptions.${id}`)}</option>)}
        </SelectBox>
      </label>
      {end === "until" && <label>{t("calendar.endDate")}<input className="luna-input" type="date" required min={startDate}
        value={rule.until ?? ""} onChange={(event) => update({ until: event.currentTarget.value })} /></label>}
      {end === "count" && <label>{t("calendar.endCount")}<input className="luna-input" type="number" min={1} max={999} required
        value={rule.count ?? ""} onChange={(event) => update({ count: Number(event.currentTarget.value) })} /></label>}
      {!!preview?.dates.length && <p role="status">{t("calendar.upcoming", {
        dates: preview.dates.map((date) => format(date, { month: "short", day: "numeric", weekday: "short" })).join(" · "),
      })}</p>}
    </>}
  </>;
}
