/**
 * 完整日历窗口的周 / 月视图（PRD-24-018）。日程、它们落在哪天、看的人所在时区的墙钟、是否只读
 * 都来自 Rust 快照（TDD-20 §1）；这里只把它们摆成格子，并把点选 / 拖动换成与表单同一条命令。
 *
 * 拖动走全应用共用的指针拖拽基元：周视图选时段新建、拖动本地日程改期、拉下边改结束，都吸附
 * 到 15 分钟；外部日程只读（PRD-24-005）。拖动能做的事表单与键盘都能做。
 */

import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import type { Occurrence, Snapshot } from "../../ipc/bindings";
import { cssVariables, type CssVariables } from "../../lib/css-variables";
import { weekdayNames } from "../../lib/format-datetime";
import { DRAG_GHOST_OFFSET_PX, DROP_ID_ATTR, usePointerDrag } from "@lunarca/editor-core/pointer-drag";
import { DAY_MINUTES, SNAP_MINUTES, layoutLanes, minuteAt, shiftWall, snap, wallMinutes } from "./calendar-time";

/** 月视图每天直接列几条，其余折成「还有 N 个」。 */
const MONTH_CHIPS = 3;
const SLOT = "calendar-slot:";
const ALL_DAY = "calendar-all-day:";
/** 打开时滚到几点：比 8 时早一点，「8时」的标签才整行露出。 */
const FIRST_HOUR = 7.75;

export interface CalendarViewProps {
  snapshot: Snapshot;
  locale: string;
  weekStart: 0 | 1;
  selectedDay: RefObject<HTMLButtonElement>;
  /** 方向键 / 翻页 / Enter（`onEnter` 是这一天按 Enter 做的事）。 */
  onDayKey: (event: KeyboardEvent<HTMLButtonElement>, date: string, onEnter: () => void) => void;
  onPick: (date: string) => void;
  /** 到日视图看这一天。 */
  onShowDay: (date: string) => void;
  /** 本地日程打开表单；外部日程到日视图看详情。 */
  onOpen: (entry: Occurrence, date: string) => void;
  /** 以看的人所在时区的墙钟预填新建表单。 */
  onCreate: (start: string, end: string) => void;
  /** 拖到的起止：看的人所在时区的墙钟（全天为日期），换回日程时区与改规则归 Rust。 */
  onMove: (entry: Occurrence, start: string, end: string) => void;
}

type Drag =
  | { kind: "create"; start: number }
  // `grab`：按下处距日程开始的分钟数，放下后保持它在指针下的同一处。
  | { kind: "move"; entry: Occurrence; grab: number }
  | { kind: "resize"; entry: Occurrence };

const wallOf = (minutes: number, dateOnly = false) => shiftWall(dateOnly ? "1970-01-01" : "1970-01-01T00:00", minutes);
const asDate = (wall: string) => new Date(wall.length === 10 ? `${wall}T00:00Z` : `${wall}:00Z`);

/** 落点 → 新的起止（看的人所在时区的墙钟分钟数）；不是可放的地方返回 `null`。 */
function dropSpan(drag: Drag, dropId: string | null, clientY: number): { start: number; end: number } | null {
  const allDay = !!dropId?.startsWith(ALL_DAY);
  if (!dropId || (!allDay && !dropId.startsWith(SLOT))) return null;
  if (drag.kind !== "create" && drag.entry.fields.all_day !== allDay) return null;
  const column = document.querySelector(`[${DROP_ID_ATTR}="${dropId}"]`);
  const at = wallMinutes(dropId.slice((allDay ? ALL_DAY : SLOT).length)) + (allDay || !column ? 0 : minuteAt(column, clientY));
  if (drag.kind === "create") {
    const [start, end] = [drag.start, snap(at)].sort((a, b) => a - b);
    return { start, end: Math.max(end, start + SNAP_MINUTES) };
  }
  const start = wallMinutes(drag.entry.local_start);
  const end = wallMinutes(drag.entry.local_end);
  if (drag.kind === "resize") return { start, end: Math.max(snap(at), start + SNAP_MINUTES) };
  const next = allDay ? at - drag.grab : snap(at - drag.grab);
  return { start: next, end: next + end - start };
}

