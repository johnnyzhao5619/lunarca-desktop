import { useEffect, useRef, useState, type FormEvent } from "react";
import { useTranslation } from "react-i18next";
import { isImeKeyEvent } from "../../lib/ime-key-event";
import { CalendarIcon, ChevronLeftIcon, ChevronRightIcon, PlusIcon } from "@lunarca/editor-core/Icon";
import { commands, events, type BookingAction, type EventFields, type MeetingSettings, type Occurrence, type Snapshot, type SourceAction } from "../../ipc/bindings";
import { SelectBox } from "../../components/ui/SelectBox";
import { IconButton } from "../../components/ui/IconButton";
import { useDialogBehavior } from "../../hooks/use-dialog-behavior";
import { useVaultReload } from "../../hooks/use-vault-reload";

type Change = { occurrence?: Occurrence; fields: EventFields };
type Scope = "series" | "instance";

type CalendarCopy = ReturnType<typeof useTranslation<"workspace">>["t"];

function calendarError(t: CalendarCopy, code: string) {
  return t(code === "CALENDAR_CHANGED" ? "calendar.changed"
    : code === "CALENDAR_LOCK_UNKNOWN" ? "calendar.lockUnknown"
    : code === "CALENDAR_CAPTURE_UNAVAILABLE" ? "calendar.captureUnavailable"
    : code === "CALENDAR_STRICT_LOCAL" ? "calendar.localOnly"
    : code === "CALENDAR_INVALID" ? "calendar.invalid" : "calendar.unavailable");
}

function shiftDay(value: string, by: number) {
  const date = new Date(value + "T00:00:00Z");
  date.setUTCDate(date.getUTCDate() + by);
  return Number.isNaN(date.getTime()) ? value : date.toISOString().slice(0, 10);
}

export function CalendarEntry({ enabled }: { enabled: boolean }) {
  const { t } = useTranslation("workspace");
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const ref = useDialogBehavior<HTMLDivElement>({
    enabled: enabled && open, modal: false, onClose: () => setOpen(false),
  });
  useEffect(() => { if (!enabled) setOpen(false); }, [enabled]);
  if (!enabled) return null;
  return (
    <div ref={ref} className="luna-calendar-entry">
      <IconButton
        ref={trigger}
        className="luna-workspace__tool-button"
        label={t("calendar.quick")}
        icon={<CalendarIcon />}
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => {
          if (!open && document.activeElement === document.body) trigger.current?.focus();
          setOpen((current) => !current);
        }}
      />
      {open && <CalendarPopover onClose={() => setOpen(false)} />}
    </div>
  );
}

