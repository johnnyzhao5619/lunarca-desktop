//! Local calendar and explicit meeting settings (ADR-189).

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::sync::Mutex;

use chrono::{Datelike, Days, Local, NaiveDate, NaiveDateTime, TimeZone, Utc, Weekday};
use chrono_tz::Tz;
use luna_content_schema::calendar::{MeetingPreset, Organize, PresetId, RecordingMode};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use specta::Type;
use tauri::{Manager as _, WebviewUrl, WebviewWindowBuilder};
use tauri_specta::Event as _;

use crate::ipc::AppState;

pub(crate) mod schedule;
pub mod sync;

const FILE_NAME: &str = "calendar.json";
pub(crate) const WINDOW: &str = "calendar";
const DATE: &str = "%Y-%m-%d";
const WALL_TIME: &str = "%Y-%m-%dT%H:%M";
const CONFLICT: &str = "CALENDAR_CHANGED";
const INVALID: &str = "CALENDAR_INVALID";
const STORAGE: &str = "CALENDAR_STORAGE";
const CAPTURE_UNAVAILABLE: &str = "CALENDAR_CAPTURE_UNAVAILABLE";

#[derive(Default)]
pub(crate) struct CalendarStore {
    pub(crate) reminders_changed: tokio::sync::Notify,
    storage: Mutex<()>,
    window: Mutex<()>,
    selected_date: Mutex<Option<String>>,
}

#[derive(Clone, Copy, Eq, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Repeat {
    Never,
    Daily,
    Weekdays,
    Weekly,
}

#[derive(Clone, Serialize, Deserialize, Type)]
pub(crate) struct EventFields {
    title: String,
    start: String,
    end: String,
    zone: String,
    all_day: bool,
    repeat: Repeat,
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
    can_record: bool,
    results: Vec<MeetingResult>,
    next: bool,
    automation: Option<schedule::Projection>,
    twin: Option<schedule::TwinAction>,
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
    request: MeetingRecordingRequest,
    live: bool,
    target: Option<String>,
}

pub(crate) struct MeetingRecording {
    pub(crate) window: schedule::Window,
    pub(crate) automatic: bool,
    pub(crate) live: bool,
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
    connections: Vec<sync::cache::CalendarConnection>,
    today: String,
    selected_date: String,
    previous_month: String,
    next_month: String,
    first_weekday: u8,
    days: Vec<MonthDay>,
    events: Vec<Occurrence>,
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
    if date < start.date() {
        return false;
    }
    match fields.repeat {
        Repeat::Never => date == start.date(),
        Repeat::Daily => true,
        Repeat::Weekdays => !matches!(date.weekday(), Weekday::Sat | Weekday::Sun),
        Repeat::Weekly => date.weekday() == start.weekday(),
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
                    twin: None,
                    can_record: utc.is_some() && settings.recordable(),
                    results: Vec::new(),
                    next: false,
                    settings,
                    settings_inherited,
                    start_utc: utc.map(|(a, _)| a.to_rfc3339()),
                    end_utc: utc.map(|(_, b)| b.to_rfc3339()),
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

fn occurrence_id(series: &str, day: &str) -> String {
    format!("{:x}", Sha256::digest(format!("local/{series}/{day}")))
}

pub(crate) fn recording_request(
    app: &tauri::AppHandle,
    state: &AppState,
    request: &MeetingRecordingRequest,
) -> Result<MeetingRecording, String> {
    with_calendar(app, state, None, |calendar| {
        if calendar.revision != request.revision {
            return Err(CONFLICT.into());
        }
        meeting_for(calendar, request)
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
) -> Result<MeetingRecording, String> {
    let (fields, settings) = local_event(calendar, request)?;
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
    if fields.meeting_url.is_empty() || !valid_event(&fields) {
        return Err(INVALID.into());
    }
    if state.strict_local() {
        return Err("CALENDAR_STRICT_LOCAL".into());
    }
    crate::ipc::open_external_url(app.clone(), fields.meeting_url).map_err(|_| INVALID.into())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_record(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    request: MeetingRecordingRequest,
) -> Result<(), String> {
    let settings = checked_event(&app, &state, &request)?.1;
    if settings.mode == Mode::CaptionsOnly {
        if state.recording().state().session_open() || !crate::show_live_caption(&app) {
            return Err(CAPTURE_UNAVAILABLE.into());
        }
        return MeetingRecordingRequested(Some(MeetingLaunch {
            automatic: false,
            request,
            live: true,
            target: settings.translation_language,
        }))
        .emit_to(&app, "live-caption")
        .map_err(|_| CAPTURE_UNAVAILABLE.to_owned());
    }
    let recording = recording_request(&app, &state, &request)?;
    if state.recording().state().session_open() || !crate::show_recording_hud(&app) {
        return Err(CAPTURE_UNAVAILABLE.into());
    }
    MeetingRecordingRequested(Some(MeetingLaunch {
        automatic: false,
        request,
        live: recording.live,
        target: recording.target.filter(|_| recording.live),
    }))
    .emit_to(&app, "recording-hud")
    .map_err(|_| CAPTURE_UNAVAILABLE.to_owned())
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
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| STORAGE.to_owned())?,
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
        let bytes = serde_json::to_vec(&calendar).map_err(|_| STORAGE.to_owned())?;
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
                handle
                    .state::<NotificationCenter>()
                    .publish(NotificationEvent::info("calendar_reminder"), &handle);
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
) -> Result<Snapshot, String> {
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
            repeat: Repeat::Never,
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
            connections,
            today: date_key(today),
            selected_date: date_key(selected),
            previous_month: date_key(previous),
            next_month: date_key(next),
            first_weekday: first.weekday().num_days_from_monday() as u8,
            days,
            events,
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
            fields.repeat = Repeat::Never;
        }
        if !valid_event(fields) {
            return Err(INVALID.into());
        }
    }
    with_calendar(&app, &state, Some(edit.revision), |calendar| {
        match (edit.id, edit.occurrence_date, edit.fields) {
            (None, None, Some(fields)) => {
                if calendar.events.len() >= 2048 {
                    return Err(INVALID.into());
                }
                calendar.events.insert(
                    uuid::Uuid::now_v7().to_string(),
                    Series {
                        fields,
                        settings: None,
                        exceptions: BTreeMap::new(),
                    },
                );
            }
            (Some(id), None, None) => {
                calendar
                    .events
                    .remove(&id)
                    .ok_or_else(|| CONFLICT.to_owned())?;
            }
            (Some(id), None, Some(fields)) => {
                let series = calendar
                    .events
                    .get_mut(&id)
                    .ok_or_else(|| CONFLICT.to_owned())?;
                series
                    .exceptions
                    .retain(|day, _| parse_date(day).is_ok_and(|day| repeats(&fields, day)));
                series.fields = fields;
            }
            (Some(id), Some(day), fields) => {
                let series = calendar
                    .events
                    .get_mut(&id)
                    .ok_or_else(|| CONFLICT.to_owned())?;
                if series.fields.repeat == Repeat::Never
                    || !repeats(&series.fields, parse_date(&day)?)
                {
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
                if series.fields.repeat == Repeat::Never
                    || !repeats(&series.fields, parse_date(&date)?)
                {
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
            repeat: Repeat::Weekly,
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
        adjusted.repeat = Repeat::Never;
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