function useEventDrag({ onCreate, onMove }: Pick<CalendarViewProps, "onCreate" | "onMove">) {
  // 松手紧跟着的那次 click 不是「打开」或「点选时段」。从拖动开始记到松手之后——按 Esc 取消的
  // 拖动没有放下回调，松手照样会来一次 click。
  const justDragged = useRef(false);
  const clearSoon = () => { window.setTimeout(() => { justDragged.current = false; }, 0); };
  const drag = usePointerDrag<Drag>((payload, dropId, point) => {
    // 拖动快过一帧时下面的 effect 没机会记，放下时补记。
    justDragged.current = true;
    clearSoon();
    const span = dropSpan(payload, dropId, point.y);
    if (!span) return;
    if (payload.kind === "create") {
      onCreate(wallOf(span.start), wallOf(span.end));
      return;
    }
    const { entry } = payload;
    if (span.start === wallMinutes(entry.local_start) && span.end === wallMinutes(entry.local_end)) return;
    onMove(entry, wallOf(span.start, entry.fields.all_day), wallOf(span.end, entry.fields.all_day));
  });
  const dragging = drag.payload !== null;
  useEffect(() => {
    if (!dragging) return;
    justDragged.current = true;
    window.addEventListener("pointerup", clearSoon, { once: true });
  }, [dragging]);
  return { drag, justDragged };
}

function DragGhost({ drag, locale }: { drag: ReturnType<typeof useEventDrag>["drag"]; locale: string }) {
  const { t } = useTranslation("workspace");
  if (!drag.payload) return null;
  const span = dropSpan(drag.payload, drag.dropId, drag.position.y);
  const dateOnly = drag.payload.kind !== "create" && drag.payload.entry.fields.all_day;
  const range = span && new Intl.DateTimeFormat(locale, dateOnly
    ? { month: "short", day: "numeric", timeZone: "UTC" }
    : { weekday: "short", hour: "numeric", minute: "2-digit", timeZone: "UTC" })
    .formatRange(asDate(wallOf(span.start, dateOnly)), asDate(wallOf(dateOnly ? span.end - DAY_MINUTES : span.end, dateOnly)));
  const title = drag.payload.kind === "create" ? t("calendar.add") : drag.payload.entry.fields.title || t("calendar.untitled");
  return (
    <div className="luna-drag-ghost" style={cssVariables({
      "--drag-x": `${drag.position.x + DRAG_GHOST_OFFSET_PX}px`,
      "--drag-y": `${drag.position.y + DRAG_GHOST_OFFSET_PX}px`,
    })}>{range ? `${title} · ${range}` : title}</div>
  );
}

function DayButton({ date, label, hasEvents, props, onEnter }: {
  date: string;
  label: string;
  hasEvents: boolean;
  props: CalendarViewProps;
  onEnter: () => void;
}) {
  const { t } = useTranslation("workspace");
  const { snapshot, locale, selectedDay, onDayKey, onPick } = props;
  const selected = snapshot.selected_date === date;
  const full = new Intl.DateTimeFormat(locale, { dateStyle: "full", timeZone: "UTC" }).format(asDate(date));
  return (
    <button type="button" className="luna-calendar-views__day" ref={selected ? selectedDay : null}
      aria-current={snapshot.today === date ? "date" : undefined} aria-pressed={selected} tabIndex={selected ? 0 : -1}
      aria-label={hasEvents ? t("calendar.withEvents", { date: full }) : full}
      onKeyDown={(event) => onDayKey(event, date, onEnter)} onClick={() => onPick(date)}>{label}</button>
  );
}

