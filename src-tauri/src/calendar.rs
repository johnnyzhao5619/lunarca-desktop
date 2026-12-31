//! Local calendar and explicit meeting settings (ADR-189).

use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::sync::Mutex;

use chrono::{Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use luna_content_schema::calendar::{MeetingPreset, Organize, PresetId, RecordingMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use specta::Type;
use tauri::{Manager as _, WebviewUrl, WebviewWindowBuilder};
use tauri_specta::Event as _;

use crate::ipc::AppState;

mod recurrence;
pub(crate) mod schedule;
use recurrence::{Frequency, Recurrence};
pub mod sync;

const FILE_NAME: &str = "calendar.json";
/// 日历文件格式版本。没有该字段的是 1.9.0 之前的文件，载入时就地升级。
const FILE_VERSION: u64 = 2;
pub(crate) const WINDOW: &str = "calendar";
const DATE: &str = "%Y-%m-%d";
const WALL_TIME: &str = "%Y-%m-%dT%H:%M";
const CONFLICT: &str = "CALENDAR_CHANGED";
const INVALID: &str = "CALENDAR_INVALID";
/// 整个系列拖不过去：平移后的重复规则不成立，或落不到放下的地方。
const RULE: &str = "CALENDAR_RULE";
/// 录过音的各次留在原来的日子，不能拿它们拖动整个系列。
const RECORDED: &str = "CALENDAR_RECORDED";
const STORAGE: &str = "CALENDAR_STORAGE";
const CAPTURE_UNAVAILABLE: &str = "CALENDAR_CAPTURE_UNAVAILABLE";

#[derive(Default)]
pub(crate) struct CalendarStore {
    pub(crate) reminders_changed: tokio::sync::Notify,
    storage: Mutex<()>,
    window: Mutex<()>,
    selected_date: Mutex<Option<String>>,
}

#[derive(Clone, Serialize, Deserialize, Type)]
pub(crate) struct EventFields {
    title: String,
    start: String,
    end: String,
    zone: String,
    all_day: bool,
    /// 空 = 不重复。
    repeat: Option<Recurrence>,
    location: String,
    meeting_url: String,
    reminder_minutes: Option<u16>,
    notes: String,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    Off,
    AudioOnly,
    AfterMeeting,
    LiveAndSave,
    CaptionsOnly,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Organizer {
    Off,
    Prompt,
    MeetingMinutes,
}

#[derive(Clone, Serialize, Deserialize, Type)]
pub(crate) struct MeetingSettings {
    mode: Mode,
    translation_language: Option<String>,
    organize: Organizer,
    start_early_seconds: u16,
    stop_late_minutes: u16,
}

impl Default for MeetingSettings {
    fn default() -> Self {
        Self {
            mode: Mode::Off,
            translation_language: None,
            organize: Organizer::Off,
            start_early_seconds: 30,
            stop_late_minutes: 0,
        }
    }
}

impl MeetingSettings {
    fn recordable(&self) -> bool {
        self.valid()
            && matches!(
                self.mode,
                Mode::AudioOnly | Mode::AfterMeeting | Mode::LiveAndSave
            )
    }

    /// 「开会」要听得到对方：不看这场平时怎么录，一律实时转写并保存；翻译、整理照原来的选。
    fn for_twin(&self) -> Self {
        Self {
            mode: Mode::LiveAndSave,
            ..self.clone()
        }
    }

    fn valid(&self) -> bool {
        let translation_allowed = matches!(
            self.mode,
            Mode::AfterMeeting | Mode::LiveAndSave | Mode::CaptionsOnly
        );
        let organizing_allowed = matches!(self.mode, Mode::AfterMeeting | Mode::LiveAndSave);
        self.translation_language.as_ref().is_none_or(|lang| {
            translation_allowed
                && matches!(
                    lang.as_str(),
                    "en" | "zh" | "es" | "fr" | "ja" | "ko" | "de"
                )
        }) && (self.organize == Organizer::Off || organizing_allowed)
            && self.start_early_seconds <= 600
            && self.stop_late_minutes <= 120
    }

    fn apply_preset(
        &mut self,
        preset: &MeetingPreset,
        language: &Option<String>,
    ) -> Result<(), String> {
        self.mode = match preset.recording {
            RecordingMode::AudioOnly => Mode::AudioOnly,
            RecordingMode::AfterMeeting => Mode::AfterMeeting,
            RecordingMode::LiveAndSave => Mode::LiveAndSave,
            RecordingMode::CaptionsOnly => Mode::CaptionsOnly,
        };
        self.organize = match preset.organize {
            Organize::Off => Organizer::Off,
            Organize::Prompt => Organizer::Prompt,
            Organize::MeetingMinutes => Organizer::MeetingMinutes,
        };
        self.translation_language = if preset.translation {
            Some(language.clone().ok_or_else(|| INVALID.to_owned())?)
        } else {
            None
        };
        if self.valid() {
            Ok(())
        } else {
            Err(INVALID.into())
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Series {
    fields: EventFields,
    settings: Option<MeetingSettings>,
    exceptions: BTreeMap<String, Exception>,
}

impl Series {
    /// 改整个系列：原实例已不在新规则里的单次例外随之丢弃（PRD-24-004）。
    fn retarget(&mut self, fields: EventFields) {
        self.exceptions
            .retain(|day, _| parse_date(day).is_ok_and(|day| repeats(&fields, day)));
        self.fields = fields;
    }

    /// 录过音的各次（原日期，升序）。
    fn recorded_days(&self, id: &str, recorded: &HashSet<String>) -> Vec<NaiveDate> {
        let Some((rule, (start, _))) = self.fields.repeat.as_ref().zip(bounds(&self.fields)) else {
            return Vec::new();
        };
        if recorded.is_empty() || !rule.valid(start.date()) {
            return Vec::new();
        }
        // 一次可以提前改期，也可以提前录，原日期都在今天之后；往后看一年。
        let last = Utc::now().date_naive() + chrono::Duration::days(366);
        rule.dates(start.date())
            .take_while(|day| *day <= last)
            .filter(|day| recorded.contains(&occurrence_id(id, &date_key(*day))))
            .collect()
    }

    /// 到 `last` 为止的部分拆成单独一条，自己只剩之后的（可能一次都没有）。
    fn split_after(&mut self, last: NaiveDate) -> Self {
        let next = date_key(last.succ_opt().unwrap_or(last));
        let mut past = self.clone();
        self.exceptions = past.exceptions.split_off(&next);
        if let Some(rule) = &mut past.fields.repeat {
            rule.until = Some(date_key(last));
            rule.count = None;
        }
        past
    }
}

/// 自 `from` 起剩下的部分；一次都不剩为空。
fn rest_of(fields: &EventFields, from: NaiveDate) -> Option<EventFields> {
    let start = bounds(fields)?.0.date();
    let Some(rule) = &fields.repeat else {
        return (start >= from).then(|| fields.clone());
    };
    let (first, rule) = rule.rest(start, from)?;
    Some(EventFields {
        repeat: Some(rule),
        ..on_date(fields, first)?
    })
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Exception {
    fields: Option<EventFields>,
    settings: Option<MeetingSettings>,
    deleted: bool,
}

#[derive(Default, Serialize, Deserialize)]
struct Calendar {
    revision: u32,
    defaults: MeetingSettings,
    events: BTreeMap<String, Series>,
    #[serde(skip)]
    sources: BTreeMap<String, sync::cache::CalendarSource>,
}

#[derive(Clone, Serialize, Type)]
pub(crate) struct Occurrence {
    source: Option<sync::cache::CalendarSource>,
    id: String,
    occurrence_date: String,
    fields: EventFields,
    series: EventFields,
    settings: MeetingSettings,
    settings_inherited: bool,
    start_utc: Option<String>,
    end_utc: Option<String>,
    /// 看的人所在时区的墙钟（全天为日期本身），周视图按它摆放（TDD-20 §1）。
    local_start: String,
    local_end: String,
    can_record: bool,
    results: Vec<MeetingResult>,
    next: bool,
    automation: Option<schedule::Projection>,
    meet: Option<schedule::MeetAction>,
}

#[derive(Clone, Serialize, Deserialize, Type)]
pub(crate) struct MeetingRecordingRequest {
    revision: u32,
    id: String,
    occurrence_date: String,
}

#[derive(Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub(crate) struct MeetingRecordingRequested(pub Option<MeetingLaunch>);

#[derive(Clone, Serialize, Deserialize, Type)]
pub(crate) struct MeetingLaunch {
    automatic: bool,
    /// 哪一场日程；从会议分身直接开会的没有。
    request: Option<MeetingRecordingRequest>,
    live: bool,
    /// 会议分身一起开。
    twin: bool,
    target: Option<String>,
}

pub(crate) struct MeetingRecording {
    pub(crate) window: schedule::Window,
    pub(crate) automatic: bool,
    pub(crate) live: bool,
    /// 「开会」：两路都录，会议分身一起开。
    pub(crate) twin: bool,
    pub(crate) transcribe: bool,
    pub(crate) target: Option<String>,
    pub(crate) organize: Organizer,
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) start: NaiveDateTime,
}

#[derive(Serialize, Type)]
pub(crate) struct MonthDay {
    date: String,
    day: u8,
    has_events: bool,
}

/// 完整窗口的视图（设置 `calendar.view`，PRD-24-018）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CalendarView {
    Day,
    Week,
    Month,
}

impl CalendarView {
    #[cfg(test)]
    fn key(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Week => "week",
            Self::Month => "month",
        }
    }

    /// 读不到或不认识（手改坏了的配置）→ 日视图。
    fn from_setting(value: Option<&str>) -> Self {
        match value {
            Some("week") => Self::Week,
            Some("month") => Self::Month,
            _ => Self::Day,
        }
    }
}

/// 周 / 月视图里的一天及与它相交的日程。
#[derive(Serialize, Type)]
pub(crate) struct RangeDay {
    date: String,
    events: Vec<Occurrence>,
}

/// 周 / 月视图要显示的整周区间：起始日与天数。`week_start` 0 = 周日，跟界面语言走。
fn visible_range(
    view: CalendarView,
    selected: NaiveDate,
    week_start: u8,
) -> Option<(NaiveDate, u64)> {
    let lead = |date: NaiveDate| {
        u64::from((date.weekday().num_days_from_sunday() + 7 - u32::from(week_start)) % 7)
    };
    match view {
        CalendarView::Day => None,
        CalendarView::Week => Some((selected.checked_sub_days(Days::new(lead(selected)))?, 7)),
        CalendarView::Month => {
            let first = selected.with_day(1)?;
            let days =
                (first.checked_add_months(chrono::Months::new(1))? - first).num_days() as u64;
            Some((
                first.checked_sub_days(Days::new(lead(first)))?,
                (lead(first) + days).div_ceil(7) * 7,
            ))
        }
    }
}

#[derive(Serialize, Type)]
pub(crate) struct Preset {
    id: String,
    requires_language: bool,
}

#[derive(Serialize, Type)]
pub(crate) struct Snapshot {
    revision: u32,
    automation_paused: bool,
    has_plans: bool,
    /// 实时转写由服务端做：预约「开会」前要说清音频会发出去。
    transcribes_on_server: bool,
    connections: Vec<sync::cache::CalendarConnection>,
    today: String,
    selected_date: String,
    previous_month: String,
    next_month: String,
    first_weekday: u8,
    days: Vec<MonthDay>,
    events: Vec<Occurrence>,
    view: CalendarView,
    /// 仅完整窗口的周 / 月视图有内容。
    range: Vec<RangeDay>,
    draft: EventFields,
    defaults: MeetingSettings,
    package_version: String,
    presets: Vec<Preset>,
}

#[derive(Clone, Serialize, Type, tauri_specta::Event)]
pub(crate) struct CalendarChanged;

#[derive(Clone, Serialize, Type, tauri_specta::Event)]
pub(crate) struct CalendarWindowOpened {
    date: Option<String>,
}

fn parse_date(value: &str) -> Result<NaiveDate, String> {
    let date = NaiveDate::parse_from_str(value, DATE).map_err(|_| INVALID.to_owned())?;
    if !(1900..=2199).contains(&date.year()) {
        return Err(INVALID.into());
    }
    Ok(date)
}

fn date_key(date: NaiveDate) -> String {
    date.format(DATE).to_string()
}

fn time(value: &str, all_day: bool) -> Option<NaiveDateTime> {
    if all_day {
        return parse_date(value).ok()?.and_hms_opt(0, 0, 0);
    }
    let time = NaiveDateTime::parse_from_str(value, WALL_TIME).ok()?;
    parse_date(&date_key(time.date())).ok()?;
    Some(time)
}

fn bounds(fields: &EventFields) -> Option<(NaiveDateTime, NaiveDateTime)> {
    let start = time(&fields.start, fields.all_day)?;
    let end = time(&fields.end, fields.all_day)?;
    ((start < end) && (end - start <= chrono::Duration::days(7))).then_some((start, end))
}

fn valid_event(fields: &EventFields) -> bool {
    let Some((start, end)) = bounds(fields) else {
        return false;
    };
    let Ok(zone) = fields.zone.parse::<Tz>() else {
        return false;
    };
    let valid_url = fields.meeting_url.is_empty()
        || reqwest::Url::parse(&fields.meeting_url).is_ok_and(|u| {
            matches!(u.scheme(), "https" | "http")
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        });
    !fields.title.trim().is_empty()
        && fields.title.len() <= 512
        && fields.location.len() <= 1024
        && fields.notes.len() <= 16 * 1024
        && fields.meeting_url.len() <= 4096
        && matches!(fields.reminder_minutes, None | Some(0 | 5 | 15 | 30))
        && fields
            .repeat
            .as_ref()
            .is_none_or(|rule| rule.valid(start.date()))
        && valid_url
        && (fields.all_day
            || zone
                .from_local_datetime(&start)
                .earliest()
                .zip(zone.from_local_datetime(&end).earliest())
                .is_some_and(|(a, b)| a < b))
}

fn repeats(fields: &EventFields, date: NaiveDate) -> bool {
    let Some((start, _)) = bounds(fields) else {
        return false;
    };
    match &fields.repeat {
        // 手改坏的文件（如间隔为 0）只显示首次，可编辑修正，不让展开除零崩溃。
        Some(rule) if rule.valid(start.date()) => rule.occurs(start.date(), date),
        _ => date == start.date(),
    }
}

fn on_date(fields: &EventFields, original: NaiveDate) -> Option<EventFields> {
    let (start, end) = bounds(fields)?;
    let delta = original - start.date();
    let format = if fields.all_day { DATE } else { WALL_TIME };
    Some(EventFields {
        start: start.checked_add_signed(delta)?.format(format).to_string(),
        end: end.checked_add_signed(delta)?.format(format).to_string(),
        ..fields.clone()
    })
}

/// 起止各平移一段墙钟。比系列短的一次随系列缩短会倒挂，这时只平移、保留自己的时长。
fn shifted(
    fields: &EventFields,
    by_start: chrono::Duration,
    by_end: chrono::Duration,
) -> Option<EventFields> {
    let (start, end) = bounds(fields)?;
    let format = if fields.all_day { DATE } else { WALL_TIME };
    [by_end, by_start].into_iter().find_map(|by_end| {
        let fields = EventFields {
            start: start
                .checked_add_signed(by_start)?
                .format(format)
                .to_string(),
            end: end.checked_add_signed(by_end)?.format(format).to_string(),
            ..fields.clone()
        };
        bounds(&fields).is_some().then_some(fields)
    })
}

impl Calendar {
    fn entries_for(&self, date: NaiveDate, viewer: Tz) -> Vec<Occurrence> {
        let mut result = Vec::new();
        for (id, series) in &self.events {
            let mut dates = BTreeMap::new();
            for days in 0..=8 {
                if let Some(original) = date
                    .checked_sub_days(Days::new(days))
                    .filter(|original| repeats(&series.fields, *original))
                {
                    dates.insert(date_key(original), original);
                }
            }
            if let Some(tomorrow) = date.succ_opt().filter(|day| repeats(&series.fields, *day)) {
                dates.insert(date_key(tomorrow), tomorrow);
            }
            for (original, exception) in &series.exceptions {
                if let Some(day) = exception
                    .fields
                    .as_ref()
                    .and_then(|_| parse_date(original).ok())
                {
                    dates.insert(original.clone(), day);
                }
            }
            for (key, original) in dates {
                let exception = series.exceptions.get(&key);
                if exception.is_some_and(|e| e.deleted) {
                    continue;
                }
                let Some(fields) = exception
                    .and_then(|e| e.fields.clone())
                    .or_else(|| on_date(&series.fields, original))
                else {
                    continue;
                };
                let Some((start, end)) = bounds(&fields) else {
                    continue;
                };
                let zone = fields.zone.parse::<Tz>().unwrap_or(chrono_tz::UTC);
                let utc = (!fields.all_day)
                    .then(|| {
                        zone.from_local_datetime(&start)
                            .earliest()
                            .zip(zone.from_local_datetime(&end).earliest())
                            .filter(|(a, b)| a < b)
                            .map(|(a, b)| (a.with_timezone(&Utc), b.with_timezone(&Utc)))
                    })
                    .flatten();
                let overlaps = if fields.all_day {
                    start.date() <= date && end.date() > date
                } else if let Some((a, b)) = utc {
                    let before_end =
                        b.with_timezone(&viewer).naive_local() > date.and_hms_opt(0, 0, 0).unwrap();
                    a.with_timezone(&viewer).date_naive() <= date && before_end
                } else {
                    start.date() == date
                };
                if !overlaps {
                    continue;
                }
                let wall = |at: chrono::DateTime<Utc>| {
                    at.with_timezone(&viewer).format(WALL_TIME).to_string()
                };
                let (local_start, local_end) = utc.map_or_else(
                    || (fields.start.clone(), fields.end.clone()),
                    |(a, b)| (wall(a), wall(b)),
                );
                let settings = exception
                    .and_then(|e| e.settings.as_ref())
                    .or(series.settings.as_ref());
                let settings_inherited = settings.is_none();
                let settings = settings.unwrap_or(&self.defaults).clone();
                result.push(Occurrence {
                    source: self.sources.get(id).cloned(),
                    id: id.clone(),
                    occurrence_date: key,
                    fields,
                    series: series.fields.clone(),
                    automation: None,
                    meet: None,
                    can_record: utc.is_some() && settings.recordable(),
                    results: Vec::new(),
                    next: false,
                    settings,
                    settings_inherited,
                    start_utc: utc.map(|(a, _)| a.to_rfc3339()),
                    end_utc: utc.map(|(_, b)| b.to_rfc3339()),
                    local_start,
                    local_end,
                });
            }
        }
        result.sort_by(|a, b| {
            (
                !a.fields.all_day,
                a.start_utc.as_ref().unwrap_or(&a.fields.start),
                &a.id,
            )
                .cmp(&(
                    !b.fields.all_day,
                    b.start_utc.as_ref().unwrap_or(&b.fields.start),
                    &b.id,
                ))
        });
        result
    }

    /// 表单改整个系列。录过音的几次不在新规则里时，它们和之前的各次留在原来的规则里、改动只落到
    /// 之后的：回放与纪要按「系列 + 原日期」认，规则一换就认不回来（PRD-24-004）。拆出了新的一条时
    /// 返回它的标识，与留在原处的最后一天。
    fn edit_series(
        &mut self,
        id: &str,
        fields: EventFields,
        recorded: &HashSet<String>,
    ) -> Result<Option<(String, String)>, String> {
        let series = self.events.get_mut(id).ok_or_else(|| CONFLICT.to_owned())?;
        // 用户自己提前的结束照办，只看开始与排法。
        let mut open = fields.clone();
        if let Some(rule) = &mut open.repeat {
            (rule.until, rule.count) = (None, None);
        }
        let days = series.recorded_days(id, recorded);
        let last = days
            .iter()
            .any(|day| !repeats(&open, *day))
            .then(|| days.last().copied())
            .flatten();
        let Some(last) = last else {
            series.retarget(fields);
            return Ok(None);
        };
        let past = series.split_after(last);
        let mut next = std::mem::replace(series, past);
        let Some(rest) = last.succ_opt().and_then(|from| rest_of(&fields, from)) else {
            return Ok(None);
        };
        next.retarget(rest);
        Ok(Some((self.add(next)?, date_key(last))))
    }

    fn add(&mut self, series: Series) -> Result<String, String> {
        if self.events.len() >= 2048 {
            return Err(INVALID.into());
        }
        let id = uuid::Uuid::now_v7().to_string();
        self.events.insert(id.clone(), series);
        Ok(id)
    }

    /// 拖动改期（PRD-24-018，TDD-20 §1）：落点是看的人的墙钟，换回日程自己的时区；
    /// 改整个系列时起止平移同样的量，规则（显式星期轮转）与各单次例外随之平移；换了日子时，
    /// 录过音的各次留在原来的日子（同 [`Self::edit_series`]）。
    fn move_event(
        &mut self,
        edit: EventMove,
        viewer: Tz,
        recorded: &HashSet<String>,
    ) -> Result<(), String> {
        let series = self
            .events
            .get_mut(&edit.id)
            .ok_or_else(|| CONFLICT.to_owned())?;
        let day = parse_date(&edit.occurrence_date)?;
        let exception = series.exceptions.get(&edit.occurrence_date);
        if !repeats(&series.fields, day) || exception.is_some_and(|e| e.deleted) {
            return Err(CONFLICT.into());
        }
        let instance = exception
            .and_then(|e| e.fields.clone())
            .or_else(|| on_date(&series.fields, day))
            .ok_or_else(|| INVALID.to_owned())?;
        let zone = instance
            .zone
            .parse::<Tz>()
            .map_err(|_| INVALID.to_owned())?;
        let place = |value: &str, zone: Tz| {
            let at = time(value, instance.all_day)?;
            if instance.all_day {
                return Some(at);
            }
            Some(
                viewer
                    .from_local_datetime(&at)
                    .earliest()?
                    .with_timezone(&zone)
                    .naive_local(),
            )
        };
        let invalid = || INVALID.to_owned();
        let (start, end) = place(&edit.start, zone)
            .zip(place(&edit.end, zone))
            .ok_or_else(invalid)?;
        let format = if instance.all_day { DATE } else { WALL_TIME };
        let dropped = EventFields {
            start: start.format(format).to_string(),
            end: end.format(format).to_string(),
            repeat: None,
            ..instance.clone()
        };
        if !valid_event(&dropped) {
            return Err(INVALID.into());
        }
        let repeating = series.fields.repeat.is_some();
        match edit.scope {
            MoveScope::Instance if repeating => {
                if series.exceptions.len() >= 1024
                    && !series.exceptions.contains_key(&edit.occurrence_date)
                {
                    return Err(INVALID.into());
                }
                let exception = series.exceptions.entry(edit.occurrence_date).or_default();
                exception.deleted = false;
                exception.fields = Some(dropped);
            }
            MoveScope::Instance => return Err(INVALID.into()),
            MoveScope::Series => {
                // 自规则排出的那一次量起：被拖的这一次可能单独改过时间。
                let (rule_start, _) = on_date(&series.fields, day)
                    .as_ref()
                    .and_then(bounds)
                    .ok_or_else(invalid)?;
                let (by_start, by_end) = if instance.all_day == series.fields.all_day {
                    let zone = series.fields.zone.parse().map_err(|_| invalid())?;
                    let by = place(&edit.start, zone).ok_or_else(invalid)? - rule_start;
                    // 时长跟着拉长或缩短同样多，不是换成被拖那一次的时长。
                    let (own_start, own_end) = bounds(&instance).ok_or_else(invalid)?;
                    (by, by + ((end - start) - (own_end - own_start)))
                } else {
                    // 全天与定时互换过的一次只说得清挪了几天，系列保留自己的时刻与时长。
                    let by = start.date() - day;
                    (by, by)
                };
                let days = (rule_start + by_start).date() - day;
                let mut next = series.clone();
                let mut past = None;
                if !days.is_zero() {
                    if let Some(last) = series.recorded_days(&edit.id, recorded).pop() {
                        if day <= last {
                            return Err(RECORDED.into());
                        }
                        past = Some(next.split_after(last));
                        next.fields = last
                            .succ_opt()
                            .and_then(|from| rest_of(&next.fields, from))
                            .ok_or_else(invalid)?;
                    }
                }
                let first = bounds(&next.fields).ok_or_else(invalid)?.0.date();
                let mut fields = shifted(&next.fields, by_start, by_end).ok_or_else(invalid)?;
                if let Some(rule) = &fields.repeat {
                    let rule = rule.shifted(first, days.num_days());
                    fields.repeat = Some(rule.ok_or_else(|| RULE.to_owned())?);
                }
                // 每月的规则平移后可能落在别的日子：被拖的那一次不在新规则里就拒绝，不悄悄挪到别处。
                if !valid_event(&fields) || !repeats(&fields, day + days) {
                    return Err(RULE.into());
                }
                let mut exceptions = BTreeMap::new();
                for (key, exception) in &next.exceptions {
                    let Ok(old) = parse_date(key) else { continue };
                    let moved = match &fields.repeat {
                        Some(rule) => rule.follow(first, first + days, old),
                        None => old.checked_add_signed(days),
                    };
                    let Some(moved) = moved else { continue };
                    let mut exception = exception.clone();
                    if let Some(own) = &exception.fields {
                        let by = moved - old;
                        exception.fields = Some(if *key == edit.occurrence_date {
                            dropped.clone()
                        } else if own.all_day == next.fields.all_day {
                            shifted(own, by + by_start - days, by + by_end - days)
                                .ok_or_else(invalid)?
                        } else {
                            shifted(own, by, by).ok_or_else(invalid)?
                        });
                    }
                    exceptions.insert(date_key(moved), exception);
                }
                next.exceptions = exceptions;
                next.retarget(fields);
                match past {
                    Some(past) => {
                        *series = past;
                        self.add(next)?;
                    }
                    None => *series = next,
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Serialize, Type)]
pub(crate) struct MeetingResult {
    recording: String,
    minutes: Option<String>,
    processing: bool,
}

fn project_results(
    vault: &luna_vault::Vault,
    events: &mut [Occurrence],
    queue: &crate::processing_queue::ProcessingQueue,
) {
    let mut by_id: BTreeMap<_, _> = events
        .iter_mut()
        .filter(|e| e.source.is_none())
        .map(|e| (occurrence_id(&e.id, &e.occurrence_date), e))
        .collect();
    if by_id.is_empty() {
        return;
    }
    for (id, path) in vault.meeting_recordings().unwrap_or_default() {
        let Some(event) = by_id.get_mut(&id) else {
            continue;
        };
        let Ok(doc) = vault.read(&path) else { continue };
        if doc.meta.meeting_id.as_ref() != Some(&id) || doc.meta.media.is_empty() {
            continue;
        }
        let minutes = doc.meta.distill_note.filter(|p| {
            vault
                .read(p)
                .is_ok_and(|n| n.meta.distill_source.as_deref() == Some(path.as_str()))
        });
        event.results.push(MeetingResult {
            recording: format!("recording://{path}"),
            minutes: minutes.map(|p| format!("notes://{p}")),
            processing: queue.has_active(&path, "retranscribe")
                || queue.has_active(&path, "distill"),
        });
    }
}

/// 打开着的库里录过音（含正在录）的场次（[`occurrence_id`]）；没有打开的库就是没有，读不出来不当成没有。
fn recorded_meetings(state: &AppState) -> Result<HashSet<String>, String> {
    if state.vault_root().is_none() {
        return Ok(HashSet::new());
    }
    let rows = state.with_vault("main", |vault| {
        vault.meeting_recordings().map_err(|_| STORAGE.to_owned())
    })?;
    Ok(rows.into_iter().map(|(id, _)| id).collect())
}

fn occurrence_id(series: &str, day: &str) -> String {
    format!("{:x}", Sha256::digest(format!("local/{series}/{day}")))
}

pub(crate) fn recording_request(
    app: &tauri::AppHandle,
    state: &AppState,
    request: &MeetingRecordingRequest,
    twin: bool,
) -> Result<MeetingRecording, String> {
    with_calendar(app, state, None, |calendar| {
        if calendar.revision != request.revision {
            return Err(CONFLICT.into());
        }
        meeting_for(calendar, request, twin)
    })
}

fn local_event(
    calendar: &Calendar,
    request: &MeetingRecordingRequest,
) -> Result<(EventFields, MeetingSettings), String> {
    let day = parse_date(&request.occurrence_date)?;
    let series = calendar
        .events
        .get(&request.id)
        .filter(|entry| repeats(&entry.fields, day))
        .ok_or_else(|| CONFLICT.to_owned())?;
    let exception = series.exceptions.get(&request.occurrence_date);
    if exception.is_some_and(|entry| entry.deleted) {
        return Err(CONFLICT.into());
    }
    let fields = exception
        .and_then(|entry| entry.fields.clone())
        .or_else(|| on_date(&series.fields, day))
        .ok_or_else(|| INVALID.to_owned())?;
    let settings = exception
        .and_then(|entry| entry.settings.as_ref())
        .or(series.settings.as_ref())
        .unwrap_or(&calendar.defaults);
    Ok((fields, settings.clone()))
}

fn meeting_for(
    calendar: &Calendar,
    request: &MeetingRecordingRequest,
    twin: bool,
) -> Result<MeetingRecording, String> {
    let (fields, mut settings) = local_event(calendar, request)?;
    if twin {
        settings = settings.for_twin();
    }
    if fields.all_day || !valid_event(&fields) || !settings.recordable() {
        return Err(CAPTURE_UNAVAILABLE.into());
    }
    let window = schedule::Window::resolve(&fields, &settings).ok_or_else(|| INVALID.to_owned())?;
    let (start, _) = bounds(&fields).ok_or_else(|| INVALID.to_owned())?;
    let zone = fields.zone.parse::<Tz>().map_err(|_| INVALID.to_owned())?;
    let start = zone
        .from_local_datetime(&start)
        .earliest()
        .ok_or_else(|| INVALID.to_owned())?
        .with_timezone(&Local)
        .naive_local();
    let id = occurrence_id(&request.id, &request.occurrence_date);
    Ok(MeetingRecording {
        window,
        automatic: false,
        live: settings.mode == Mode::LiveAndSave,
        twin,
        transcribe: settings.mode != Mode::AudioOnly,
        target: settings.translation_language.clone(),
        organize: settings.organize,
        id,
        title: fields.title,
        start,
    })
}

fn checked_event(
    app: &tauri::AppHandle,
    state: &AppState,
    request: &MeetingRecordingRequest,
) -> Result<(EventFields, MeetingSettings), String> {
    with_calendar(app, state, None, |calendar| {
        if calendar.revision != request.revision {
            return Err(CONFLICT.into());
        }
        local_event(calendar, request)
    })
}

pub(crate) fn caption_target(
    app: &tauri::AppHandle,
    state: &AppState,
    request: &MeetingRecordingRequest,
) -> Result<Option<String>, String> {
    let (_, settings) = checked_event(app, state, request)?;
    if settings.mode != Mode::CaptionsOnly {
        return Err(CONFLICT.into());
    }
    Ok(settings.translation_language)
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_join(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    request: MeetingRecordingRequest,
) -> Result<(), String> {
    let (fields, _) = checked_event(&app, &state, &request)?;
    join(&app, &state, fields)
}

fn join(app: &tauri::AppHandle, state: &AppState, fields: EventFields) -> Result<(), String> {
    if fields.meeting_url.is_empty() || !valid_event(&fields) {
        return Err(INVALID.into());
    }
    if state.strict_local() {
        return Err("CALENDAR_STRICT_LOCAL".into());
    }
    crate::ipc::open_external_url(app.clone(), fields.meeting_url).map_err(|_| INVALID.into())
}

/// 会前准备（PRD-24-022）：把这一场的标题写成问题、备注作上下文，带进快捷对话，由用户自己发出。
#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_prepare(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    request: MeetingRecordingRequest,
) -> Result<(), String> {
    let (fields, _) = checked_event(&app, &state, &request)?;
    let title = fields.title.trim();
    if title.is_empty() {
        return Err(INVALID.into());
    }
    let question = crate::ipc::backend_copy_arc(&app)
        .and_then(|copy| {
            copy.translate_args("calendar-prepare-question", &[("title", title.to_owned())])
        })
        .unwrap_or_else(|| title.to_owned());
    state.offer_chat_prefill(
        &app,
        crate::ipc::chat::ChatPrefillDto {
            context: Some(fields.notes),
            question: Some(question),
            mention: None,
        },
    );
    crate::show_quick_chat_panel(&app);
    Ok(())
}

/// 从日程卡开录。`twin` = 「开会」：两路都录，会议分身一起开；写了会议链接的顺手打开。
#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_record(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    request: MeetingRecordingRequest,
    twin: bool,
) -> Result<(), String> {
    if twin && meet_now(&app, &state) {
        return Ok(());
    }
    let (fields, settings) = checked_event(&app, &state, &request)?;
    if !twin && settings.mode == Mode::CaptionsOnly {
        if state.recording().state().session_open() || !crate::show_live_caption(&app) {
            return Err(CAPTURE_UNAVAILABLE.into());
        }
        return MeetingRecordingRequested(Some(MeetingLaunch {
            automatic: false,
            request: Some(request),
            live: true,
            twin: false,
            target: settings.translation_language,
        }))
        .emit_to(&app, "live-caption")
        .map_err(|_| CAPTURE_UNAVAILABLE.to_owned());
    }
    let recording = recording_request(&app, &state, &request, twin)?;
    launch_recording(
        &app,
        &state,
        MeetingLaunch {
            automatic: false,
            request: Some(request),
            live: recording.live,
            twin,
            target: recording.target.filter(|_| recording.live),
        },
    )?;
    if twin && !fields.meeting_url.is_empty() {
        return join(&app, &state, fields);
    }
    Ok(())
}

/// 已经在录：分身加进这一场，不另开录音。只开着字幕或正在保存上一场的不算。
fn meet_now(app: &tauri::AppHandle, state: &AppState) -> bool {
    let session = state.recording().state();
    let recording = session.purpose == crate::recording::SessionPurpose::Record
        && matches!(
            session.status,
            crate::recording::RecordingStatus::Recording
                | crate::recording::RecordingStatus::Paused
        );
    if recording {
        crate::open_meeting_twin(app);
    }
    recording
}

/// 交给录音面板开始：开始前的权限预检、试音与失败提示都在它那一份实现里。
fn launch_recording(
    app: &tauri::AppHandle,
    state: &AppState,
    launch: MeetingLaunch,
) -> Result<(), String> {
    if state.recording().state().session_open() || !crate::show_recording_hud(app) {
        return Err(CAPTURE_UNAVAILABLE.into());
    }
    MeetingRecordingRequested(Some(launch))
        .emit_to(app, "recording-hud")
        .map_err(|_| CAPTURE_UNAVAILABLE.to_owned())
}

/// 不从日程，直接从会议分身开会（PRD-22-024）。
#[cfg(feature = "voice-clone")]
pub(crate) fn meet_without_event(app: &tauri::AppHandle, state: &AppState) -> Result<(), String> {
    if meet_now(app, state) {
        return Ok(());
    }
    launch_recording(
        app,
        state,
        MeetingLaunch {
            automatic: false,
            request: None,
            live: true,
            twin: true,
            target: None,
        },
    )
}

fn load(bytes: &[u8]) -> Result<Calendar, String> {
    let mut value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| STORAGE.to_owned())?;
    match value.get("version").map(serde_json::Value::as_u64) {
        None => upgrade_v1(&mut value),
        Some(Some(FILE_VERSION)) => (),
        // 更新版本写的文件：宁可不可用，也不按旧格式改写它。
        Some(_) => return Err(STORAGE.into()),
    }
    serde_json::from_value(value).map_err(|_| STORAGE.to_owned())
}

fn save(calendar: &Calendar) -> Result<Vec<u8>, String> {
    let mut value = serde_json::to_value(calendar).map_err(|_| STORAGE.to_owned())?;
    value["version"] = FILE_VERSION.into();
    serde_json::to_vec(&value).map_err(|_| STORAGE.to_owned())
}

/// 版本 1 的 `repeat` 是 never / daily / weekdays / weekly 四个字符串，换成等价规则。
fn upgrade_v1(value: &mut serde_json::Value) {
    let upgrade = |fields: &mut serde_json::Value| {
        let Some(repeat) = fields.get_mut("repeat") else {
            return;
        };
        let rule = match repeat.as_str() {
            Some("daily") => Recurrence::every(Frequency::Daily, Vec::new()),
            Some("weekdays") => Recurrence::every(Frequency::Weekly, vec![0, 1, 2, 3, 4]),
            Some("weekly") => Recurrence::every(Frequency::Weekly, Vec::new()),
            _ => {
                *repeat = serde_json::Value::Null;
                return;
            }
        };
        *repeat = serde_json::to_value(rule).unwrap_or_default();
    };
    let Some(events) = value.get_mut("events").and_then(|e| e.as_object_mut()) else {
        return;
    };
    for series in events.values_mut() {
        if let Some(fields) = series.get_mut("fields") {
            upgrade(fields);
        }
        let exceptions = series.get_mut("exceptions").and_then(|e| e.as_object_mut());
        for exception in exceptions.into_iter().flat_map(|e| e.values_mut()) {
            if let Some(fields) = exception.get_mut("fields") {
                upgrade(fields);
            }
        }
    }
}

fn with_calendar<T>(
    app: &tauri::AppHandle,
    state: &AppState,
    revision: Option<u32>,
    action: impl FnOnce(&mut Calendar) -> Result<T, String>,
) -> Result<T, String> {
    crate::ipc::apps::require_app(app, state, "calendar")?;
    let store = app.state::<CalendarStore>();
    let guard = store.storage.lock().map_err(|_| STORAGE.to_owned())?;
    let dir = app.path().app_data_dir().map_err(|_| STORAGE.to_owned())?;
    let file = dir.join(FILE_NAME);
    let mut calendar = match std::fs::read(&file) {
        Ok(bytes) => load(&bytes)?,
        Err(e) if e.kind() == ErrorKind::NotFound => Calendar::default(),
        Err(_) => return Err(STORAGE.into()),
    };
    if revision.is_some_and(|expected| expected != calendar.revision) {
        return Err(CONFLICT.into());
    }
    let output = action(&mut calendar)?;
    if revision.is_some() {
        calendar.revision = calendar
            .revision
            .checked_add(1)
            .ok_or_else(|| STORAGE.to_owned())?;
        std::fs::create_dir_all(&dir).map_err(|_| STORAGE.to_owned())?;
        let bytes = save(&calendar)?;
        schedule::invalidate_changed(app, &calendar)?;
        luna_vault::atomic::write_atomic(&file, &bytes).map_err(|_| STORAGE.to_owned())?;
        drop(guard);
        store.reminders_changed.notify_one();
        let _ = CalendarChanged.emit(app);
    }
    Ok(output)
}

fn viewer_zone() -> Tz {
    iana_time_zone::get_timezone()
        .ok()
        .and_then(|name| name.parse::<Tz>().ok())
        .unwrap_or(chrono_tz::UTC)
}

// 与录音授权无关。只用本地实例，沿用日程列表的重复例外与时区规则。
fn next_reminder(calendar: &Calendar, zone: Tz, after: i64) -> Option<i64> {
    let day = chrono::DateTime::from_timestamp(after, 0)?
        .with_timezone(&zone)
        .date_naive();
    day.iter_days()
        .take(2)
        .flat_map(|date| calendar.entries_for(date, zone))
        .filter_map(|entry| {
            let minutes = entry.fields.reminder_minutes?;
            let start = if entry.fields.all_day {
                let morning = parse_date(&entry.fields.start).ok()?.and_hms_opt(9, 0, 0)?;
                zone.from_local_datetime(&morning).earliest()?.timestamp()
            } else {
                chrono::DateTime::parse_from_rfc3339(&entry.start_utc?)
                    .ok()?
                    .timestamp()
            };
            Some(start - i64::from(minutes) * 60)
        })
        .filter(|at| *at > after)
        .min()
}

pub(crate) fn install_reminders(app: &tauri::App) {
    use crate::notifications::{NotificationCenter, NotificationEvent};
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let store = handle.state::<CalendarStore>();
        let mut after = Utc::now().timestamp();
        loop {
            let app = handle.clone();
            let now = Utc::now().timestamp();
            // 唤醒时不补发过期提醒。同一分钟多个日程只发一条，通知不带标题和链接。
            let since = after.max(now - 60);
            let check = tauri::async_runtime::spawn_blocking(move || {
                with_calendar(&app, &app.state::<AppState>(), None, |calendar| {
                    let enabled = calendar.events.values().any(|s| {
                        s.fields.reminder_minutes.is_some()
                            || s.exceptions.values().any(|e| {
                                !e.deleted
                                    && e.fields
                                        .as_ref()
                                        .is_some_and(|f| f.reminder_minutes.is_some())
                            })
                    });
                    Ok(enabled.then(|| next_reminder(calendar, viewer_zone(), since)))
                })
            })
            .await;
            let Ok(Ok(Some(next))) = check else {
                store.reminders_changed.notified().await;
                after = Utc::now().timestamp();
                continue;
            };
            after = now;
            if next.is_some_and(|at| at <= now) {
                handle.state::<NotificationCenter>().publish(
                    NotificationEvent::info(
                        crate::notifications::NotificationKind::CalendarReminder,
                    ),
                    &handle,
                );
                continue;
            }
            let delay = next.map_or(3600, |at| (at - now).clamp(1, 3600));
            tokio::select! {
                _ = store.reminders_changed.notified() => (),
                _ = tokio::time::sleep(std::time::Duration::from_secs(delay as u64)) => (),
            }
        }
    });
}

fn preset_id(id: PresetId) -> &'static str {
    match id {
        PresetId::Recording => "recording",
        PresetId::Captions => "captions",
        PresetId::Meeting => "meeting",
        PresetId::BilingualMeeting => "bilingual_meeting",
        PresetId::BilingualInterview => "bilingual_interview",
    }
}

fn source_cache(app: &tauri::AppHandle, state: &AppState) -> Result<sync::cache::Cache, String> {
    let vault = state.vault_root().ok_or(STORAGE)?;
    let owner = crate::account_scope::current_in(app)
        .as_ref()
        .map(crate::account_scope::account_key);
    let profile = app.path().app_data_dir().map_err(|_| STORAGE.to_owned())?;
    sync::cache::Cache::new(&profile, owner.as_deref(), &vault).map_err(|_| STORAGE.to_owned())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_source_action(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    key: String,
    action: sync::cache::SourceAction,
) -> Result<(), String> {
    crate::ipc::apps::require_app(&app, &state, "calendar")?;
    let store = app.state::<CalendarStore>();
    let _guard = store.storage.lock().map_err(|_| STORAGE.to_owned())?;
    source_cache(&app, &state)?
        .manage(&key, action)
        .map_err(|e| match e {
            sync::SyncError::Disconnected => CONFLICT.to_owned(),
            _ => STORAGE.to_owned(),
        })?;
    let _ = CalendarChanged.emit(&app);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_snapshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    date: Option<String>,
    // 只有完整窗口传：一周从哪天起（0 = 周日），周 / 月视图按它排整周。
    week_start: Option<u8>,
) -> Result<Snapshot, String> {
    if week_start.is_some_and(|day| day > 6) {
        return Err(INVALID.into());
    }
    let today = Local::now().date_naive();
    let selected = date
        .as_deref()
        .map(parse_date)
        .transpose()?
        .unwrap_or(today);
    let first = selected.with_day(1).ok_or_else(|| INVALID.to_owned())?;
    let next = first
        .checked_add_months(chrono::Months::new(1))
        .ok_or_else(|| INVALID.to_owned())?;
    let previous = first
        .checked_sub_months(chrono::Months::new(1))
        .ok_or_else(|| INVALID.to_owned())?;
    let zone = viewer_zone();
    let view = CalendarView::from_setting(
        state
            .settings_snapshot()
            .get_str("calendar.view")
            .as_deref(),
    );
    let range = week_start.and_then(|start| visible_range(view, selected, start));
    let (identity, data) = crate::calendar_market::active(&app)
        .map_err(|_| "CALENDAR_PACKAGE_UNAVAILABLE".to_owned())?;
    with_calendar(&app, &state, None, |calendar| {
        // 外部快照只参与此次读取，不写入本地日程或预约。
        let connections = source_cache(&app, &state)
            .map(|c| c.project(calendar))
            .unwrap_or_default();
        let days = first
            .iter_days()
            .take_while(|day| *day < next)
            .map(|day| MonthDay {
                date: date_key(day),
                day: day.day() as u8,
                has_events: !calendar.entries_for(day, zone).is_empty(),
            })
            .collect();
        let draft = EventFields {
            title: String::new(),
            start: format!("{}T09:00", date_key(selected)),
            end: format!("{}T10:00", date_key(selected)),
            zone: zone.name().to_owned(),
            all_day: false,
            repeat: None,
            location: String::new(),
            meeting_url: String::new(),
            reminder_minutes: None,
            notes: String::new(),
        };
        let mut events = calendar.entries_for(selected, zone);
        schedule::project(&app, &state, &mut events);
        if selected == today {
            let now = Utc::now();
            if let Some(next) = events.iter_mut().find(|e| {
                e.end_utc
                    .as_deref()
                    .and_then(|v| v.parse::<chrono::DateTime<Utc>>().ok())
                    .is_some_and(|end| end > now)
            }) {
                next.next = true;
            }
        }
        let _ = state.with_vault("main", |vault| {
            project_results(vault, &mut events, state.processing());
            Ok(())
        });
        Ok(Snapshot {
            revision: calendar.revision,
            automation_paused: schedule::paused(&app),
            has_plans: schedule::has_plans(&app),
            transcribes_on_server: state.service_asr_assigned(&state.settings_snapshot()),
            connections,
            today: date_key(today),
            selected_date: date_key(selected),
            previous_month: date_key(previous),
            next_month: date_key(next),
            first_weekday: first.weekday().num_days_from_monday() as u8,
            days,
            events,
            view,
            range: range
                .map(|(from, days)| {
                    from.iter_days()
                        .take(days as usize)
                        .map(|day| RangeDay {
                            date: date_key(day),
                            events: calendar.entries_for(day, zone),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            draft,
            defaults: calendar.defaults.clone(),
            package_version: identity.version.to_string(),
            presets: data
                .presets
                .iter()
                .map(|preset| Preset {
                    id: preset_id(preset.id).to_owned(),
                    requires_language: preset.translation,
                })
                .collect(),
        })
    })
}

#[derive(Deserialize, Type)]
pub(crate) struct EventEdit {
    revision: u32,
    id: Option<String>,
    occurrence_date: Option<String>,
    fields: Option<EventFields>,
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_edit(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    mut edit: EventEdit,
) -> Result<(), String> {
    if let Some(fields) = &mut edit.fields {
        fields.title = fields.title.trim().to_owned();
        if edit.occurrence_date.is_some() {
            fields.repeat = None;
        }
        if !valid_event(fields) {
            return Err(INVALID.into());
        }
    }
    let recorded = recorded_meetings(&state)?;
    with_calendar(&app, &state, Some(edit.revision), |calendar| {
        match (edit.id, edit.occurrence_date, edit.fields) {
            (None, None, Some(fields)) => {
                calendar.add(Series {
                    fields,
                    settings: None,
                    exceptions: BTreeMap::new(),
                })?;
            }
            (Some(id), None, None) => {
                calendar
                    .events
                    .remove(&id)
                    .ok_or_else(|| CONFLICT.to_owned())?;
            }
            (Some(id), None, Some(fields)) => {
                if let Some((next, last)) = calendar.edit_series(&id, fields, &recorded)? {
                    schedule::follow_split(&app, &id, &next, &last)?;
                }
            }
            (Some(id), Some(day), fields) => {
                let series = calendar
                    .events
                    .get_mut(&id)
                    .ok_or_else(|| CONFLICT.to_owned())?;
                if series.fields.repeat.is_none() || !repeats(&series.fields, parse_date(&day)?) {
                    return Err(CONFLICT.into());
                }
                if series.exceptions.len() >= 1024 && !series.exceptions.contains_key(&day) {
                    return Err(INVALID.into());
                }
                let exception = series.exceptions.entry(day).or_default();
                exception.deleted = fields.is_none();
                exception.fields = fields;
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    })
}

#[derive(Clone, Copy, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MoveScope {
    /// 重复日程的这一次。
    Instance,
    /// 整个系列；不重复的日程只有这一种。
    Series,
}

#[derive(Deserialize, Type)]
pub(crate) struct EventMove {
    revision: u32,
    id: String,
    /// 被拖动的那一次（原日期）。
    occurrence_date: String,
    scope: MoveScope,
    /// 落点：看的人所在时区的墙钟，全天为日期（与 `Occurrence.local_*` 同形）。
    start: String,
    end: String,
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_move(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    edit: EventMove,
) -> Result<(), String> {
    let viewer = viewer_zone();
    let recorded = recorded_meetings(&state)?;
    with_calendar(&app, &state, Some(edit.revision), |calendar| {
        calendar.move_event(edit, viewer, &recorded)
    })
}

#[derive(Deserialize, Type)]
pub(crate) struct MeetingEdit {
    revision: u32,
    id: Option<String>,
    occurrence_date: Option<String>,
    settings: Option<MeetingSettings>,
    preset: Option<String>,
    package_version: Option<String>,
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_preview_preset(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    preset: String,
    package_version: String,
    mut settings: MeetingSettings,
) -> Result<MeetingSettings, String> {
    crate::ipc::apps::require_app(&app, &state, "calendar")?;
    apply_current_preset(&app, &preset, &package_version, &mut settings)?;
    Ok(settings)
}

/// 表单按当前起始日与规则预览接下来几次，并给出每月选项所需的星期与序数（PRD-24-018）。
#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_repeat_preview(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    start: String,
    all_day: bool,
    rule: Recurrence,
) -> Result<recurrence::RepeatPreview, String> {
    crate::ipc::apps::require_app(&app, &state, "calendar")?;
    let start = time(&start, all_day).ok_or_else(|| INVALID.to_owned())?;
    Ok(recurrence::preview(
        &rule,
        start.date(),
        Local::now().date_naive(),
    ))
}

fn apply_current_preset(
    app: &tauri::AppHandle,
    requested: &str,
    package_version: &str,
    settings: &mut MeetingSettings,
) -> Result<(), String> {
    let (identity, data) = crate::calendar_market::active(app).map_err(|_| CONFLICT.to_owned())?;
    if package_version != identity.version.to_string() {
        return Err(CONFLICT.into());
    }
    let preset = data
        .presets
        .iter()
        .find(|p| preset_id(p.id) == requested)
        .ok_or_else(|| CONFLICT.to_owned())?;
    settings.apply_preset(preset, &settings.translation_language.clone())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_save_meeting(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    mut edit: MeetingEdit,
) -> Result<(), String> {
    if let Some(id) = edit.preset {
        let settings = edit.settings.as_mut().ok_or_else(|| INVALID.to_owned())?;
        let version = edit
            .package_version
            .as_deref()
            .ok_or_else(|| CONFLICT.to_owned())?;
        apply_current_preset(&app, &id, version, settings)?;
    }
    if edit
        .settings
        .as_ref()
        .is_some_and(|settings| !settings.valid())
    {
        return Err(INVALID.into());
    }
    with_calendar(&app, &state, Some(edit.revision), |calendar| {
        if let Some(id) = edit.id {
            let series = calendar
                .events
                .get_mut(&id)
                .ok_or_else(|| CONFLICT.to_owned())?;
            if let Some(date) = edit.occurrence_date {
                if series.fields.repeat.is_none() || !repeats(&series.fields, parse_date(&date)?) {
                    return Err(CONFLICT.into());
                }
                if series.exceptions.len() >= 1024 && !series.exceptions.contains_key(&date) {
                    return Err(INVALID.into());
                }
                let exception = series.exceptions.entry(date).or_default();
                if exception.deleted {
                    return Err(CONFLICT.into());
                }
                exception.settings = edit.settings;
            } else {
                series.settings = edit.settings;
            }
        } else if edit.occurrence_date.is_none() {
            calendar.defaults = edit.settings.ok_or_else(|| INVALID.to_owned())?;
        } else {
            return Err(INVALID.into());
        }
        Ok(())
    })
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_open(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    date: Option<String>,
) -> Result<(), String> {
    open_window(&app, &state, date)
}

pub(crate) fn open_window(
    app: &tauri::AppHandle,
    state: &AppState,
    date: Option<String>,
) -> Result<(), String> {
    crate::ipc::apps::require_app(app, state, "calendar")?;
    if let Some(date) = date.as_deref() {
        parse_date(date)?;
    }
    let store = app.state::<CalendarStore>();
    let _guard = store.window.lock().map_err(|_| STORAGE.to_owned())?;
    *store.selected_date.lock().map_err(|_| STORAGE.to_owned())? = date.clone();
    let window = match app.get_webview_window(WINDOW) {
        Some(window) => window,
        None => WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("index.html".into()))
            .title("Lunarca")
            .inner_size(760.0, 660.0)
            .min_inner_size(360.0, 400.0)
            .build()
            .map_err(|_| STORAGE.to_owned())?,
    };
    window
        .show()
        .and_then(|()| window.set_focus())
        .map_err(|_| STORAGE.to_owned())?;
    let _ = CalendarWindowOpened { date }.emit_to(app, WINDOW);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_window_date(app: tauri::AppHandle) -> Option<String> {
    app.state::<CalendarStore>()
        .selected_date
        .lock()
        .ok()?
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weekly_event() -> EventFields {
        EventFields {
            title: "Weekly review".into(),
            start: "2026-03-01T09:00".into(),
            end: "2026-03-01T10:00".into(),
            zone: "America/Toronto".into(),
            all_day: false,
            repeat: Some(Recurrence::every(Frequency::Weekly, Vec::new())),
            location: String::new(),
            meeting_url: String::new(),
            reminder_minutes: None,
            notes: String::new(),
        }
    }

    #[test]
    fn reminders_follow_local_exceptions_without_recording() {
        let mut calendar = Calendar::default();
        let mut fields = weekly_event();
        fields.reminder_minutes = Some(15);
        calendar.events.insert(
            "weekly".into(),
            Series {
                fields,
                settings: None,
                exceptions: Default::default(),
            },
        );
        let time = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        let before = time("2026-03-08T12:40:00Z");
        let at = time("2026-03-08T12:45:00Z");
        assert_eq!(next_reminder(&calendar, chrono_tz::UTC, before), Some(at));
        assert_eq!(next_reminder(&calendar, chrono_tz::UTC, at), None);
        calendar
            .events
            .get_mut("weekly")
            .unwrap()
            .exceptions
            .insert(
                "2026-03-08".into(),
                Exception {
                    deleted: true,
                    ..Default::default()
                },
            );
        assert_eq!(next_reminder(&calendar, chrono_tz::UTC, before), None);
    }

    #[test]
    fn meeting_results_follow_recording_moves_and_ignore_other_occurrences() {
        use luna_vault::{NoteType, RecordingPart, TemplateVars, TranscriptAuthority, Vault};
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let queue = crate::processing_queue::ProcessingQueue::new(None);
        let mut calendar = Calendar::default();
        calendar.events.insert(
            "weekly".into(),
            Series {
                fields: weekly_event(),
                settings: None,
                exceptions: Default::default(),
            },
        );
        let entries = |date: &str| {
            let mut entries =
                calendar.entries_for(parse_date(date).unwrap(), chrono_tz::America::Toronto);
            project_results(&vault, &mut entries, &queue);
            entries.remove(0).results
        };
        let path = "Custom/Meetings/review.md";
        vault
            .create(
                path,
                NoteType::Recording,
                &TemplateVars {
                    meeting_id: Some(occurrence_id("weekly", "2026-03-01")),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(entries("2026-03-01").is_empty());
        // 正在录（还没有音频）、正文刚写下索引没跟上：场次已经认得，挪系列时这一次要留在原处。
        let in_progress = std::fs::read_to_string(dir.path().join(path)).unwrap() + "live\n";
        std::fs::write(dir.path().join(path), in_progress).unwrap();
        assert_eq!(vault.meeting_recordings().unwrap().len(), 1);
        let part = RecordingPart {
            path: "Custom/sample.wav".into(),
            start_ms: 0,
            end_ms: 1000,
            duration: Some(1.0),
            model: None,
            lang: None,
            tracks: None,
        };
        vault
            .finalize_recording(path, &[part], &[], &[], TranscriptAuthority::Authoritative)
            .unwrap();
        vault
            .write_distilled(path, "Notes/minutes.md", "summary", "meeting", false, None)
            .unwrap();
        let rows = entries("2026-03-01");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].minutes.as_deref(), Some("notes://Notes/minutes.md"));
        vault.move_(path, "Custom/moved.md").unwrap();
        let rows = entries("2026-03-01");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].recording, "recording://Custom/moved.md");
        assert!(entries("2026-03-08").is_empty());
    }

    #[test]
    fn repeating_events_keep_the_wall_clock_across_daylight_saving() {
        let fields = weekly_event();
        assert!(valid_event(&fields));
        let mut calendar = Calendar::default();
        calendar.events.insert(
            "weekly".into(),
            Series {
                fields,
                settings: None,
                exceptions: BTreeMap::new(),
            },
        );
        let entries =
            |date| calendar.entries_for(parse_date(date).unwrap(), chrono_tz::America::Toronto);
        let first = entries("2026-03-01");
        let next = entries("2026-03-08");
        assert_eq!(
            first[0].start_utc.as_deref(),
            Some("2026-03-01T14:00:00+00:00")
        );
        assert_eq!(
            next[0].start_utc.as_deref(),
            Some("2026-03-08T13:00:00+00:00")
        );
        assert_eq!(first[0].id, next[0].id);
    }

    #[test]
    fn moving_one_occurrence_preserves_its_key_and_settings() {
        let fields = weekly_event();
        let mut calendar = Calendar::default();
        let mut adjusted = fields.clone();
        adjusted.start = "2026-03-10T09:00".into();
        adjusted.end = "2026-03-10T10:00".into();
        adjusted.repeat = None;
        let override_settings = MeetingSettings {
            mode: Mode::AudioOnly,
            ..MeetingSettings::default()
        };
        calendar.events.insert(
            "weekly".into(),
            Series {
                fields,
                settings: None,
                exceptions: BTreeMap::from([(
                    "2026-03-08".into(),
                    Exception {
                        fields: Some(adjusted),
                        settings: Some(override_settings),
                        deleted: false,
                    },
                )]),
            },
        );
        let stored = serde_json::to_vec(&calendar).unwrap();
        let loaded: Calendar = serde_json::from_slice(&stored).unwrap();
        let entries =
            |date| loaded.entries_for(parse_date(date).unwrap(), chrono_tz::America::Toronto);
        assert!(entries("2026-03-08").is_empty());
        let moved = entries("2026-03-10");
        assert_eq!(moved[0].occurrence_date, "2026-03-08");
        assert!(moved[0].settings.mode == Mode::AudioOnly);
        assert!(entries("2026-03-15")[0].settings.mode == Mode::Off);
    }

    fn series(fields: EventFields) -> Series {
        Series {
            fields,
            settings: None,
            exceptions: BTreeMap::new(),
        }
    }

    fn monthly(by: recurrence::MonthlyBy) -> Option<Recurrence> {
        Some(Recurrence {
            monthly: Some(by),
            ..Recurrence::every(Frequency::Monthly, Vec::new())
        })
    }

    fn day(value: &str) -> NaiveDate {
        parse_date(value).unwrap()
    }

    #[test]
    fn version_one_files_load_as_the_same_rules_and_save_versioned() {
        let legacy = |repeat: &str, start: &str| {
            serde_json::json!({
                "fields": {
                    "title": "t", "start": format!("{start}T09:00"), "end": format!("{start}T10:00"),
                    "zone": "UTC", "all_day": false, "repeat": repeat, "location": "",
                    "meeting_url": "", "reminder_minutes": null, "notes": "",
                },
                "settings": null,
                "exceptions": {},
            })
        };
        // 2026-03-04 是周三。
        let mut weekly = legacy("weekly", "2026-03-04");
        let mut moved = legacy("never", "2026-03-12")["fields"].clone();
        moved["title"] = "moved".into();
        weekly["exceptions"] = serde_json::json!({
            "2026-03-11": { "fields": moved, "settings": null, "deleted": false },
            "2026-03-18": { "fields": null, "settings": null, "deleted": true },
        });
        let file = serde_json::json!({
            "revision": 7,
            "defaults": MeetingSettings::default(),
            "events": {
                "daily": legacy("daily", "2026-03-04"),
                "weekdays": legacy("weekdays", "2026-03-04"),
                "weekly": weekly,
                "once": legacy("never", "2026-03-04"),
            },
        });
        let calendar = load(&serde_json::to_vec(&file).unwrap()).unwrap();
        assert_eq!(calendar.revision, 7);
        let on = |id: &str, date: &str| repeats(&calendar.events[id].fields, day(date));
        for date in ["2026-03-04", "2026-03-07", "2026-04-01"] {
            assert!(on("daily", date));
        }
        assert!(!on("daily", "2026-03-03"));
        assert!(on("weekdays", "2026-03-06") && !on("weekdays", "2026-03-07"));
        assert!(on("weekdays", "2026-03-09"));
        assert!(on("weekly", "2026-03-25") && !on("weekly", "2026-03-26"));
        assert!(on("once", "2026-03-04") && !on("once", "2026-03-11"));
        let exceptions = &calendar.events["weekly"].exceptions;
        assert!(exceptions["2026-03-11"]
            .fields
            .as_ref()
            .unwrap()
            .repeat
            .is_none());
        assert!(exceptions["2026-03-18"].deleted);
        // 移走的那次仍按原实例键出现在新日期，删掉的那次不再出现。
        let shown = calendar.entries_for(day("2026-03-12"), chrono_tz::UTC);
        let ids: Vec<_> = shown.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["daily", "weekdays", "weekly"]);
        assert!(shown[2].occurrence_date == "2026-03-11" && shown[2].fields.title == "moved");
        assert!(calendar
            .entries_for(day("2026-03-18"), chrono_tz::UTC)
            .iter()
            .all(|e| e.id != "weekly"));
        let saved: serde_json::Value = serde_json::from_slice(&save(&calendar).unwrap()).unwrap();
        assert_eq!(saved["version"], FILE_VERSION);
        assert_eq!(
            saved["events"]["weekdays"]["fields"]["repeat"]["weekdays"],
            serde_json::json!([0, 1, 2, 3, 4])
        );
        let reloaded = load(&serde_json::to_vec(&saved).unwrap()).unwrap();
        assert!(reloaded.events["weekly"].fields.repeat == calendar.events["weekly"].fields.repeat);
        let mut future = saved;
        future["version"] = 3.into();
        assert!(load(&serde_json::to_vec(&future).unwrap()).is_err());
    }

    #[test]
    fn complex_rules_keep_the_wall_clock_across_daylight_saving() {
        let mut calendar = Calendar::default();
        // 每月第二个周日 09:00；2026-03-08 正是多伦多开始夏令时的那天。
        let mut second_sunday = weekly_event();
        second_sunday.start = "2026-02-08T09:00".into();
        second_sunday.end = "2026-02-08T10:00".into();
        second_sunday.repeat = monthly(recurrence::MonthlyBy::Weekday);
        assert!(valid_event(&second_sunday));
        calendar
            .events
            .insert("monthly".into(), series(second_sunday));
        // 每两天 01:30；2026-11-01 结束夏令时，01:30 出现两次，取较早那次。
        let mut night = weekly_event();
        night.start = "2026-10-30T01:30".into();
        night.end = "2026-10-30T02:00".into();
        night.repeat = Some(Recurrence {
            interval: 2,
            ..Recurrence::every(Frequency::Daily, Vec::new())
        });
        calendar.events.insert("night".into(), series(night));
        let start = |id: &str, date: &str| {
            calendar
                .entries_for(day(date), chrono_tz::America::Toronto)
                .into_iter()
                .find(|e| e.id == id && e.occurrence_date == date)
                .and_then(|e| e.start_utc)
        };
        assert_eq!(
            start("monthly", "2026-02-08").as_deref(),
            Some("2026-02-08T14:00:00+00:00")
        );
        assert_eq!(
            start("monthly", "2026-03-08").as_deref(),
            Some("2026-03-08T13:00:00+00:00")
        );
        assert_eq!(
            start("monthly", "2026-11-08").as_deref(),
            Some("2026-11-08T14:00:00+00:00")
        );
        assert_eq!(start("monthly", "2026-03-15"), None);
        assert_eq!(
            start("night", "2026-10-30").as_deref(),
            Some("2026-10-30T05:30:00+00:00")
        );
        assert_eq!(start("night", "2026-10-31"), None);
        assert_eq!(
            start("night", "2026-11-01").as_deref(),
            Some("2026-11-01T05:30:00+00:00")
        );
        assert_eq!(
            start("night", "2026-11-03").as_deref(),
            Some("2026-11-03T06:30:00+00:00")
        );
    }

    #[test]
    fn invalid_rules_are_rejected_on_save_and_shown_once_when_loaded() {
        // 2026-03-01 是周日，不是三月最后一个周日。
        let mut fields = weekly_event();
        fields.repeat = monthly(recurrence::MonthlyBy::LastWeekday);
        assert!(!valid_event(&fields));
        assert!(!repeats(&fields, day("2026-03-29")));
        fields.repeat = Some(Recurrence {
            interval: 0,
            ..Recurrence::every(Frequency::Daily, Vec::new())
        });
        assert!(!valid_event(&fields));
        assert!(repeats(&fields, day("2026-03-01")));
        assert!(!repeats(&fields, day("2026-03-02")));
    }

    #[test]
    fn changing_the_rule_keeps_only_exceptions_whose_instance_still_exists() {
        // 2026-03-01 是三月第一个周日。
        let mut series = series(weekly_event());
        for (date, deleted) in [
            ("2026-03-01", false),
            ("2026-03-08", false),
            ("2026-03-15", true),
            ("2026-04-05", true),
        ] {
            series.exceptions.insert(
                date.into(),
                Exception {
                    deleted,
                    ..Default::default()
                },
            );
        }
        let mut fields = weekly_event();
        fields.repeat = monthly(recurrence::MonthlyBy::Weekday);
        series.retarget(fields);
        assert_eq!(
            series.exceptions.keys().collect::<Vec<_>>(),
            ["2026-03-01", "2026-04-05"]
        );
        let mut once = weekly_event();
        once.repeat = None;
        series.retarget(once);
        assert_eq!(series.exceptions.keys().collect::<Vec<_>>(), ["2026-03-01"]);
    }

    #[test]
    fn reminders_and_recording_resolve_occurrences_of_complex_rules() {
        let mut calendar = Calendar::default();
        // 每月最后一个周五，共 3 次：1/30、2/27、3/27。
        let mut fields = weekly_event();
        fields.start = "2026-01-30T09:00".into();
        fields.end = "2026-01-30T10:00".into();
        fields.reminder_minutes = Some(5);
        fields.repeat = Some(Recurrence {
            count: Some(3),
            ..monthly(recurrence::MonthlyBy::LastWeekday).unwrap()
        });
        assert!(valid_event(&fields));
        let mut entry = series(fields);
        entry.settings = Some(MeetingSettings {
            mode: Mode::AudioOnly,
            ..Default::default()
        });
        calendar.events.insert("last-friday".into(), entry);
        let request = |date: &str| MeetingRecordingRequest {
            revision: 0,
            id: "last-friday".into(),
            occurrence_date: date.into(),
        };
        assert!(meeting_for(&calendar, &request("2026-02-27"), false).is_ok());
        assert_eq!(
            meeting_for(&calendar, &request("2026-02-20"), false)
                .err()
                .as_deref(),
            Some(CONFLICT)
        );
        assert_eq!(
            meeting_for(&calendar, &request("2026-04-24"), false)
                .err()
                .as_deref(),
            Some(CONFLICT)
        );
        let time = |s: &str| chrono::DateTime::parse_from_rfc3339(s).unwrap().timestamp();
        assert_eq!(
            next_reminder(&calendar, chrono_tz::UTC, time("2026-02-26T12:00:00Z")),
            Some(time("2026-02-27T13:55:00Z"))
        );
        assert_eq!(
            next_reminder(&calendar, chrono_tz::UTC, time("2026-04-23T12:00:00Z")),
            None
        );
    }

    #[test]
    fn week_and_month_views_cover_whole_weeks_from_the_requested_week_start() {
        // 2026-12-31 是周四，2026-12-01 是周二；2027-02-01 是周一。
        let selected = day("2026-12-31");
        let range =
            |view, date, start| visible_range(view, date, start).map(|(a, n)| (date_key(a), n));
        assert_eq!(range(CalendarView::Day, selected, 1), None);
        assert_eq!(
            range(CalendarView::Week, selected, 1),
            Some(("2026-12-28".into(), 7))
        );
        assert_eq!(
            range(CalendarView::Week, selected, 0),
            Some(("2026-12-27".into(), 7))
        );
        assert_eq!(
            range(CalendarView::Month, selected, 1),
            Some(("2026-11-30".into(), 35))
        );
        assert_eq!(
            range(CalendarView::Month, selected, 0),
            Some(("2026-11-29".into(), 35))
        );
        assert_eq!(
            range(CalendarView::Month, day("2027-02-10"), 1),
            Some(("2027-02-01".into(), 28))
        );
        // 2026-08-01 是周六：周日起排要六行。
        assert_eq!(
            range(CalendarView::Month, day("2026-08-31"), 0),
            Some(("2026-07-26".into(), 42))
        );
        for setting in [Some("week"), Some("month"), Some("timeline"), None] {
            let view = CalendarView::from_setting(setting);
            assert_eq!(
                view.key(),
                setting.filter(|v| *v != "timeline").unwrap_or("day")
            );
        }
    }

    #[test]
    fn occurrences_carry_the_viewers_wall_clock_for_week_view_placement() {
        let mut calendar = Calendar::default();
        calendar
            .events
            .insert("weekly".into(), series(weekly_event()));
        let mut all_day = weekly_event();
        all_day.all_day = true;
        all_day.repeat = None;
        all_day.start = "2026-03-08".into();
        all_day.end = "2026-03-10".into();
        calendar.events.insert("trip".into(), series(all_day));
        // 多伦多 09:00 的例会，按东京看是次日 22:00 / 23:00（3/8 起多伦多夏令时）。
        let tokyo = |date: &str| calendar.entries_for(day(date), chrono_tz::Asia::Tokyo);
        let weekly = tokyo("2026-03-08")
            .into_iter()
            .find(|e| e.id == "weekly")
            .unwrap();
        assert_eq!(
            (
                weekly.occurrence_date.as_str(),
                weekly.local_start.as_str(),
                weekly.local_end.as_str()
            ),
            ("2026-03-08", "2026-03-08T22:00", "2026-03-08T23:00")
        );
        let weekly = tokyo("2026-03-01")
            .into_iter()
            .find(|e| e.id == "weekly")
            .unwrap();
        assert_eq!(
            (weekly.local_start.as_str(), weekly.local_end.as_str()),
            ("2026-03-01T23:00", "2026-03-02T00:00")
        );
        // 全天按日期本身，不随看的人所在时区移动。
        let trip = tokyo("2026-03-09")
            .into_iter()
            .find(|e| e.id == "trip")
            .unwrap();
        assert_eq!(
            (trip.local_start.as_str(), trip.local_end.as_str()),
            ("2026-03-08", "2026-03-10")
        );
    }

    fn drag(id: &str, day: &str, scope: MoveScope, start: &str, end: &str) -> EventMove {
        EventMove {
            revision: 0,
            id: id.into(),
            occurrence_date: day.into(),
            scope,
            start: start.into(),
            end: end.into(),
        }
    }

    impl Calendar {
        fn move_unrecorded(&mut self, edit: EventMove, viewer: Tz) -> Result<(), String> {
            self.move_event(edit, viewer, &HashSet::new())
        }

        /// 某天的日程：（系列编号，标题，起，止）。
        fn on(&self, date: &str) -> Vec<(String, String, String, String)> {
            self.entries_for(day(date), chrono_tz::America::Toronto)
                .into_iter()
                .map(|e| (e.id, e.fields.title, e.fields.start, e.fields.end))
                .collect()
        }
    }

    /// 周三 09:00–10:00，首次 2026-03-04；`recorded` 那几次录过音。
    fn weekly_wednesday(recorded: &[&str]) -> (Calendar, HashSet<String>) {
        let mut fields = weekly_event();
        fields.title = "Sync".into();
        fields.start = "2026-03-04T09:00".into();
        fields.end = "2026-03-04T10:00".into();
        fields.repeat = Some(Recurrence::every(Frequency::Weekly, vec![2]));
        let mut calendar = Calendar::default();
        calendar.events.insert("weekly".into(), series(fields));
        let ids = recorded
            .iter()
            .map(|date| occurrence_id("weekly", date))
            .collect();
        (calendar, ids)
    }

    #[test]
    fn dragging_a_series_to_another_day_leaves_recorded_meetings_where_they_were() {
        let (mut calendar, recorded) = weekly_wednesday(&["2026-03-04", "2026-03-11"]);
        let series = calendar.events.get_mut("weekly").unwrap();
        series.fields.repeat.as_mut().unwrap().count = Some(6);
        series.settings = Some(MeetingSettings::default());
        series.exceptions.insert(
            "2026-03-11".into(),
            own_times("Retro", "2026-03-11T13:00", "2026-03-11T14:00"),
        );
        series.exceptions.insert(
            "2026-03-25".into(),
            Exception {
                deleted: true,
                ..Default::default()
            },
        );
        let toronto = chrono_tz::America::Toronto;
        calendar
            .move_event(
                drag(
                    "weekly",
                    "2026-03-18",
                    MoveScope::Series,
                    "2026-03-20T09:00",
                    "2026-03-20T10:00",
                ),
                toronto,
                &recorded,
            )
            .unwrap();
        // 录过音的两次原样留着，编号不变，回放与纪要才认得回来。
        let id = |date: &str| calendar.on(date).first().map(|e| e.0.clone());
        assert_eq!(id("2026-03-04").as_deref(), Some("weekly"));
        assert_eq!(calendar.on("2026-03-11")[0].1, "Retro");
        assert_eq!(id("2026-03-11").as_deref(), Some("weekly"));
        // 之后的改到周五，周三不再有；删掉的那次仍是删掉的；总次数不变（2 + 4，含删掉的 1 次）。
        for gone in [
            "2026-03-06",
            "2026-03-13",
            "2026-03-18",
            "2026-03-27",
            "2026-04-17",
        ] {
            assert!(calendar.on(gone).is_empty(), "{gone}");
        }
        for (kept, start) in [
            ("2026-03-20", "2026-03-20T09:00"),
            ("2026-04-03", "2026-04-03T09:00"),
            ("2026-04-10", "2026-04-10T09:00"),
        ] {
            let entries = calendar.on(kept);
            assert_eq!(entries.len(), 1, "{kept}");
            assert_eq!(entries[0].2, start);
            assert_ne!(entries[0].0, "weekly");
        }
        assert_eq!(calendar.events.len(), 2);
        assert!(calendar.events.values().all(|s| s.settings.is_some()));
        // 只改时刻不换日子：实例键不变，不拆。
        let (mut calendar, recorded) = weekly_wednesday(&["2026-03-04"]);
        calendar
            .move_event(
                drag(
                    "weekly",
                    "2026-03-18",
                    MoveScope::Series,
                    "2026-03-18T11:00",
                    "2026-03-18T12:00",
                ),
                toronto,
                &recorded,
            )
            .unwrap();
        assert_eq!(calendar.events.len(), 1);
        assert_eq!(calendar.on("2026-03-25")[0].2, "2026-03-25T11:00");
    }

    #[test]
    fn a_recorded_meeting_cannot_drag_its_series_to_another_day() {
        let (mut calendar, recorded) = weekly_wednesday(&["2026-03-11"]);
        let before = save(&calendar).unwrap();
        for dragged in ["2026-03-04", "2026-03-11"] {
            assert_eq!(
                calendar.move_event(
                    drag(
                        "weekly",
                        dragged,
                        MoveScope::Series,
                        "2026-03-13T09:00",
                        "2026-03-13T10:00",
                    ),
                    chrono_tz::America::Toronto,
                    &recorded,
                ),
                Err(RECORDED.into()),
                "{dragged}"
            );
        }
        assert_eq!(save(&calendar).unwrap(), before);
    }

    #[test]
    fn editing_the_rule_keeps_recorded_meetings_it_no_longer_covers() {
        let to_friday = |calendar: &Calendar| {
            let mut fields = calendar.events["weekly"].fields.clone();
            fields.title = "Friday sync".into();
            fields.start = "2026-03-06T09:00".into();
            fields.end = "2026-03-06T10:00".into();
            fields.repeat = Some(Recurrence::every(Frequency::Weekly, vec![4]));
            fields
        };
        let (mut calendar, recorded) = weekly_wednesday(&["2026-03-11"]);
        let fields = to_friday(&calendar);
        calendar.edit_series("weekly", fields, &recorded).unwrap();
        assert_eq!(calendar.on("2026-03-11")[0].0, "weekly");
        assert_eq!(calendar.on("2026-03-11")[0].1, "Sync");
        assert!(calendar.on("2026-03-18").is_empty());
        assert_eq!(calendar.on("2026-03-13")[0].1, "Friday sync");
        assert!(calendar.on("2026-03-06").is_empty());

        // 只录过第一次、又把起始日往后挪：早于新起始日的那一次也留着。
        let (mut calendar, recorded) = weekly_wednesday(&["2026-03-04"]);
        let fields = to_friday(&calendar);
        calendar.edit_series("weekly", fields, &recorded).unwrap();
        assert_eq!(calendar.on("2026-03-04")[0].0, "weekly");
        assert_eq!(calendar.on("2026-03-06")[0].1, "Friday sync");
        assert!(calendar.on("2026-03-11").is_empty());

        // 没录过音：照旧整个改掉。
        let (mut calendar, none) = weekly_wednesday(&[]);
        let fields = to_friday(&calendar);
        calendar.edit_series("weekly", fields, &none).unwrap();
        assert_eq!(calendar.events.len(), 1);
        assert_eq!(calendar.on("2026-03-06")[0].0, "weekly");

        // 新规则仍含录过的那几次、或用户自己把结束日提前：不拆。
        for (weekdays, until) in [(vec![2, 4], None), (vec![2], Some("2026-03-04"))] {
            let (mut calendar, recorded) = weekly_wednesday(&["2026-03-04", "2026-03-11"]);
            let mut fields = calendar.events["weekly"].fields.clone();
            fields.repeat = Some(Recurrence {
                until: until.map(Into::into),
                ..Recurrence::every(Frequency::Weekly, weekdays)
            });
            calendar.edit_series("weekly", fields, &recorded).unwrap();
            assert_eq!(calendar.events.len(), 1);
        }
    }

    /// 提前打开后几天那一次录了音，也算录过。
    #[test]
    fn a_meeting_recorded_ahead_of_its_day_counts_as_recorded() {
        let start = Utc::now().date_naive();
        let mut fields = weekly_event();
        fields.start = format!("{start}T09:00");
        fields.end = format!("{start}T10:00");
        fields.repeat = Some(Recurrence::every(Frequency::Weekly, Vec::new()));
        let ahead = start + chrono::Days::new(14);
        let recorded = HashSet::from([occurrence_id("weekly", &date_key(ahead))]);
        assert_eq!(series(fields).recorded_days("weekly", &recorded), [ahead]);
    }

    /// 几天的全天系列里有一次改成了定时：拉长那一次不会缩短整个系列。
    #[test]
    fn resizing_a_timed_occurrence_keeps_the_days_of_an_all_day_series() {
        let mut fields = weekly_event();
        fields.all_day = true;
        fields.start = "2026-03-01".into();
        fields.end = "2026-03-03".into();
        let mut calendar = Calendar::default();
        calendar.events.insert("trip".into(), series(fields));
        let own = own_times("Call", "2026-03-08T09:00", "2026-03-08T11:00");
        calendar
            .events
            .get_mut("trip")
            .unwrap()
            .exceptions
            .insert("2026-03-08".into(), own);
        let edit = drag(
            "trip",
            "2026-03-08",
            MoveScope::Series,
            "2026-03-08T09:00",
            "2026-03-08T10:00",
        );
        calendar
            .move_unrecorded(edit, chrono_tz::America::Toronto)
            .unwrap();
        let trip = &calendar.events["trip"].fields;
        assert_eq!((&*trip.start, &*trip.end), ("2026-03-01", "2026-03-03"));
    }

    #[test]
    fn a_single_occurrence_with_its_own_length_does_not_resize_the_series() {
        let toronto = chrono_tz::America::Toronto;
        // 3/11 单独改成 09:00–10:30，再连整个系列挪到 11:00：系列仍是一小时。
        let (mut calendar, none) = weekly_wednesday(&[]);
        let own = |calendar: &mut Calendar| {
            calendar
                .events
                .get_mut("weekly")
                .unwrap()
                .exceptions
                .insert(
                    "2026-03-11".into(),
                    own_times("Long", "2026-03-11T09:00", "2026-03-11T10:30"),
                );
        };
        own(&mut calendar);
        let edit =
            |start: &str, end: &str| drag("weekly", "2026-03-11", MoveScope::Series, start, end);
        calendar
            .move_event(edit("2026-03-11T11:00", "2026-03-11T12:30"), toronto, &none)
            .unwrap();
        assert_eq!(
            span(&calendar.events["weekly"].fields),
            ("2026-03-04T11:00", "2026-03-04T12:00")
        );
        assert_eq!(calendar.on("2026-03-11")[0].3, "2026-03-11T12:30");
        // 把它拉长半小时：系列也长半小时，不是变成它的长度。
        let (mut calendar, none) = weekly_wednesday(&[]);
        own(&mut calendar);
        calendar
            .move_event(edit("2026-03-11T09:00", "2026-03-11T11:00"), toronto, &none)
            .unwrap();
        assert_eq!(
            span(&calendar.events["weekly"].fields),
            ("2026-03-04T09:00", "2026-03-04T10:30")
        );
    }

    #[test]
    fn a_deleted_monthly_occurrence_stays_deleted_after_a_series_drag() {
        // 首次、规则、删掉的那次、拖动的那次 → 落点、删掉的那次在新规则里的日子。
        for (by, first, deleted, dropped, gone) in [
            // 每月第一个周一 → 第一个周二：九月第一个周一是 7 日，第一个周二却是 1 日。
            (
                recurrence::MonthlyBy::Weekday,
                "2026-01-05",
                "2026-09-07",
                "2026-01-06",
                "2026-09-01",
            ),
            // 每月 30 日 → 2 日：各月天数不同，四月那次落在 5/2。
            (
                recurrence::MonthlyBy::Day,
                "2026-01-30",
                "2026-04-30",
                "2026-02-02",
                "2026-05-02",
            ),
        ] {
            let mut fields = weekly_event();
            fields.start = format!("{first}T09:00");
            fields.end = format!("{first}T10:00");
            fields.repeat = monthly(by);
            let mut month = series(fields);
            month.exceptions.insert(
                deleted.into(),
                Exception {
                    deleted: true,
                    ..Default::default()
                },
            );
            let mut calendar = Calendar::default();
            calendar.events.insert("month".into(), month);
            calendar
                .move_event(
                    drag(
                        "month",
                        first,
                        MoveScope::Series,
                        &format!("{dropped}T09:00"),
                        &format!("{dropped}T10:00"),
                    ),
                    chrono_tz::America::Toronto,
                    &HashSet::new(),
                )
                .unwrap();
            assert_eq!(calendar.on(dropped).len(), 1, "{dropped}");
            assert!(calendar.on(gone).is_empty(), "{gone}");
        }
    }

    #[test]
    fn dragging_a_whole_series_rotates_its_weekdays_with_the_instance() {
        let mut fields = weekly_event();
        fields.start = "2026-03-02T09:00".into();
        fields.end = "2026-03-02T10:00".into();
        fields.repeat = Some(Recurrence::every(Frequency::Weekly, vec![0, 2, 4]));
        let mut calendar = Calendar::default();
        calendar.events.insert("mwf".into(), series(fields));
        let toronto = chrono_tz::America::Toronto;
        // 周三那一次拖到周四：一 / 三 / 五 变成 二 / 四 / 六，首次也跟着挪一天。
        calendar
            .move_unrecorded(
                drag(
                    "mwf",
                    "2026-03-04",
                    MoveScope::Series,
                    "2026-03-05T09:00",
                    "2026-03-05T10:00",
                ),
                toronto,
            )
            .unwrap();
        let moved = &calendar.events["mwf"].fields;
        assert_eq!(moved.repeat.as_ref().unwrap().weekdays, [1, 3, 5]);
        assert_eq!(
            (moved.start.as_str(), moved.end.as_str()),
            ("2026-03-03T09:00", "2026-03-03T10:00")
        );
        let on = |date| !calendar.entries_for(day(date), toronto).is_empty();
        assert!(on("2026-03-03") && on("2026-03-05") && on("2026-03-07"));
        assert!(!on("2026-03-02") && !on("2026-03-04") && !on("2026-03-06"));
        // 隔周且有星期跨过周一时，平移后的周期对不上原来那些天，拒绝而不是悄悄改错。
        let mut biweekly = weekly_event();
        biweekly.start = "2026-03-06T09:00".into();
        biweekly.end = "2026-03-06T10:00".into();
        biweekly.repeat = Some(Recurrence {
            interval: 2,
            ..Recurrence::every(Frequency::Weekly, vec![4, 6])
        });
        calendar.events.insert("fri-sun".into(), series(biweekly));
        assert_eq!(
            calendar
                .move_unrecorded(
                    drag(
                        "fri-sun",
                        "2026-03-06",
                        MoveScope::Series,
                        "2026-03-07T09:00",
                        "2026-03-07T10:00"
                    ),
                    toronto,
                )
                .unwrap_err(),
            RULE
        );
    }

    #[test]
    fn dragging_lands_at_the_viewers_dropped_wall_clock_across_daylight_saving() {
        // 多伦多 3/7 09:00（东京 23:00），东京的人拖到 3/9 23:00；多伦多 3/8 起夏令时，
        // 落下后是多伦多 10:00，按东京看仍是 23:00。
        let mut fields = weekly_event();
        fields.start = "2026-03-07T09:00".into();
        fields.end = "2026-03-07T10:00".into();
        fields.repeat = None;
        let mut calendar = Calendar::default();
        calendar.events.insert("once".into(), series(fields));
        let tokyo = chrono_tz::Asia::Tokyo;
        calendar
            .move_unrecorded(
                drag(
                    "once",
                    "2026-03-07",
                    MoveScope::Series,
                    "2026-03-09T23:00",
                    "2026-03-10T00:00",
                ),
                tokyo,
            )
            .unwrap();
        let moved = &calendar.events["once"].fields;
        assert_eq!(
            (moved.start.as_str(), moved.end.as_str()),
            ("2026-03-09T10:00", "2026-03-09T11:00")
        );
        let seen = calendar.entries_for(day("2026-03-09"), tokyo);
        assert_eq!(
            (seen[0].local_start.as_str(), seen[0].local_end.as_str()),
            ("2026-03-09T23:00", "2026-03-10T00:00")
        );
        // 不重复的日程没有「仅本次」。
        assert_eq!(
            calendar
                .move_unrecorded(
                    drag(
                        "once",
                        "2026-03-09",
                        MoveScope::Instance,
                        "2026-03-09T22:00",
                        "2026-03-09T23:00"
                    ),
                    tokyo,
                )
                .unwrap_err(),
            INVALID
        );
    }

    #[test]
    fn dragging_one_occurrence_only_overrides_that_instance() {
        let mut calendar = Calendar::default();
        calendar
            .events
            .insert("weekly".into(), series(weekly_event()));
        let toronto = chrono_tz::America::Toronto;
        calendar
            .move_unrecorded(
                drag(
                    "weekly",
                    "2026-03-08",
                    MoveScope::Instance,
                    "2026-03-10T11:30",
                    "2026-03-10T12:15",
                ),
                toronto,
            )
            .unwrap();
        let weekly = &calendar.events["weekly"];
        assert_eq!(weekly.fields.start, "2026-03-01T09:00");
        let exception = weekly.exceptions["2026-03-08"].fields.as_ref().unwrap();
        assert_eq!(
            (exception.start.as_str(), exception.end.as_str()),
            ("2026-03-10T11:30", "2026-03-10T12:15")
        );
        assert!(exception.repeat.is_none());
        assert!(calendar.entries_for(day("2026-03-08"), toronto).is_empty());
        assert_eq!(calendar.entries_for(day("2026-03-15"), toronto).len(), 1);
        // 不是这条规则里的一次，按冲突退回重取。
        assert_eq!(
            calendar
                .move_unrecorded(
                    drag(
                        "weekly",
                        "2026-03-09",
                        MoveScope::Instance,
                        "2026-03-10T11:30",
                        "2026-03-10T12:15"
                    ),
                    toronto,
                )
                .unwrap_err(),
            CONFLICT
        );
    }

    fn span(fields: &EventFields) -> (&str, &str) {
        (&fields.start, &fields.end)
    }

    /// 一 / 三 / 五 09:00–10:00，首次 2026-03-02。
    fn mon_wed_fri() -> EventFields {
        let mut fields = weekly_event();
        fields.start = "2026-03-02T09:00".into();
        fields.end = "2026-03-02T10:00".into();
        fields.repeat = Some(Recurrence::every(Frequency::Weekly, vec![0, 2, 4]));
        fields
    }

    fn own_times(title: &str, start: &str, end: &str) -> Exception {
        Exception {
            fields: Some(EventFields {
                title: title.into(),
                start: start.into(),
                end: end.into(),
                repeat: None,
                ..weekly_event()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn dragging_a_whole_series_takes_its_single_changes_along() {
        let mut mwf = series(mon_wed_fri());
        mwf.exceptions = BTreeMap::from([
            (
                "2026-03-04".into(),
                Exception {
                    deleted: true,
                    ..Default::default()
                },
            ),
            (
                "2026-03-09".into(),
                own_times("Moved", "2026-03-10T14:00", "2026-03-10T14:30"),
            ),
            (
                "2026-03-11".into(),
                Exception {
                    settings: Some(MeetingSettings {
                        mode: Mode::AudioOnly,
                        ..MeetingSettings::default()
                    }),
                    ..Default::default()
                },
            ),
        ]);
        let mut calendar = Calendar::default();
        calendar.events.insert("mwf".into(), mwf);
        let toronto = chrono_tz::America::Toronto;
        // 周五那一次拖到周六、晚一小时。
        calendar
            .move_unrecorded(
                drag(
                    "mwf",
                    "2026-03-06",
                    MoveScope::Series,
                    "2026-03-07T10:00",
                    "2026-03-07T11:00",
                ),
                toronto,
            )
            .unwrap();
        let moved = &calendar.events["mwf"].exceptions;
        assert_eq!(
            moved.keys().collect::<Vec<_>>(),
            ["2026-03-05", "2026-03-10", "2026-03-12"]
        );
        let entries = |date| calendar.entries_for(day(date), toronto);
        assert!(entries("2026-03-05").is_empty(), "删掉的周三没有回来");
        // 单独挪过的那一次仍比规则晚一天、保留自己的时长。
        assert!(entries("2026-03-10").is_empty());
        assert_eq!(
            span(&entries("2026-03-11")[0].fields),
            ("2026-03-11T15:00", "2026-03-11T15:30")
        );
        assert!(entries("2026-03-12")[0].settings.mode == Mode::AudioOnly);
        assert!(entries("2026-03-14")[0].settings.mode == Mode::Off);

        // 整个系列缩短 45 分钟：只有半小时的那一次放不下，保留自己的时长。
        calendar
            .move_unrecorded(
                drag(
                    "mwf",
                    "2026-03-07",
                    MoveScope::Series,
                    "2026-03-07T10:00",
                    "2026-03-07T10:15",
                ),
                toronto,
            )
            .unwrap();
        let seen = calendar.entries_for(day("2026-03-11"), toronto);
        assert_eq!(
            span(&seen[0].fields),
            ("2026-03-11T15:00", "2026-03-11T15:30")
        );
    }

    #[test]
    fn a_whole_series_drag_still_drops_changes_the_new_rule_never_reaches() {
        // 每月 30 日拖到 31 日：四月没有 31 日，那一次的单独改动无处可落。
        let mut fields = weekly_event();
        fields.start = "2026-03-30T09:00".into();
        fields.end = "2026-03-30T10:00".into();
        fields.repeat = monthly(recurrence::MonthlyBy::Day);
        let mut month = series(fields);
        for date in ["2026-04-30", "2026-05-30"] {
            month.exceptions.insert(
                date.into(),
                Exception {
                    deleted: true,
                    ..Default::default()
                },
            );
        }
        let mut calendar = Calendar::default();
        calendar.events.insert("month".into(), month);
        calendar
            .move_unrecorded(
                drag(
                    "month",
                    "2026-03-30",
                    MoveScope::Series,
                    "2026-03-31T09:00",
                    "2026-03-31T10:00",
                ),
                chrono_tz::America::Toronto,
            )
            .unwrap();
        assert_eq!(
            calendar.events["month"]
                .exceptions
                .keys()
                .collect::<Vec<_>>(),
            ["2026-05-31"]
        );
    }

    #[test]
    fn a_whole_series_drag_the_monthly_rule_cannot_follow_is_refused() {
        // 每月第二个周二的 4/14 拖到 4/15：首次成了 1/14（第二个周三），可四月第二个周三是 4/8；
        // 每月 30 日的 4/30 拖到 5/1：首次成了 31 日。两者都落不到放下的地方。
        for (by, first, dragged, dropped) in [
            (
                recurrence::MonthlyBy::Weekday,
                "2026-01-13",
                "2026-04-14",
                "2026-04-15",
            ),
            (
                recurrence::MonthlyBy::Day,
                "2026-01-30",
                "2026-04-30",
                "2026-05-01",
            ),
        ] {
            let mut fields = weekly_event();
            fields.start = format!("{first}T09:00");
            fields.end = format!("{first}T10:00");
            fields.repeat = monthly(by);
            let mut month = series(fields);
            month.exceptions.insert(
                dragged.into(),
                Exception {
                    settings: Some(MeetingSettings::default()),
                    ..Default::default()
                },
            );
            let mut calendar = Calendar::default();
            calendar.events.insert("month".into(), month);
            let before = save(&calendar).unwrap();
            assert_eq!(
                calendar.move_unrecorded(
                    drag(
                        "month",
                        dragged,
                        MoveScope::Series,
                        &format!("{dropped}T09:00"),
                        &format!("{dropped}T10:00"),
                    ),
                    chrono_tz::America::Toronto,
                ),
                Err(RULE.into()),
                "{dragged} → {dropped}"
            );
            assert_eq!(save(&calendar).unwrap(), before);
        }
    }

    #[test]
    fn dragging_a_moved_instance_with_the_series_lands_where_dropped() {
        // 周三那一次单独改到周四 14:00，再连整个系列一起拖到周五 15:00–16:30。
        let mut mwf = series(mon_wed_fri());
        mwf.exceptions.insert(
            "2026-03-04".into(),
            own_times("Moved", "2026-03-05T14:00", "2026-03-05T15:00"),
        );
        let mut calendar = Calendar::default();
        calendar.events.insert("mwf".into(), mwf);
        let toronto = chrono_tz::America::Toronto;
        calendar
            .move_unrecorded(
                drag(
                    "mwf",
                    "2026-03-04",
                    MoveScope::Series,
                    "2026-03-06T15:00",
                    "2026-03-06T16:30",
                ),
                toronto,
            )
            .unwrap();
        let friday = calendar.entries_for(day("2026-03-06"), toronto);
        assert_eq!(friday.len(), 1);
        assert_eq!(friday[0].fields.title, "Moved");
        assert_eq!(
            span(&friday[0].fields),
            ("2026-03-06T15:00", "2026-03-06T16:30")
        );
        // 量的是它离规则所排位置（周三 09:00）多远，所以其余各次也落在 15:00。
        assert_eq!(
            span(&calendar.events["mwf"].fields),
            ("2026-03-04T15:00", "2026-03-04T16:30")
        );
        // 单独改成全天的一次只说得清挪了几天：系列保留自己的时刻。
        let mut off = own_times("Off", "2026-03-11", "2026-03-12");
        off.fields.as_mut().unwrap().all_day = true;
        let mut mwf = series(mon_wed_fri());
        mwf.exceptions.insert("2026-03-11".into(), off);
        calendar.events.insert("mwf".into(), mwf);
        calendar
            .move_unrecorded(
                drag(
                    "mwf",
                    "2026-03-11",
                    MoveScope::Series,
                    "2026-03-12",
                    "2026-03-13",
                ),
                toronto,
            )
            .unwrap();
        let moved = &calendar.events["mwf"];
        assert_eq!(
            span(&moved.fields),
            ("2026-03-03T09:00", "2026-03-03T10:00")
        );
        assert_eq!(
            span(moved.exceptions["2026-03-12"].fields.as_ref().unwrap()),
            ("2026-03-12", "2026-03-13")
        );
        // 反过来，系列提早一小时不把那次全天挪到前一天。
        calendar
            .move_unrecorded(
                drag(
                    "mwf",
                    "2026-03-05",
                    MoveScope::Series,
                    "2026-03-05T08:00",
                    "2026-03-05T09:00",
                ),
                toronto,
            )
            .unwrap();
        assert_eq!(
            span(
                calendar.events["mwf"].exceptions["2026-03-12"]
                    .fields
                    .as_ref()
                    .unwrap()
            ),
            ("2026-03-12", "2026-03-13")
        );
    }

    #[test]
    fn dragging_an_all_day_event_moves_whole_dates_without_the_time_zone() {
        // 日程在多伦多、看的人在东京：全天是日期，不换时区；结束日仍是不含在内的次日。
        let mut fields = weekly_event();
        fields.all_day = true;
        fields.start = "2026-03-01".into();
        fields.end = "2026-03-03".into();
        let mut calendar = Calendar::default();
        calendar.events.insert("trip".into(), series(fields));
        let tokyo = chrono_tz::Asia::Tokyo;
        calendar
            .move_unrecorded(
                drag(
                    "trip",
                    "2026-03-08",
                    MoveScope::Instance,
                    "2026-03-10",
                    "2026-03-12",
                ),
                tokyo,
            )
            .unwrap();
        let trip = &calendar.events["trip"];
        assert_eq!(span(&trip.fields), ("2026-03-01", "2026-03-03"));
        assert_eq!(
            span(trip.exceptions["2026-03-08"].fields.as_ref().unwrap()),
            ("2026-03-10", "2026-03-12")
        );
        calendar
            .move_unrecorded(
                drag(
                    "trip",
                    "2026-03-15",
                    MoveScope::Series,
                    "2026-03-16",
                    "2026-03-18",
                ),
                tokyo,
            )
            .unwrap();
        let trip = &calendar.events["trip"];
        assert_eq!(span(&trip.fields), ("2026-03-02", "2026-03-04"));
        assert_eq!(
            span(trip.exceptions["2026-03-09"].fields.as_ref().unwrap()),
            ("2026-03-11", "2026-03-13")
        );
        let on = |date| calendar.entries_for(day(date), tokyo).len();
        assert_eq!([on("2026-03-01"), on("2026-03-02")], [0, 1]);
        assert_eq!([on("2026-03-03"), on("2026-03-04")], [1, 0]);
        // 全天的落点只收日期。
        assert_eq!(
            calendar
                .move_unrecorded(
                    drag(
                        "trip",
                        "2026-03-16",
                        MoveScope::Series,
                        "2026-03-17T00:00",
                        "2026-03-19T00:00"
                    ),
                    tokyo,
                )
                .unwrap_err(),
            INVALID
        );
    }

    #[test]
    fn recording_modes_require_valid_archiving_choices() {
        for (mode, allowed) in [
            (Mode::AudioOnly, true),
            (Mode::AfterMeeting, true),
            (Mode::LiveAndSave, true),
            (Mode::Off, false),
            (Mode::CaptionsOnly, false),
        ] {
            let mut settings = MeetingSettings {
                mode,
                ..Default::default()
            };
            assert_eq!(settings.recordable(), allowed);
            settings.translation_language = Some("zh".into());
            assert_eq!(
                settings.recordable(),
                matches!(mode, Mode::AfterMeeting | Mode::LiveAndSave)
            );
            settings.translation_language = Some("unknown".into());
            assert!(!settings.recordable());
        }
    }

    #[test]
    fn bilingual_preset_requires_a_language_and_resolves_to_concrete_values() {
        let preset = MeetingPreset {
            id: PresetId::BilingualMeeting,
            recording: RecordingMode::LiveAndSave,
            translation: true,
            organize: Organize::MeetingMinutes,
        };
        let existing = MeetingSettings {
            start_early_seconds: 15,
            ..MeetingSettings::default()
        };
        assert!(existing.clone().apply_preset(&preset, &None).is_err());
        let mut applied = existing.clone();
        applied.apply_preset(&preset, &Some("zh".into())).unwrap();
        assert!(applied.recordable());
        assert!(applied.mode == Mode::LiveAndSave && applied.organize == Organizer::MeetingMinutes);
        assert_eq!(applied.translation_language.as_deref(), Some("zh"));
        assert_eq!(applied.start_early_seconds, 15);
        assert!(existing.mode == Mode::Off);
    }
}
