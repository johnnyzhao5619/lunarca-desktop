//! 单场本机预约（ADR-189）。采音选择与日程分开保存；到点先消费预约，再交给录音控制器。
pub(crate) mod countdown;
mod meet;
use super::*;
use crate::ipc::recording;
use crate::recording::RecordingCaptureSource;
use chrono::{DateTime, TimeDelta};
pub(crate) use countdown::MeetingCountdown;
use countdown::{update_countdown, Countdown};
#[cfg(feature = "voice-clone")]
pub(crate) use meet::twin_ready;
pub(crate) use meet::MeetAction;
use meet::{meet_action, meet_option};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Window {
    start: i64,
    stop: i64,
}

impl Window {
    pub(super) fn resolve(fields: &EventFields, settings: &MeetingSettings) -> Option<Self> {
        if !settings.recordable() {
            return None;
        }
        Self::timed(
            fields,
            settings.start_early_seconds,
            settings.stop_late_minutes,
        )
    }

    fn timed(fields: &EventFields, early: u16, late: u16) -> Option<Self> {
        if fields.all_day {
            return None;
        }
        let (a, b) = bounds(fields)?;
        let zone = fields.zone.parse::<Tz>().ok()?;
        let start = zone.from_local_datetime(&a).earliest()?.to_utc();
        let stop = zone.from_local_datetime(&b).earliest()?.to_utc();
        (start < stop).then_some(Self {
            start: (start - TimeDelta::seconds(early.into())).timestamp_millis(),
            stop: (stop + TimeDelta::minutes(late.into())).timestamp_millis(),
        })
    }