export function WeekView(props: CalendarViewProps) {
  const { t } = useTranslation("workspace");
  const { snapshot, locale, onOpen, onCreate, onShowDay } = props;
  const { drag, justDragged } = useEventDrag(props);
  const hours = useRef<HTMLDivElement>(null);
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 60_000);
    return () => window.clearInterval(timer);
  }, []);
  useEffect(() => {
    const body = hours.current;
    if (body) body.scrollTop = (body.scrollHeight * FIRST_HOUR) / 24;
  }, []);
  const hourLabel = new Intl.DateTimeFormat(locale, { hour: "numeric", timeZone: "UTC" });
  const time = new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit", timeZone: "UTC" });
  const head = new Intl.DateTimeFormat(locale, { weekday: "short", day: "numeric", timeZone: "UTC" });
  const nowMinute = now.getHours() * 60 + now.getMinutes();
  const grab = (event: PointerEvent<HTMLElement>, date: string, entry: Occurrence) => {
    const column = event.currentTarget.closest(`[${DROP_ID_ATTR}]`);
    const at = wallMinutes(date) + (entry.fields.all_day || !column ? 0 : minuteAt(column, event.clientY));
    drag.begin(event, { kind: "move", entry, grab: at - wallMinutes(entry.local_start) });
  };
  const block = (entry: Occurrence, date: string, className: string, place?: CssVariables) => (
    <button key={`${entry.id}/${entry.occurrence_date}`} type="button" className={className} style={place && cssVariables(place)}
      data-readonly={!!entry.source || undefined}
      data-dragging={(drag.payload?.kind !== "create" && drag.payload?.entry === entry) || undefined}
      onPointerDown={entry.source ? undefined : (event) => grab(event, date, entry)}
      onClick={() => { if (!justDragged.current) onOpen(entry, date); }}>
      <strong>{entry.fields.title || t("calendar.untitled")}</strong>
      {!entry.fields.all_day && <span>{time.formatRange(asDate(entry.local_start), asDate(entry.local_end))}</span>}
      {!entry.source && !entry.fields.all_day && <span data-resize aria-hidden="true" className="luna-calendar-week__resize"
        onPointerDown={(event) => {
          event.stopPropagation();
          drag.begin(event, { kind: "resize", entry });
        }} />}
    </button>
  );
  return (
    <div className="luna-calendar-week" data-drop-scope data-dragging={drag.payload !== null || undefined}>
      <div className="luna-calendar-week__grid">
        <div className="luna-calendar-week__row luna-calendar-week__row--head">
          <span />
          {snapshot.range.map((day) => (
            <DayButton key={day.date} date={day.date} label={head.format(asDate(day.date))} props={props}
              hasEvents={day.events.length > 0}
              onEnter={() => day.events.length ? onShowDay(day.date) : onCreate(day.date + snapshot.draft.start.slice(10), day.date + snapshot.draft.end.slice(10))} />
          ))}
        </div>
        <div className="luna-calendar-week__row luna-calendar-week__row--head">
          <span className="luna-calendar-week__label">{t("calendar.allDay")}</span>
          {snapshot.range.map((day) => (
            <div key={day.date} className="luna-calendar-week__all-day" data-drop-id={ALL_DAY + day.date}
              data-drop-target={drag.dropId === ALL_DAY + day.date || undefined}>
              {day.events.filter((entry) => entry.fields.all_day)
                .map((entry) => block(entry, day.date, "luna-calendar-views__chip"))}
            </div>
          ))}
        </div>
        <div ref={hours} className="luna-calendar-week__hours">
          <div className="luna-calendar-week__row">
            <div className="luna-calendar-week__labels" aria-hidden="true">
              {Array.from({ length: 24 }, (_, hour) => <span key={hour}>{hour > 0 && hourLabel.format(Date.UTC(2024, 0, 1, hour))}</span>)}
            </div>
            {snapshot.range.map((day) => {
              const base = wallMinutes(day.date);
              const timed = day.events.filter((entry) => !entry.fields.all_day);
              const clip = (wall: string) => Math.min(DAY_MINUTES, Math.max(0, wallMinutes(wall) - base));
              const spans = timed.map((entry) => ({ top: clip(entry.local_start), bottom: clip(entry.local_end) }));
              const lanes = layoutLanes(spans);
              return (
                <div key={day.date} className="luna-calendar-week__column" data-drop-id={SLOT + day.date}
                  data-drop-target={drag.dropId === SLOT + day.date || undefined}
                  onPointerDown={(event) => {
                    if (event.target !== event.currentTarget) return;
                    drag.begin(event, { kind: "create", start: base + Math.floor(minuteAt(event.currentTarget, event.clientY) / SNAP_MINUTES) * SNAP_MINUTES });
                  }}
                  onClick={(event) => {
                    if (event.target !== event.currentTarget || justDragged.current) return;
                    const start = base + Math.floor(minuteAt(event.currentTarget, event.clientY) / SNAP_MINUTES) * SNAP_MINUTES;
                    onCreate(wallOf(Math.min(start, base + DAY_MINUTES - 60)), wallOf(Math.min(start, base + DAY_MINUTES - 60) + 60));
                  }}>
                  {timed.map((entry, index) => block(entry, day.date, "luna-calendar-week__event", {
                    "--calendar-event-top": spans[index].top,
                    "--calendar-event-span": spans[index].bottom - spans[index].top,
                    "--calendar-event-lane": lanes[index].lane,
                    "--calendar-event-lanes": lanes[index].lanes,
                  }))}
                  {snapshot.today === day.date && <span className="luna-calendar-week__now" aria-hidden="true"
                    style={cssVariables({ "--calendar-event-top": nowMinute })} />}
                </div>
              );
            })}
          </div>
        </div>
      </div>
      <DragGhost drag={drag} locale={locale} />
    </div>
  );
}