function CalendarPopover({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation("workspace");
  return (
    <div className="luna-calendar-popover" role="dialog" aria-label={t("calendar.title")}>
      <CalendarSurface onOpenFull={async (date) => {
        const result = await commands.calendarOpen(date);
        if (result.status === "ok") onClose();
        return result;
      }} />
    </div>
  );
}

export function CalendarWindow() {
  const { t } = useTranslation("workspace");
  const [initial, setInitial] = useState<string | null | undefined>();
  useEffect(() => {
    let alive = true;
    void commands.calendarWindowDate().then((date) => { if (alive) setInitial(date); });
    return () => { alive = false; };
  }, []);
  if (initial === undefined) return <p role="status">{t("calendar.loading")}</p>;
  return (
    <main className="luna-calendar-window" aria-label={t("calendar.title")}>
      <CalendarSurface initialDate={initial} />
    </main>
  );
}

function CalendarSurface({ initialDate = null, onOpenFull }: {
  initialDate?: string | null;
  onOpenFull?: typeof commands.calendarOpen;
}) {
  const { t, i18n } = useTranslation("workspace");
  const [date, setDate] = useState(initialDate);
  const editingRef = useRef(false);
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [generation, setGeneration] = useState(0);
  const [change, setChange] = useState<Change | null>(null);
  const [disconnect, setDisconnect] = useState<string | null>(null);
  const [sourceBusy, setSourceBusy] = useState(false);
  const [confirmPlan, setConfirmPlan] = useState<Occurrence | null>(null);
  const [meeting, setMeeting] = useState<Occurrence | "defaults" | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    if (onOpenFull) return;
    const off = events.calendarWindowOpened.listen(({ payload }) => {
      // 活动栏只唤起窗口；面板可指定日期，不能覆盖未保存的表单。
      if (payload.date && !editingRef.current) {
        setError("");
        setDate(payload.date);
      }
    });
    return () => { void off.then((dispose) => dispose()); };
  }, [onOpenFull]);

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
      if ([
        "apps.enabled", "privacy.strict_local", "recording.input_device", "recording.capture_source",
        "provider.remote_asr_enabled", "ai.route_strategy", "ai.assignment.realtime_asr", "ai.assignment.batch_asr",
      ].includes(payload.key)) {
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
    void commands.calendarSnapshot(date).then((result) => {
      if (!live) return;
      if (result.status === "ok") {
        setSnapshot(result.data);
      } else {
        setSnapshot(null);
        setError(calendarError(t, result.error));
      }
    });
    return () => { live = false; };
  }, [date, generation, t]);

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
  const finished = () => {
    focusDate.current = snapshot?.selected_date ?? null;
    setChange(null);
    setMeeting(null);
    setError("");
    setGeneration((value) => value + 1);
  };
  if (!snapshot) return (
    <div className="luna-calendar">
      <p role="status">{error || t("calendar.loading")}</p>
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
  if (editing) return (
    <div className="luna-calendar" ref={editor} onKeyDown={(event) => {
      if (event.key === "Escape" && !isImeKeyEvent(event.nativeEvent)) {
        event.stopPropagation();
        finished();
      }
    }}>
      {error && <p role="alert">{error}</p>}
      {change
        ? <EventEditor value={change} revision={snapshot.revision} close={finished} onError={setError} />
        : meeting && <MeetingEditor target={meeting} snapshot={snapshot} close={finished} onError={setError} />}
    </div>
  );
  return (
    <div className="luna-calendar">
      <header className="luna-calendar__heading">
        <CalendarIcon />
        <h2>{t("calendar.title")}</h2>
        <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => setMeeting("defaults")}>{t("calendar.defaults")}</button>
        {(snapshot.has_plans || snapshot.automation_paused) && <button type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          onClick={() => void book(snapshot.automation_paused ? "resume" : "pause")}>
          {t(snapshot.automation_paused ? "calendar.resume" : "calendar.pause")}
        </button>}
        {onOpenFull && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={() => {
          void onOpenFull(snapshot.selected_date).then((result) => {
            if (result.status === "error") setError(calendarError(t, result.error));
          });
        }}>{t("calendar.full")}</button>}
      </header>
      {error && <p role="alert">{error}</p>}
      <div className="luna-calendar__body">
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
                  onKeyDown={(event) => {
                    const offset = new Map([["ArrowLeft", -1], ["ArrowRight", 1], ["ArrowUp", -7], ["ArrowDown", 7]]).get(event.key);
                    if (!offset || event.altKey || event.metaKey || event.ctrlKey) return;
                    event.preventDefault();
                    focusDate.current = shiftDay(day.date, offset);
                    pickDate(focusDate.current);
                  }}
                  onClick={() => pickDate(day.date)}
                >{day.day}</button>
              );
            })}
          </div>
          {!onOpenFull && snapshot.connections.length > 0 && (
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
          {snapshot.events.length === 0 ? <p className="luna-calendar__empty">{t("calendar.empty")}</p> :
            <ul className="luna-calendar__agenda">
              {snapshot.events.map((entry) => (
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
                    {entry.series.repeat !== "never" && <> · {t(`calendar.repeatOptions.${entry.series.repeat}`)}</>}
                    {entry.settings.mode !== "off" && <> · {t(`calendar.modes.${entry.settings.mode}`)}</>}
                  </p>
                  {entry.source?.feeds.map((feed, index) => (
                    <p key={index}>
                      {t(`calendar.provider.${feed.provider}`)} · {t(feed.failed ? "calendar.syncFailed" : "calendar.synced", {
                        time: planTime.format(new Date(feed.synced_at)),
                      })}
                    </p>
                  ))}
                  {entry.automation && <div>
                    {entry.automation.status === "missed" || entry.automation.status === "skipped"
                      ? <p>{t(`calendar.plan.${entry.automation.status}`)}</p>
                      : <>
                        <p>{t(`calendar.plan.${entry.automation.status}`)} · {planTime.formatRange(
                          new Date(entry.automation.start), new Date(entry.automation.stop),
                        )}</p>
                        {entry.automation.status === "available" && !snapshot.automation_paused && (
                          confirmPlan === entry ? <>
                            <p>{t(entry.settings.mode === "audio_only" ? "calendar.scopeNotice"
                              : entry.automation.audio_to_server ? "calendar.scopeServerAudio" : "calendar.scopeLocalAudio")}</p>
                            <button type="button" className="luna-btn luna-btn--primary luna-btn--sm"
                              onClick={() => void book("arm", entry)}>{t("calendar.arm")}</button>
                            <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                              onClick={() => setConfirmPlan(null)}>{t("calendar.cancel")}</button>
                          </> : <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                            onClick={() => setConfirmPlan(entry)}>{t("calendar.schedule")}</button>
                        )}
                        {entry.automation.status === "armed" && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                          onClick={() => void book("skip", entry)}>{t("calendar.skip")}</button>}
                        {entry.automation.status === "claimed" && <>
                          <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                            onClick={() => void book("extend", entry)}>{t("calendar.extend")}</button>
                          <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                            onClick={() => void book("take_over", entry)}>{t("calendar.takeOver")}</button>
                        </>}
                      </>}
                  </div>}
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
                  {!entry.source && <div className="luna-calendar__heading">
                    {entry.twin && <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      disabled={snapshot.automation_paused && (entry.twin === "arm" || entry.twin === "start")}
                      onClick={() => {
                        if (entry.twin === "install") void openResult("apps://voice_clone");
                        else if (entry.twin === "setup" || entry.twin === "view") void openResult("voice_clone://");
                        else void book(entry.twin === "cancel" ? "skip_twin" : "arm_twin", entry);
                      }}>{t(`calendar.twin.${entry.twin}`)}</button>}
                    {entry.fields.meeting_url && <button type="button" className="luna-btn luna-btn--primary luna-btn--sm" onClick={async () => {
                      const result = await commands.calendarJoin({ revision: snapshot.revision, id: entry.id, occurrence_date: entry.occurrence_date });
                      setError(result.status === "error" ? calendarError(t, result.error) : "");
                    }}>{t("calendar.join")}</button>}
                    <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={() => setChange({ occurrence: entry, fields: entry.fields })}>{t("calendar.edit")}</button>
                    <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm"
                      onClick={() => setMeeting(entry)}>{t("calendar.meeting")}</button>
                    {(entry.can_record || entry.settings.mode === "captions_only") && entry.automation?.status !== "claimed" && <button type="button" className="luna-btn luna-btn--primary luna-btn--sm" onClick={async () => {
                      const result = await commands.calendarRecord({ revision: snapshot.revision, id: entry.id, occurrence_date: entry.occurrence_date });
                      setError(result.status === "error" ? calendarError(t, result.error) : "");
                    }}>{t(entry.settings.mode === "captions_only" ? "calendar.captionNow" : "calendar.recordNow")}</button>}
                  </div>}
                </li>
              ))}
            </ul>}
        </section>
      </div>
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
  const repeated = value.occurrence?.series.repeat !== undefined && value.occurrence.series.repeat !== "never";
  const [scope, setScope] = useState<Scope>(repeated ? "instance" : "series");
  const [fields, setFields] = useState(value.fields);
  const times = useRef({ start: "09:00", end: "10:00", midnight: false });
  const [deleting, setDeleting] = useState(false);
  const [expectedRevision] = useState(revision);
  const [busy, setBusy] = useState(false);
  const patch = (delta: Partial<EventFields>) => setFields((current) => ({ ...current, ...delta }));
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
        value={fields.start} onChange={(event) => patch({ start: event.currentTarget.value })} /></label>
      <label>{t("calendar.end")}<input className="luna-input" required type={fields.all_day ? "date" : "datetime-local"}
        value={fields.all_day ? shiftDay(fields.end, -1) : fields.end} onChange={(event) => {
          const end = event.currentTarget.value;
          patch({ end: fields.all_day ? shiftDay(end, 1) : end });
        }} /></label>
      {scope === "series" && <label>{t("calendar.repeat")}
        <SelectBox value={fields.repeat} onChange={(event) => patch({ repeat: event.currentTarget.value as EventFields["repeat"] })}>
          {(["never", "daily", "weekdays", "weekly"] as const).map((id) =>
            <option key={id} value={id}>{t(`calendar.repeatOptions.${id}`)}</option>)}
        </SelectBox>
      </label>}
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
  const repeated = target !== "defaults" && target.series.repeat !== "never";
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