    fn due(self, now: i64, uninterrupted: bool) -> Due {
        if now < self.start {
            Due::Wait
        } else if !uninterrupted || now >= self.stop || now - self.start > 2000 {
            Due::Missed
        } else {
            Due::Start
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Due {
    Wait,
    Start,
    Missed,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BookingState {
    Available,
    Armed,
    Missed,
    Claimed,
    Skipped,
    /// 日程或采音选择改了，约好的那次不作数，等人重新约。
    Changed,
}

#[derive(Clone, Serialize, Type)]
pub(crate) struct Projection {
    status: BookingState,
    /// 约的是「开会」：会议分身一起开。
    twin: bool,
    audio_to_server: bool,
    start: String,
    stop: String,
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Purpose {
    #[default]
    Recording,
    Live,
    /// 「开会」：两路都录、实时转写，会议分身一起开。
    Meeting,
    /// 认不出的种类：不是录音授权，装载时丢掉。
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Serialize, Deserialize)]
struct Plan {
    #[serde(default)]
    purpose: Purpose,
    request: MeetingRecordingRequest,
    // None 只授权录音。会后处理须与预约时的语言及整理选择一致。
    processing: Option<(Option<String>, Organizer)>,
    scope: String,
    window: Window,
    status: BookingState,
    session: String,
}

impl Plan {
    /// 日程改了，这次授权收回。还没到点的留着「预约不作数了」给人看。
    fn withdraw(&mut self) {
        self.status = if self.status == BookingState::Armed {
            BookingState::Changed
        } else {
            BookingState::Skipped
        };
    }

    fn twin(&self) -> bool {
        self.purpose == Purpose::Meeting
    }

    fn matches(&self, m: &MeetingRecording) -> bool {
        self.window == m.window
            && self.twin() == m.twin
            && (self.purpose != Purpose::Recording) == m.live
            && self.processing == m.transcribe.then(|| (m.target.clone(), m.organize))
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
struct Book {
    plans: BTreeMap<String, Plan>,
    paused: bool,
}

impl Book {
    /// 系列在 `last` 之后拆成了新的一条（`next`）：之后各次的预约跟过去，时间没变的照常有效。
    fn follow_split(&mut self, id: &str, next: &str, last: &str) {
        for (key, mut plan) in std::mem::take(&mut self.plans) {
            let moved = plan.request.id == id && plan.request.occurrence_date.as_str() > last;
            let key = if moved {
                plan.request.id = next.to_owned();
                occurrence_id(next, &plan.request.occurrence_date)
            } else {
                key
            };
            self.plans.insert(key, plan);
        }
    }

    fn claim(
        &mut self,
        id: &str,
        session: &str,
        now: i64,
        uninterrupted: bool,
        ready: bool,
    ) -> Result<bool, String> {
        let p = self.plans.get_mut(id).ok_or_else(|| CONFLICT.to_owned())?;
        if p.status != BookingState::Armed || p.session != session {
            return Err(CONFLICT.into());
        }
        let due = p.window.due(now, uninterrupted);
        if due == Due::Wait {
            return Ok(false);
        }
        let launch = !self.paused && due == Due::Start && ready;
        p.status = if launch {
            BookingState::Claimed
        } else {
            BookingState::Missed
        };
        Ok(launch)
    }
}

// 以领取时刻为锚点。墙钟回拨或改时区不能把已同意的采音时长拉长。
#[derive(Clone)]
struct Active {
    session: String,
    twin: bool,
    scope: String,
    window: Window,
    claimed_ms: i64,
    clock: std::sync::Arc<luna_audio::CaptureClock>,
    taken_over: bool,
    stopping: bool,
    announced: bool,
    handoff: Option<String>,
}

fn power_generation() -> Option<&'static std::sync::atomic::AtomicU64> {
    #[cfg(target_os = "macos")]
    {
        Some(&crate::platform::macos::screen_lock::SLEEP_GENERATION)
    }
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
}

fn power_epoch() -> u64 {
    power_generation().map_or(0, |g| g.load(std::sync::atomic::Ordering::Acquire))
}

impl Active {
    fn new(plan: &Plan, claimed_ms: i64, epoch: Instant) -> Self {
        let clock = luna_audio::CaptureClock::with_sleep_generation(epoch, power_generation());
        let remaining = plan.window.stop.saturating_sub(claimed_ms).max(0) as u64;
        clock.set_deadline(Some(Duration::from_millis(remaining)));
        Self {
            session: plan.session.clone(),
            twin: plan.twin(),
            scope: plan.scope.clone(),
            window: plan.window,
            claimed_ms,
            clock,
            taken_over: false,
            stopping: false,
            announced: false,
            handoff: None,
        }
    }

    fn expired(&self, now: i64, instant: Instant) -> bool {
        !self.taken_over
            && (now >= self.window.stop
                || instant
                    .saturating_duration_since(self.clock.epoch())
                    .as_millis()
                    >= self.window.stop.saturating_sub(self.claimed_ms).max(0) as u128)
    }

    fn started(&self) -> bool {
        self.clock.snapshot().is_some()
    }

    fn wait_for_handoff(&mut self, plan: &Plan, now: i64, uninterrupted: bool) -> bool {
        if !self.stopping
            || !uninterrupted
            || self.window.stop != plan.window.start
            || now >= plan.window.stop
            || now - plan.window.start >= 5000
        {
            return false;
        }
        if self.handoff.is_none() && plan.window.due(now, true) == Due::Start {
            self.handoff = Some(plan.session.clone());
        }
        self.handoff.as_ref() == Some(&plan.session)
    }

    fn cancel(&mut self) {
        if !self.taken_over {
            self.clock.set_deadline(Some(Duration::ZERO));
            self.window.stop = 0;
        }
    }

    fn check_control(&self, session: &str, now: i64) -> Result<(), String> {
        if self.session != session
            || self.stopping
            || self.taken_over
            || !self.started()
            || self.expired(now, Instant::now())
        {
            return Err(CONFLICT.into());
        }
        Ok(())
    }

    fn extend(&mut self, session: &str, now: i64) -> Result<(), String> {
        self.check_control(session, now)?;
        self.window.stop = self
            .window
            .stop
            .checked_add(600_000)
            .ok_or_else(|| CONFLICT.to_owned())?;
        let wall = self
            .clock
            .epoch()
            .elapsed()
            .saturating_add(Duration::from_millis(
                self.window.stop.saturating_sub(now) as u64
            ));
        let original =
            Duration::from_millis(self.window.stop.saturating_sub(self.claimed_ms) as u64);
        self.clock.set_deadline(Some(wall.min(original)));
        Ok(())
    }

    fn take_over(&mut self, session: &str, now: i64) -> Result<(), String> {
        self.check_control(session, now)?;
        self.clock.set_deadline(None);
        self.taken_over = true;
        Ok(())
    }
}

struct Scheduler {
    path: PathBuf,
    changed: tokio::sync::Notify,
    countdown: Mutex<Option<(Countdown, bool)>>,
    // 已提前备过转写模型的那一场。
    warmed: Mutex<Option<String>>,
    book: Mutex<Book>,
    // 只有本次运行实际发起的会话才能拥有自动截止。
    active: Mutex<Option<Active>>,
}

impl Scheduler {
    fn commit(&self, edit: impl FnOnce(&mut Book) -> Result<(), String>) -> Result<(), String> {
        self.commit_decision(|book| edit(book).map(|()| false))
            .map(|_| ())
    }

    // 返回 true 是交给录音控制器的唯一许可，必须在持久化完成后才能交付。
    fn commit_decision(
        &self,
        edit: impl FnOnce(&mut Book) -> Result<bool, String>,
    ) -> Result<bool, String> {
        let mut guard = self.book.lock().map_err(|_| STORAGE.to_owned())?;
        let mut next = guard.clone();
        let launch = edit(&mut next)?;
        let bytes = serde_json::to_vec(&next).map_err(|_| STORAGE.to_owned())?;
        if launch {
            // 临时文件先 fsync，原子替换后一次全量刷新同时覆盖文件和目录。
            // rename 后即使全量刷新失败也不能让内存中的预约回到可领取状态。
            let parent = self.path.parent().ok_or_else(|| STORAGE.to_owned())?;
            luna_vault::atomic::write_atomic_batched(&self.path, &bytes)
                .map_err(|_| STORAGE.to_owned())?;
            *guard = next;
            luna_vault::atomic::flush_durable(parent).map_err(|_| STORAGE.to_owned())?;
        } else {
            luna_vault::atomic::write_atomic(&self.path, &bytes).map_err(|_| STORAGE.to_owned())?;
            *guard = next;
        }
        self.changed.notify_one();
        Ok(launch)
    }
}

/// 预约绑定的采音选择：哪个账户、哪个库、哪只麦克风、录不录对方。改了任何一样，旧预约都不作数。
fn scope(app: &tauri::AppHandle, state: &AppState, twin: bool) -> Option<String> {
    let root = state.vault_root()?;
    let settings = state.settings_snapshot();
    let owner = crate::account_scope::current_in(app)
        .as_ref()
        .map(crate::account_scope::account_key);
    let microphone = (owner, root, settings.get_str("recording.input_device"));
    let bytes = match recording::capture_source(&settings, twin) {
        RecordingCaptureSource::Mic => serde_json::to_vec(&microphone),
        RecordingCaptureSource::Both => serde_json::to_vec(&(microphone, "both")),
        // 只录系统声音的，录不到时要当面问过才改录麦克风：没人在场不开。
        RecordingCaptureSource::SystemAudio => return None,
    };
    Some(format!("{:x}", Sha256::digest(bytes.ok()?)))
}

fn capture_ready(app: &tauri::AppHandle, state: &AppState, twin: bool) -> bool {
    let source = recording::capture_source(&state.settings_snapshot(), twin);
    recording::automatic_ready(app, state, source)
}

fn unlocked() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::screen_lock::can_start_capture()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 日程卡上写哪种状态；`None` = 不写。
fn shown(
    plan: Option<&Plan>,
    scope: &str,
    window: Window,
    active: Option<&Active>,
    now: i64,
) -> Option<BookingState> {
    let ahead = window.start > now;
    match plan {
        Some(p)
            if p.status == BookingState::Claimed
                && active.is_none_or(|a| a.session != p.session || a.taken_over || a.stopping) =>
        {
            None
        }
        // 约过又不作数的要写出来：悄悄变回「可预约」，人会以为到点还会录。
        Some(p) if p.status == BookingState::Changed => ahead.then_some(p.status),
        Some(p) if p.scope == scope && p.window == window => {
            if p.status == BookingState::Claimed && active.is_some_and(|a| !a.started()) {
                Some(BookingState::Armed)
            } else {
                Some(p.status)
            }
        }
        Some(p) if p.status == BookingState::Claimed => None,
        Some(p) if p.status == BookingState::Armed => ahead.then_some(BookingState::Changed),
        _ => ahead.then_some(BookingState::Available),
    }
}

pub(super) fn project(app: &tauri::AppHandle, state: &AppState, events: &mut [Occurrence]) {
    let Some(scheduler) = app.try_state::<Scheduler>() else {
        return;
    };
    let (own, both) = (scope(app, state, false), scope(app, state, true));
    let option = meet_option(app, state);
    // 只展示当前分配。开录与会后处理仍由各自的 Provider 按当时的授权裁决。
    let remote_asr = state.service_asr_assigned(&state.settings_snapshot());
    let active = scheduler.active.lock().ok().and_then(|slot| slot.clone());
    let Ok(book) = scheduler.book.lock() else {
        return;
    };
    let now = Utc::now().timestamp_millis();
    for event in events {
        if event.source.is_some() {
            continue;
        }
        let id = occurrence_id(&event.id, &event.occurrence_date);
        let plan = book.plans.get(&id);
        let running = plan
            .zip(active.as_ref())
            .is_some_and(|(p, a)| p.session == a.session && !a.stopping);
        event.meet = option
            .zip(Window::timed(&event.fields, 0, 0))
            .and_then(|(option, window)| meet_action(option, plan, running, window, now));
        let twin = plan.is_some_and(|p| p.twin() && Some(&p.scope) == both.as_ref());
        let settings = if twin {
            event.settings.for_twin()
        } else {
            event.settings.clone()
        };
        let Some(identity) = (if twin { &both } else { &own }) else {
            continue;
        };
        let Some(window) = Window::resolve(&event.fields, &settings) else {
            continue;
        };
        let Some(status) = shown(plan, identity, window, active.as_ref(), now) else {
            continue;
        };
        let stamp = |ms| {
            DateTime::<Utc>::from_timestamp_millis(ms)
                .unwrap()
                .to_rfc3339()
        };
        event.automation = Some(Projection {
            status,
            twin,
            audio_to_server: settings.mode != Mode::AudioOnly && remote_asr,
            start: stamp(window.start),
            stop: stamp(
                active
                    .as_ref()
                    .filter(|a| book.plans.get(&id).is_some_and(|p| p.session == a.session))
                    .map_or(window.stop, |a| a.window.stop),
            ),
        });
    }
}

pub(super) fn has_plans(app: &tauri::AppHandle) -> bool {
    app.try_state::<Scheduler>()
        .and_then(|s| {
            s.book
                .lock()
                .ok()
                .map(|b| b.plans.values().any(|p| p.status == BookingState::Armed))
        })
        .unwrap_or(false)
}

pub(super) fn paused(app: &tauri::AppHandle) -> bool {
    app.try_state::<Scheduler>()
        .and_then(|s| s.book.lock().ok().map(|b| b.paused))
        .unwrap_or(false)
}

#[derive(Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BookingAction {
    Arm,
    ArmMeeting,
    Skip,
    Pause,
    Resume,
    TakeOver,
    Extend,
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_automation(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    window: tauri::Window,
    request: Option<MeetingRecordingRequest>,
    action: BookingAction,
) -> Result<(), String> {
    if !matches!(window.label(), "main" | WINDOW) {
        return Err(INVALID.into());
    }
    crate::ipc::apps::require_app(&app, &state, "calendar")?;
    let scheduler = app
        .try_state::<Scheduler>()
        .ok_or_else(|| STORAGE.to_owned())?;
    match action {
        BookingAction::Pause | BookingAction::Resume => {
            let mut active = scheduler.active.lock().map_err(|_| STORAGE.to_owned())?;
            let pause = matches!(action, BookingAction::Pause);
            scheduler.commit(|book| {
                book.paused = pause;
                Ok(())
            })?;
            if pause {
                if let Some(a) = active.as_mut().filter(|a| !a.started()) {
                    a.cancel();
                }
            }
        }
        _ => {
            let request = request.ok_or_else(|| INVALID.to_owned())?;
            let id = occurrence_id(&request.id, &request.occurrence_date);
            if matches!(action, BookingAction::TakeOver | BookingAction::Extend) {
                let mut active = scheduler.active.lock().map_err(|_| STORAGE.to_owned())?;
                let book = scheduler.book.lock().map_err(|_| STORAGE.to_owned())?;
                let plan = book
                    .plans
                    .get(&id)
                    .filter(|p| p.status == BookingState::Claimed)
                    .ok_or_else(|| CONFLICT.to_owned())?;
                let a = active.as_mut().ok_or_else(|| CONFLICT.to_owned())?;
                let now = Utc::now().timestamp_millis();
                if matches!(action, BookingAction::Extend) {
                    a.extend(&plan.session, now)?;
                } else {
                    a.take_over(&plan.session, now)?;
                }
            } else if matches!(action, BookingAction::Skip) {
                scheduler.skip(&id, true)?;
            } else {
                let twin = matches!(action, BookingAction::ArmMeeting);
                if twin && meet_option(&app, &state) != Some(MeetAction::Arm) {
                    return Err(CAPTURE_UNAVAILABLE.into());
                }
                let meeting = recording_request(&app, &state, &request, twin)?;
                let identity =
                    scope(&app, &state, twin).ok_or_else(|| CAPTURE_UNAVAILABLE.to_owned())?;
                // 到点没人在场，不能那时才弹授权：现在就打开试音。
                if !capture_ready(&app, &state, twin) {
                    let _ = recording::recording_show_audio_preparation(app.clone());
                    return Err("CALENDAR_AUDIO_CHECK".into());
                }
                if !unlocked() {
                    return Err("CALENDAR_LOCK_UNKNOWN".into());
                }
                crate::ipc::apps::with_calendar_lifecycle(&app, || {
                    with_calendar(&app, &state, None, |calendar| {
                        if calendar.revision != request.revision
                            || scope(&app, &state, twin).as_ref() != Some(&identity)
                        {
                            return Err(CONFLICT.into());
                        }
                        scheduler.commit(|book| {
                            let now = Utc::now().timestamp_millis();
                            book.plans.retain(|_, p| p.window.stop > now);
                            if book.paused
                                || meeting.window.start <= now
                                || book
                                    .plans
                                    .get(&id)
                                    .is_some_and(|p| p.status == BookingState::Claimed)
                            {
                                return Err(CONFLICT.into());
                            }
                            book.plans.insert(
                                id,
                                Plan {
                                    purpose: if twin {
                                        Purpose::Meeting
                                    } else if meeting.live {
                                        Purpose::Live
                                    } else {
                                        Purpose::Recording
                                    },
                                    request,
                                    processing: meeting
                                        .transcribe
                                        .then(|| (meeting.target.clone(), meeting.organize)),
                                    scope: identity,
                                    window: meeting.window,
                                    status: BookingState::Armed,
                                    session: uuid::Uuid::now_v7().to_string(),
                                },
                            );
                            Ok(())
                        })
                    })
                })?;
            }
        }
    }
    let _ = CalendarChanged.emit(&app);
    Ok(())
}

// 日程变更在同一把日历写锁内撤销不再匹配的授权，恢复旧时间也不得恢复采音。
/// 见 [`Book::follow_split`]；要在 [`invalidate_changed`] 之前。
pub(super) fn follow_split(
    app: &tauri::AppHandle,
    id: &str,
    next: &str,
    last: &str,
) -> Result<(), String> {
    let Some(s) = app.try_state::<Scheduler>() else {
        return Ok(());
    };
    s.commit(|book| {
        book.follow_split(id, next, last);
        Ok(())
    })
}

pub(super) fn invalidate_changed(
    app: &tauri::AppHandle,
    calendar: &Calendar,
) -> Result<(), String> {
    let Some(s) = app.try_state::<Scheduler>() else {
        return Ok(());
    };
    let changed =
        |p: &Plan| !meeting_for(calendar, &p.request, p.twin()).is_ok_and(|m| p.matches(&m));
    let invalid: Vec<_> = s
        .book
        .lock()
        .map_err(|_| STORAGE.to_owned())?
        .plans
        .values()
        .filter(|p| matches!(p.status, BookingState::Armed | BookingState::Claimed) && changed(p))
        .map(|p| p.session.clone())
        .collect();
    if invalid.is_empty() {
        return Ok(());
    }
    s.commit(|b| {
        for p in b.plans.values_mut() {
            if invalid.contains(&p.session) {
                p.withdraw();
            }
        }
        Ok(())
    })?;
    if let Ok(mut active) = s.active.lock() {
        if let Some(a) = active.as_mut().filter(|a| invalid.contains(&a.session)) {
            a.cancel();
        }
    }
    Ok(())
}

pub(crate) fn account_changed(app: &tauri::AppHandle, state: &AppState) {
    let Some(s) = app.try_state::<Scheduler>() else {
        return;
    };
    let (own, both) = (scope(app, state, false), scope(app, state, true));
    let stale = s.book.lock().is_ok_and(|book| {
        book.plans
            .values()
            .any(|p| (if p.twin() { &both } else { &own }).as_ref() != Some(&p.scope))
    });
    if stale {
        let _ = revoke(app);
    }
}

pub(crate) fn revoke(app: &tauri::AppHandle) -> Result<(), String> {
    if let Some(s) = app.try_state::<Scheduler>() {
        let mut active = s.active.lock().map_err(|_| STORAGE.to_owned())?;
        if s.book
            .lock()
            .map_err(|_| STORAGE.to_owned())?
            .plans
            .is_empty()
        {
            return Ok(());
        }
        s.commit(|book| {
            book.plans.clear();
            Ok(())
        })?;
        if let Some(a) = active.as_mut().filter(|a| !a.started()) {
            a.cancel();
        }
        drop(active);
        let _ = CalendarChanged.emit(app);
    }
    Ok(())
}

impl Scheduler {
    fn missed(&self, session: &str) {
        let _ = self.commit(|book| {
            let p = book
                .plans
                .values_mut()
                .find(|p| p.session == session && p.status == BookingState::Claimed)
                .ok_or_else(|| CONFLICT.to_owned())?;
            p.status = BookingState::Missed;
            Ok(())
        });
    }

    fn skip(&self, id: &str, explicit: bool) -> Result<(), String> {
        let mut active = self.active.lock().map_err(|_| STORAGE.to_owned())?;
        self.commit(|book| {
            let Some(plan) = book.plans.get_mut(id) else {
                return if explicit {
                    Err(CONFLICT.into())
                } else {
                    Ok(())
                };
            };
            match plan.status {
                BookingState::Armed => (),
                BookingState::Claimed if explicit => {
                    if let Some(a) = active.as_mut().filter(|a| a.session == plan.session) {
                        if a.started() {
                            return Err(CONFLICT.into());
                        }
                        a.cancel();
                    }
                }
                _ if explicit => return Err(CONFLICT.into()),
                _ => return Ok(()),
            }
            plan.status = BookingState::Skipped;
            Ok(())
        })
    }
}

pub(crate) fn cancel_pending(app: &tauri::AppHandle, id: &str) -> Result<(), String> {
    if let Some(s) = app.try_state::<Scheduler>() {
        if s.book
            .lock()
            .map_err(|_| STORAGE.to_owned())?
            .plans
            .get(id)
            .is_some_and(|p| p.status == BookingState::Armed)
        {
            s.skip(id, false)?;
            let _ = CalendarChanged.emit(app);
        }
    }
    Ok(())
}

fn resolve(app: &tauri::AppHandle, state: &AppState, plan: &Plan) -> Option<MeetingRecording> {
    if scope(app, state, plan.twin()).as_ref() != Some(&plan.scope) {
        return None;
    }
    let mut m = with_calendar(app, state, None, |c| {
        meeting_for(c, &plan.request, plan.twin())
    })
    .ok()?;
    if !plan.matches(&m) {
        return None;
    }
    m.automatic = true;
    Some(m)
}

// 录音线程在打开设备前再查一次，避免权限或截止在启动期间变化。
pub(crate) fn capture_clock(
    app: &tauri::AppHandle,
    session: &str,
) -> Option<std::sync::Arc<luna_audio::CaptureClock>> {
    let state = app.state::<AppState>();
    let s = app.try_state::<Scheduler>()?;
    let plan = s
        .book
        .lock()
        .ok()?
        .plans
        .values()
        .find(|p| p.status == BookingState::Claimed && p.session == session)
        .cloned();
    let (first, twin) = {
        let active = s.active.lock().ok()?;
        let a = active.as_ref()?;
        (!a.started(), a.twin)
    };
    if first && resolve(app, &state, &plan?).is_none() {
        return None;
    }
    // 暂停后续录只要麦克风还能用：对方那一路没了，和手动录音一样降级，不中断整场。
    let ready = if first {
        capture_ready(app, &state, twin)
    } else {
        recording::automatic_ready(app, &state, RecordingCaptureSource::Mic)
    };
    if !ready || !unlocked() {
        return None;
    }
    let identity = scope(app, &state, twin)?;
    let active = s.active.lock().ok()?;
    let a = active.as_ref()?;
    let now = Utc::now().timestamp_millis();
    if a.session != session || a.scope != identity || a.stopping || a.expired(now, Instant::now()) {
        return None;
    }
    if first {
        let book = s.book.lock().ok()?;
        if book.paused
            || now < a.window.start
            || !book
                .plans
                .values()
                .any(|p| p.status == BookingState::Claimed && p.session == session)
        {
            return None;
        }
    }
    Some(a.clock.clone())
}

/// 该提前备转写模型的那一场。开着实时转写的预约到点要先把权重读进内存才开麦，
/// 冷启动要好几秒；末 10 秒不再备，免得和到点那次装载撞在一起。
fn warm_candidate(book: &Book, now: i64) -> Option<&Plan> {
    book.plans
        .values()
        .filter(|p| {
            !book.paused
                && p.purpose != Purpose::Recording
                && p.status == BookingState::Armed
                && (10_000..=60_000).contains(&p.window.start.saturating_sub(now))
        })
        .min_by_key(|p| p.window.start)
}

/// 只备模型：不开麦克风。失败不处理——到点那次会再试一遍并照常只存录音。
fn warm_transcriber(app: &tauri::AppHandle, state: &AppState, scheduler: &Scheduler) {
    let plan = scheduler
        .book
        .lock()
        .ok()
        .and_then(|book| warm_candidate(&book, Utc::now().timestamp_millis()).cloned());
    let Some(plan) = plan else { return };
    let Ok(mut warmed) = scheduler.warmed.lock() else {
        return;
    };
    if warmed.as_ref() == Some(&plan.session)
        || state.recording().state().session_open()
        || resolve(app, state, &plan).is_none()
    {
        return;
    }
    *warmed = Some(plan.session);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _ = app.state::<AppState>().ensure_asr_provider_ready(&app);
    });
}

fn tick(app: &tauri::AppHandle, uninterrupted: bool) {
    let state = app.state::<AppState>();
    let s = app.state::<Scheduler>();
    let generation = power_epoch();
    let instant = Instant::now();
    let now = Utc::now().timestamp_millis();
    let Ok(mut active) = s.active.lock() else {
        return;
    };
    let mut announce = false;
    let mut stop = None;
    let mut finished = None;
    if let Some(a) = active.as_mut() {
        if !a.announced && a.started() {
            announce = true;
            a.announced = true;
        }
        if !state.recording().owns_session(&a.session) {
            finished = active.take();
        } else if !a.stopping && a.expired(now, Instant::now()) {
            a.stopping = true;
            stop = Some(a.session.clone());
        } else if !a.stopping && !a.taken_over {
            let remaining = Duration::from_millis(a.window.stop.saturating_sub(now).max(0) as u64);
            a.clock.resume_until(
                generation,
                instant
                    .saturating_duration_since(a.clock.epoch())
                    .saturating_add(remaining),
            );
        }
    }
    drop(active);
    if announce {
        let _ = CalendarChanged.emit(app);
    }
    if let Some(session) = stop {
        if state.recording().stop(Some(session.clone())).is_err() {
            if let Ok(mut slot) = s.active.lock() {
                if let Some(a) = slot.as_mut().filter(|a| a.session == session) {
                    a.stopping = false;
                }
            }
        }
        let _ = CalendarChanged.emit(app);
    }
    if let Some(a) = &finished {
        if let Some(frame) = a.clock.snapshot() {
            if std::env::var_os("LUNA_DEBUG_CALENDAR").is_some() {
                eprintln!(
                    "[calendar] target_ms={} claim_ms={} first_us={} last_us={}",
                    a.window.start,
                    a.claimed_ms,
                    frame.first_nanos / 1000,
                    frame.last_nanos / 1000
                );
            }
        } else {
            s.missed(&a.session);
        }
        let _ = CalendarChanged.emit(app);
    }
    let due: Vec<_> = {
        let Ok(book) = s.book.lock() else { return };
        book.plans
            .iter()
            .filter(|(_, p)| p.status == BookingState::Armed && p.window.start <= now)
            .map(|(id, p)| (id.clone(), p.clone()))
            .collect()
    };
    for (id, plan) in due {
        // 只有前场确实正按时停存，且本场准点到达，才允许等待交接。
        if let Ok(mut active) = s.active.lock() {
            if active
                .as_mut()
                .is_some_and(|a| a.wait_for_handoff(&plan, now, uninterrupted))
            {
                continue;
            }
        }
        let handoff = finished
            .as_ref()
            .is_some_and(|a| a.handoff.as_ref() == Some(&plan.session));
        let meeting = resolve(app, &state, &plan);
        let ready = generation & 1 == 0
            && meeting.is_some()
            && !state.recording().state().session_open()
            && unlocked()
            && capture_ready(app, &state, plan.twin());
        let (epoch, claimed_ms) = (Instant::now(), Utc::now().timestamp_millis());
        let result = s.commit_decision(|book| {
            let in_time =
                handoff && claimed_ms < plan.window.stop && claimed_ms - plan.window.start <= 5000;
            let due_at = if in_time {
                plan.window.start
            } else {
                claimed_ms
            };
            book.claim(&id, &plan.session, due_at, uninterrupted, ready)
        });
        let launch = match result {
            Ok(launch) => launch,
            Err(error) => {
                if error == STORAGE {
                    s.missed(&plan.session);
                }
                continue;
            }
        };
        if let Some(m) = meeting.filter(|_| launch) {
            let persisted = epoch.elapsed();
            let Ok(mut slot) = s.active.lock() else {
                continue;
            };
            if slot.is_some() {
                drop(slot);
                s.missed(&plan.session);
                continue;
            }
            let active = Active::new(&plan, claimed_ms, epoch);
            if generation != power_epoch() {
                drop(slot);
                s.missed(&plan.session);
                continue;
            }
            *slot = Some(active);
            drop(slot);
            let (live, twin) = (m.live, m.twin);
            let target = if live { m.target.clone() } else { None };
            let started = recording::start_scheduled(app, &state, &plan.session, m).is_ok();
            if std::env::var_os("LUNA_DEBUG_CALENDAR").is_some() {
                eprintln!(
                    "[calendar] claim_ms={claimed_ms} persist_us={} controller_us={} started={started}",
                    persisted.as_micros(),
                    epoch.elapsed().saturating_sub(persisted).as_micros()
                );
            }
            if started {
                let _ = MeetingRecordingRequested(Some(MeetingLaunch {
                    automatic: true,
                    request: Some(plan.request.clone()),
                    live,
                    twin,
                    target,
                }))
                .emit_to(app, "recording-hud");
            } else {
                if let Ok(mut slot) = s.active.lock() {
                    *slot = None;
                }
                s.missed(&plan.session);
            }
        }
        let _ = CalendarChanged.emit(app);
    }
    warm_transcriber(app, &state, &s);
    update_countdown(app, &state, &s);
}

pub(crate) fn install(app: &tauri::App) {
    if !cfg!(target_os = "macos") {
        return;
    }
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let path = dir.join("calendar-execution.json");
    let book = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<Book>(&bytes) {
            Ok(mut b) => {
                b.plans.retain(|_, p| match p.purpose {
                    Purpose::Recording | Purpose::Live => true,
                    Purpose::Meeting => cfg!(feature = "voice-clone"),
                    Purpose::Unknown => false,
                });
                b
            }
            Err(_) => return,
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Book::default(),
        Err(_) => return,
    };
    app.manage(Scheduler {
        path,
        changed: Default::default(),
        countdown: Mutex::default(),
        warmed: Mutex::default(),
        book: Mutex::new(book),
        active: Mutex::new(None),
    });
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let mut previous: Option<(Instant, i64)> = None;
        loop {
            let scheduler = handle.state::<Scheduler>();
            let idle = scheduler.active.lock().is_ok_and(|a| a.is_none()) && !has_plans(&handle);
            if idle {
                scheduler.changed.notified().await;
            }
            let now = (Instant::now(), Utc::now().timestamp_millis());
            let uninterrupted = idle
                || previous.is_some_and(|(last, utc)| {
                    let gap = now.0.duration_since(last).as_millis() as i64;
                    gap <= 2000 && (now.1 - utc - gap).abs() < 500
                });
            previous = Some(now);
            let app = handle.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || tick(&app, uninterrupted)).await;
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn booking() -> Book {
        let plan = Plan {
            purpose: Purpose::Recording,
            request: MeetingRecordingRequest {
                revision: 1,
                id: "local".into(),
                occurrence_date: "2026-12-12".into(),
            },
            processing: None,
            scope: "fixture".into(),
            session: "one".into(),
            window: Window {
                start: 1_000,
                stop: 20_000,
            },
            status: BookingState::Armed,
        };
        Book {
            plans: BTreeMap::from([("occurrence".into(), plan)]),
            paused: false,
        }
    }

    #[test]
    fn only_an_armed_live_booking_warms_the_transcriber_and_not_in_the_last_seconds() {
        let mut b = booking();
        b.plans.get_mut("occurrence").unwrap().window.start = 100_000;
        assert!(
            warm_candidate(&b, 50_000).is_none(),
            "只录音的预约用不上模型"
        );
        b.plans.get_mut("occurrence").unwrap().purpose = Purpose::Live;
        assert!(warm_candidate(&b, 39_999).is_none());
        assert!(warm_candidate(&b, 40_000).is_some());
        assert!(warm_candidate(&b, 90_000).is_some());
        assert!(warm_candidate(&b, 90_001).is_none());
        b.paused = true;
        assert!(warm_candidate(&b, 50_000).is_none());
        b.paused = false;
        b.plans.get_mut("occurrence").unwrap().status = BookingState::Skipped;
        assert!(warm_candidate(&b, 50_000).is_none());
    }

    /// 改了时间，约好的那次就不作数；卡上得说出来，不能悄悄变回「可预约」。
    /// 系列拆成两条后，之后各次的预约跟到新的那条；之前的不动。
    #[test]
    fn bookings_after_a_split_follow_the_new_series() {
        let mut b = Book::default();
        for day in ["2026-12-09", "2026-12-16"] {
            let mut plan = booking().plans.remove("occurrence").unwrap();
            plan.request.occurrence_date = day.into();
            b.plans.insert(occurrence_id("local", day), plan);
        }
        b.follow_split("local", "new", "2026-12-09");
        assert_eq!(b.plans.len(), 2);
        assert_eq!(
            b.plans[&occurrence_id("local", "2026-12-09")].request.id,
            "local"
        );
        assert_eq!(
            b.plans[&occurrence_id("new", "2026-12-16")].request.id,
            "new"
        );
    }

    #[test]
    fn a_booking_withdrawn_by_an_edit_says_so_until_it_is_booked_again() {
        let mut plan = booking().plans.remove("occurrence").unwrap();
        let moved = Window {
            start: 5_000,
            stop: 25_000,
        };
        let at = |plan: &Plan, scope, window, now| shown(Some(plan), scope, window, None, now);
        assert!(at(&plan, "fixture", plan.window, 0) == Some(BookingState::Armed));
        assert!(
            at(&plan, "another microphone", plan.window, 0) == Some(BookingState::Changed),
            "换了麦克风，旧预约也不作数"
        );
        let original = plan.window;
        plan.withdraw();
        for window in [moved, original] {
            assert!(
                at(&plan, "fixture", window, 0) == Some(BookingState::Changed),
                "改回原来的时间也不恢复"
            );
            assert!(at(&plan, "fixture", window, window.start).is_none());
        }
        let mut b = booking();
        b.plans.insert("occurrence".into(), plan);
        assert!(b.claim("occurrence", "one", 1000, true, true).is_err());

        let mut skipped = booking().plans.remove("occurrence").unwrap();
        skipped.status = BookingState::Skipped;
        assert!(
            at(&skipped, "fixture", moved, 0) == Some(BookingState::Available),
            "自己取消的不算"
        );
        let mut running = booking().plans.remove("occurrence").unwrap();
        running.status = BookingState::Claimed;
        running.withdraw();
        assert!(running.status == BookingState::Skipped);
    }

    #[test]
    fn changing_the_processing_choice_invalidates_the_booking() {
        let mut plan = booking().plans.remove("occurrence").unwrap();
        let mut meeting = MeetingRecording {
            id: "occurrence".into(),
            window: plan.window,
            automatic: false,
            live: false,
            transcribe: false,
            twin: false,
            target: None,
            organize: Organizer::Off,
            title: String::new(),
            start: Utc::now().naive_utc(),
        };
        assert!(plan.matches(&meeting));
        meeting.transcribe = true;
        assert!(!plan.matches(&meeting));
        plan.processing = Some((None, Organizer::Off));
        assert!(plan.matches(&meeting));
        meeting.live = true;
        assert!(!plan.matches(&meeting));
        plan.purpose = Purpose::Live;
        assert!(plan.matches(&meeting));
        meeting.organize = Organizer::MeetingMinutes;
        assert!(!plan.matches(&meeting));
        meeting.organize = Organizer::Off;
        meeting.target = Some("en".into());
        assert!(!plan.matches(&meeting));
        // 「开会」多授权了对方那一路和分身：和只录音的预约互不冒充。
        meeting.target = None;
        meeting.twin = true;
        assert!(!plan.matches(&meeting));
        plan.purpose = Purpose::Meeting;
        assert!(plan.matches(&meeting));
        meeting.twin = false;
        assert!(!plan.matches(&meeting));
    }

    #[test]
    fn a_booking_of_an_unknown_kind_never_reads_as_a_recording() {
        let mut saved = serde_json::to_value(booking()).unwrap();
        saved["plans"]["occurrence"]["purpose"] = "Twin".into();
        let read: Book = serde_json::from_value(saved).unwrap();
        assert!(read.plans["occurrence"].purpose == Purpose::Unknown);
    }

    #[test]
    fn claim_is_consumed_once_and_never_by_a_stale_timer() {
        let mut b = booking();
        assert!(b.claim("occurrence", "old", 1000, true, true).is_err());
        assert!(!b.claim("occurrence", "one", 999, true, true).unwrap());
        assert!(b.claim("occurrence", "one", 1000, true, true).unwrap());
        let mut recovered: Book = serde_json::from_slice(&serde_json::to_vec(&b).unwrap()).unwrap();
        assert!(recovered
            .claim("occurrence", "one", 1001, true, true)
            .is_err());
    }

    #[test]
    fn a_durable_claim_is_required_and_cannot_be_replayed_after_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let scheduler = Scheduler {
            path: dir.path().join("missing/book.json"),
            changed: Default::default(),
            countdown: Mutex::default(),
            warmed: Mutex::default(),
            book: Mutex::new(booking()),
            active: Mutex::new(None),
        };
        let claim = |book: &mut Book| book.claim("occurrence", "one", 1000, true, true);
        assert!(scheduler.commit_decision(claim).is_err());
        assert!(scheduler.book.lock().unwrap().plans["occurrence"].status == BookingState::Armed);
        std::fs::create_dir(dir.path().join("missing")).unwrap();
        assert_eq!(scheduler.commit_decision(claim), Ok(true));
        let mut saved: Book =
            serde_json::from_slice(&std::fs::read(&scheduler.path).unwrap()).unwrap();
        assert!(claim(&mut saved).is_err());
    }

    #[test]
    fn process_exit_on_either_side_of_claim_does_not_reopen_capture() {
        const ROOT: &str = "LUNA_TEST_CALENDAR_EXIT_ROOT";
        if let Some(root) = std::env::var_os(ROOT) {
            let scheduler = Scheduler {
                path: PathBuf::from(root).join("book.json"),
                changed: Default::default(),
                countdown: Mutex::default(),
                warmed: Mutex::default(),
                book: Mutex::new(booking()),
                active: Mutex::new(None),
            };
            scheduler.commit(|_| Ok(())).unwrap();
            if std::env::var_os("LUNA_TEST_CALENDAR_EXIT_AFTER_CLAIM").is_some() {
                assert!(scheduler
                    .commit_decision(|book| book.claim("occurrence", "one", 1000, true, true))
                    .unwrap());
            }
            std::process::exit(86);
        }
        for after in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "calendar::schedule::tests::process_exit_on_either_side_of_claim_does_not_reopen_capture"])
                .env(ROOT, dir.path())
                .env_remove("LUNA_TEST_CALENDAR_EXIT_AFTER_CLAIM");
            if after {
                child.env("LUNA_TEST_CALENDAR_EXIT_AFTER_CLAIM", "1");
            }
            assert_eq!(child.status().unwrap().code(), Some(86));
            let mut book: Book =
                serde_json::from_slice(&std::fs::read(dir.path().join("book.json")).unwrap())
                    .unwrap();
            let result = book.claim("occurrence", "one", 1001, false, true);
            if after {
                assert!(result.is_err());
                assert!(book.plans["occurrence"].status == BookingState::Claimed);
            } else {
                assert_eq!(result, Ok(false));
                assert!(book.plans["occurrence"].status == BookingState::Missed);
            }
        }
    }

    #[test]
    fn skip_during_startup_blocks_capture_and_late_failure_does_not_overwrite_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut book = booking();
        assert!(book.claim("occurrence", "one", 1000, true, true).unwrap());
        let active = Active::new(&book.plans["occurrence"], 1000, Instant::now());
        let scheduler = Scheduler {
            path: dir.path().join("book.json"),
            changed: Default::default(),
            countdown: Mutex::default(),
            warmed: Mutex::default(),
            book: Mutex::new(book),
            active: Mutex::new(Some(active)),
        };
        scheduler.skip("occurrence", true).unwrap();
        scheduler.missed("one");
        let saved: Book = serde_json::from_slice(&std::fs::read(&scheduler.path).unwrap()).unwrap();
        assert!(saved.plans["occurrence"].status == BookingState::Skipped);
        let guard = scheduler.active.lock().unwrap();
        assert!(guard.as_ref().unwrap().expired(1001, Instant::now()));
    }

    #[test]
    fn pause_skip_conflict_and_wake_never_late_start() {
        for (paused, ready, continuous) in [
            (true, true, true),
            (false, false, true),
            (false, true, false),
        ] {
            let mut b = booking();
            b.paused = paused;
            assert!(!b
                .claim("occurrence", "one", 1000, continuous, ready)
                .unwrap());
            b.paused = false;
            assert!(b.claim("occurrence", "one", 1001, true, true).is_err());
        }
        let mut b = booking();
        b.plans.get_mut("occurrence").unwrap().status = BookingState::Skipped;
        assert!(b.claim("occurrence", "one", 1000, true, true).is_err());
    }

    #[test]
    fn due_window_forbids_early_capture_and_catch_up() {
        for lead in [0, 15, 30, 60, 300, 600] {
            let w = Window {
                start: 1_000_000 - lead * 1000,
                stop: 1_300_000,
            };
            assert_eq!(w.due(w.start - 1, true), Due::Wait);
            assert_eq!(w.due(w.start, true), Due::Start);
            assert_eq!(w.due(w.start + 2000, true), Due::Start);
            assert_eq!(w.due(w.start + 2001, true), Due::Missed);
            assert_eq!(w.due(w.start, false), Due::Missed);
            assert_eq!(w.due(w.stop, true), Due::Missed);
        }
    }
    // 手动授权的设备计时，独立于托盘、锁屏和自动授权验收。只输出时间与成功标记。
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires explicit consent and a signed macOS microphone test bundle"]
    fn manual_mic_frame_timing() {
        use crate::platform::{
            macos,
            permissions::{PermissionKind, PermissionManager as _, PermissionStatus},
        };
        use luna_audio::{CaptureConfig, CaptureMode, RecordingFormat, SaveSpec};
        assert_eq!(
            std::env::var("LUNA_MIC_TEST_CONSENT").as_deref(),
            Ok("60-short-local")
        );
        let dir = tempfile::tempdir().unwrap();
        eprintln!(
            "lock_gate={} requesting_mic",
            macos::screen_lock::can_start_capture()
        );
        tauri::async_runtime::block_on(async {
            tokio::time::timeout(
                Duration::from_secs(120),
                macos::permissions::request_microphone_access_and_wait(),
            )
            .await
            .expect("microphone test consent timed out");
        });
        assert_eq!(
            macos::MacPermissionManager.check(PermissionKind::Microphone),
            PermissionStatus::Granted
        );
        let mut failures = 0;
        for lead in [0_i64, 30_000] {
            let mut delays = Vec::new();
            for n in 0..30 {
                let start = Utc::now().timestamp_millis() + 100 + lead;
                let target = start - lead;
                let mut book = booking();
                book.plans.get_mut("occurrence").unwrap().window = Window {
                    start: target,
                    stop: start + 60_000,
                };
                let path = dir.path().join("probe.wav");
                let cfg = CaptureConfig {
                    mode: CaptureMode::RealtimeStream,
                    save: Some(SaveSpec {
                        format: RecordingFormat::Wav,
                        path: path.to_string_lossy().into_owned(),
                        sample_rate: 16000,
                    }),
                    ..Default::default()
                };
                let (tx, _rx) = std::sync::mpsc::channel();
                std::thread::sleep(Duration::from_millis(250));
                let epoch = Instant::now();
                let claim = Utc::now().timestamp_millis();
                let mut first = None;
                let mut saved = false;
                if book.claim("occurrence", "one", claim, true, true).unwrap() {
                    let a = Active::new(&book.plans["occurrence"], claim, epoch);
                    if let Ok(handle) =
                        luna_audio::start_capture(&cfg, tx, Some(a.clock.clone()), None)
                    {
                        while !a.started() && epoch.elapsed() < Duration::from_secs(3) {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        std::thread::sleep(Duration::from_millis(150));
                        let parts = handle.stop();
                        first = a.clock.snapshot().map(|f| f.first_nanos / 1000);
                        saved = parts.len() == 1
                            && parts[0].abs_end > 0
                            && std::fs::metadata(&path).is_ok_and(|m| m.len() > 44);
                    }
                }
                let stop = epoch.elapsed().as_micros();
                if path.exists() {
                    std::fs::remove_file(&path).unwrap();
                }
                eprintln!("mic lead={lead} n={n} target={target} claim={claim} first_us={first:?} stop_us={stop} saved={saved}");
                if let Some(offset) = first.filter(|_| saved && claim >= target) {
                    delays.push((claim - target) as u64 * 1000 + offset);
                } else {
                    failures += 1;
                }
            }
            delays.sort_unstable();
            let p95 = delays.get(28);
            eprintln!("mic group={lead} count={} p95_us={p95:?}", delays.len());
            if p95.is_none_or(|p| *p > 2_000_000) {
                failures += 1;
            }
        }
        dir.close().unwrap();
        assert_eq!(failures, 0);
    }

    #[test]
    fn scheduled_capture_uses_the_audio_clock_and_writes_first_part() {
        use luna_audio::{
            CaptureConfig, CaptureMode, ExternalSourceSpec, RecordingFormat, SaveSpec,
        };
        let dir = tempfile::tempdir().unwrap();
        for lead in [0, 30_000] {
            for n in 0..30 {
                let mut book = booking();
                let target = 100_000 - lead;
                book.plans.get_mut("occurrence").unwrap().window = Window {
                    start: target,
                    stop: 120_000,
                };
                assert!(!book
                    .claim("occurrence", "one", target - 1, true, true)
                    .unwrap());
                let claim = target + n * 8;
                assert!(book.claim("occurrence", "one", claim, true, true).unwrap());
                let a = Active::new(&book.plans["occurrence"], claim, Instant::now());
                let path = dir.path().join(format!("{lead}-{n}.wav"));
                let cfg = CaptureConfig {
                    mode: CaptureMode::RealtimeStream,
                    save: Some(SaveSpec {
                        format: RecordingFormat::Wav,
                        path: path.to_string_lossy().into_owned(),
                        sample_rate: 16000,
                    }),
                    ..Default::default()
                };
                let (tx, _rx) = std::sync::mpsc::channel();
                let (handle, mut source) = luna_audio::start_external_capture(
                    &cfg,
                    tx,
                    ExternalSourceSpec {
                        sample_rate: 16000,
                        channels: 1,
                    },
                    Some(a.clock.clone()),
                    None,
                )
                .unwrap();
                assert!(!a.started());
                source.push_f32(&[0.25; 3200]);
                let first = a.clock.snapshot().unwrap().first_nanos;
                source.push_f32(&[0.5; 3200]);
                drop(source);
                let parts = handle.stop();
                assert_eq!(a.clock.snapshot().unwrap().first_nanos, first);
                assert_eq!(parts.len(), 1);
                assert!(std::fs::metadata(&parts[0].path).unwrap().len() > 44);
            }
        }
    }

    #[test]
    fn takeover_cancel_clock_rollback_and_adjacent_release_are_session_bound() {
        let b = booking();
        let epoch = Instant::now();
        let mut a = Active::new(&b.plans["occurrence"], 1000, epoch);
        assert!(a.take_over("one", 1500).is_err());
        a.clock.mark_captured(160);
        assert!(a.take_over("other", 1500).is_err());
        assert!(a.expired(500, epoch + Duration::from_secs(19)));
        let mut manual = Active::new(&b.plans["occurrence"], 1000, epoch);
        assert!(manual.clock.mark_captured(160));
        manual.take_over("one", 1500).unwrap();
        manual.cancel();
        assert!(manual.clock.mark_captured(160));
        assert!(!manual.expired(22000, epoch + Duration::from_secs(21)));
        let mut next = b.plans["occurrence"].clone();
        next.window = Window {
            start: 20000,
            stop: 40000,
        };
        next.session = "two".into();
        assert!(!a.wait_for_handoff(&next, 20000, true));
        a.stopping = true;
        assert!(a.wait_for_handoff(&next, 20000, true));
        assert!(a.wait_for_handoff(&next, 24999, true));
        assert!(!a.wait_for_handoff(&next, 25000, true));
        assert!(!a.wait_for_handoff(&next, 21000, false));
        next.session = "three".into();
        assert!(!a.wait_for_handoff(&next, 21000, true));
        a.cancel();
        assert!(!a.clock.mark_captured(160));
        assert!(a.expired(1500, epoch));
    }

    #[test]
    fn utc_window_respects_dst_and_stop_extension() {
        let mut fields = EventFields {
            start: "2026-03-08T01:50".into(),
            end: "2026-03-08T03:10".into(),
            zone: "America/Toronto".into(),
            title: "test".into(),
            all_day: false,
            repeat: None,
            notes: String::new(),
            meeting_url: String::new(),
            reminder_minutes: None,
            location: String::new(),
        };
        let settings = MeetingSettings {
            mode: Mode::AudioOnly,
            start_early_seconds: 30,
            stop_late_minutes: 5,
            ..Default::default()
        };
        let w = Window::resolve(&fields, &settings).unwrap();
        assert_eq!(w.stop - w.start, 1_530_000);
        fields.start = "2026-03-08T02:20".into();
        assert!(Window::resolve(&fields, &settings).is_none());
        fields.all_day = true;
        assert!(Window::resolve(&fields, &settings).is_none());
    }
}