export function MonthView(props: CalendarViewProps) {
  const { t } = useTranslation("workspace");
  const { snapshot, locale, weekStart, onOpen, onCreate, onShowDay } = props;
  const time = new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit", timeZone: "UTC" });
  const month = snapshot.selected_date.slice(0, 7);
  return (
    <div className="luna-calendar-month">
      {weekdayNames(locale, weekStart).map((name) => <span key={name} aria-hidden="true">{name}</span>)}
      {snapshot.range.map((day) => {
        const create = () => onCreate(day.date + snapshot.draft.start.slice(10), day.date + snapshot.draft.end.slice(10));
        return (
          <div key={day.date} className="luna-calendar-month__day" data-outside={day.date.slice(0, 7) !== month || undefined}
            onDoubleClick={(event) => {
              if (!(event.target instanceof Element) || !event.target.closest(".luna-calendar-views__chip, .luna-calendar-month__more")) create();
            }}>
            <DayButton date={day.date} label={String(Number(day.date.slice(8)))} props={props} hasEvents={day.events.length > 0}
              onEnter={day.events.length ? () => onShowDay(day.date) : create} />
            {day.events.slice(0, MONTH_CHIPS).map((entry) => (
              <button key={`${entry.id}/${entry.occurrence_date}`} type="button" className="luna-calendar-views__chip"
                data-readonly={!!entry.source || undefined} onClick={() => onOpen(entry, day.date)}>
                {!entry.fields.all_day && <span>{time.format(asDate(entry.local_start))}</span>}
                <strong>{entry.fields.title || t("calendar.untitled")}</strong>
              </button>
            ))}
            {day.events.length > MONTH_CHIPS && <button type="button" className="luna-calendar-month__more"
              onClick={() => onShowDay(day.date)}>{t("calendar.moreEvents", { count: day.events.length - MONTH_CHIPS })}</button>}
          </div>
        );
      })}
    </div>
  );
}
