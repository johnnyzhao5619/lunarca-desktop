//! PRD-24-012。独立于采音的单场授权，开场、接管和播放均归原分身控制器。
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TwinAction {
    Install,
    Setup,
    Arm,
    Start,
    Cancel,
    View,
}

pub(super) fn twin_key(id: &str) -> String {
    format!("twin:{id}")
}

pub(super) fn twin_window(c: &Calendar, request: &MeetingRecordingRequest) -> Option<Window> {
    let (fields, _) = local_event(c, request).ok()?;
    Window::timed(&fields, 0, 0)
}

pub(super) fn twin_scope(app: &tauri::AppHandle, state: &AppState) -> Option<String> {
    let account = crate::account_scope::account_key(&crate::account_scope::current_in(app)?);
    let bytes = serde_json::to_vec(&(account, state.vault_root())).ok()?;
    Some(format!("{:x}", Sha256::digest(bytes)))
}

pub(super) fn twin_option(app: &tauri::AppHandle, state: &AppState) -> Option<TwinAction> {
    if !cfg!(feature = "voice-clone") {
        return None;
    }
    if !luna_config::apps::is_enabled(
        &state.settings_snapshot(),
        luna_config::apps::VOICE_CLONE_APP.id,
    ) {
        return Some(TwinAction::Install);
    }
    Some(if twin_ready(app, state) {
        TwinAction::Arm
    } else {
        TwinAction::Setup
    })
}

#[cfg(feature = "voice-clone")]
fn twin_ready(app: &tauri::AppHandle, state: &AppState) -> bool {
    use crate::voice_clone;
    voice_clone::availability_now(app, state, crate::cloud::evaluate_for(app)).is_available()
        && voice_clone::known_voices(app).is_some_and(|voices| {
            let selected = voice_clone::selected_voice(app);
            voice_clone::surface::speaking_voice(&voices, selected.as_deref()).is_some()
        })
}

#[cfg(not(feature = "voice-clone"))]
fn twin_ready(_: &tauri::AppHandle, _: &AppState) -> bool {
    false
}

pub(super) fn twin_action(
    option: TwinAction,
    plan: Option<&Plan>,
    window: Window,
    now: i64,
) -> TwinAction {
    match plan.map(|p| p.status) {
        Some(BookingState::Armed) => TwinAction::Cancel,
        Some(BookingState::Claimed) => TwinAction::View,
        _ if option == TwinAction::Arm && now >= window.start => TwinAction::Start,
        _ => option,
    }
}

pub(super) fn arm_twin(
    app: &tauri::AppHandle,
    state: &AppState,
    scheduler: &Scheduler,
    request: MeetingRecordingRequest,
    key: String,
) -> Result<(), String> {
    if !unlocked() || twin_option(app, state) != Some(TwinAction::Arm) {
        return Err(CAPTURE_UNAVAILABLE.into());
    }
    let session = uuid::Uuid::now_v7().to_string();
    let start_now = crate::ipc::apps::with_calendar_lifecycle(app, || {
        with_calendar(app, state, None, |c| {
            if c.revision != request.revision {
                return Err(CONFLICT.into());
            }
            let window = twin_window(c, &request).ok_or(INVALID)?;
            let scope = twin_scope(app, state).ok_or(CAPTURE_UNAVAILABLE)?;
            scheduler.commit_decision(|book| {
                let now = Utc::now().timestamp_millis();
                if book.paused
                    || window.stop <= now
                    || book.plans.get(&key).is_some_and(|p| {
                        matches!(p.status, BookingState::Armed | BookingState::Claimed)
                    })
                {
                    return Err(CONFLICT.into());
                }
                let immediate = window.start <= now;
                book.plans.retain(|_, p| p.window.stop > now);
                book.plans.insert(
                    key,
                    Plan {
                        request,
                        purpose: Purpose::Twin,
                        processing: None,
                        scope,
                        window,
                        status: if immediate {
                            BookingState::Claimed
                        } else {
                            BookingState::Armed
                        },
                        session: session.clone(),
                    },
                );
                Ok(immediate)
            })
        })
    })?;
    if start_now {
        launch_twin(app, session);
    }
    Ok(())
}

#[cfg(feature = "voice-clone")]
pub(crate) fn revoke_twins(app: &tauri::AppHandle) -> Result<(), String> {
    let Some(s) = app.try_state::<Scheduler>() else {
        return Ok(());
    };
    if s.book
        .lock()
        .map_err(|_| STORAGE)?
        .plans
        .values()
        .any(|p| p.purpose == Purpose::Twin)
    {
        s.commit(|b| {
            b.plans.retain(|_, p| p.purpose != Purpose::Twin);
            Ok(())
        })?;
        let _ = CalendarChanged.emit(app);
    }
    Ok(())
}

#[cfg(any(feature = "voice-clone", test))]
fn owns_session(plan: &Plan, session: &str, now: i64) -> bool {
    plan.purpose == Purpose::Twin
        && plan.session == session
        && plan.status == BookingState::Claimed
        && now >= plan.window.start
        && now < plan.window.stop
}

#[cfg(feature = "voice-clone")]
pub(crate) fn twin_may_open(app: &tauri::AppHandle, session: &str) -> bool {
    let state = app.state::<AppState>();
    if !unlocked() || twin_option(app, &state) != Some(TwinAction::Arm) {
        return false;
    }
    let scope = twin_scope(app, &state);
    let now = Utc::now().timestamp_millis();
    app.try_state::<Scheduler>().is_some_and(|s| {
        s.book.lock().is_ok_and(|b| {
            !b.paused
                && b.plans
                    .values()
                    .any(|p| owns_session(p, session, now) && scope.as_ref() == Some(&p.scope))
        })
    })
}

#[cfg(feature = "voice-clone")]
pub(crate) fn twin_current(app: &tauri::AppHandle, session: &str) -> bool {
    let now = Utc::now().timestamp_millis();
    app.try_state::<Scheduler>().is_some_and(|s| {
        s.book
            .lock()
            .is_ok_and(|b| b.plans.values().any(|p| owns_session(p, session, now)))
    })
}

#[cfg(feature = "voice-clone")]
pub(crate) fn twin_finished(app: &tauri::AppHandle, session: &str) {
    if let Some(s) = app.try_state::<Scheduler>() {
        let _ = s.commit(|b| {
            let key = b
                .plans
                .iter()
                .find(|(_, p)| p.purpose == Purpose::Twin && p.session == session)
                .map(|(key, _)| key.clone())
                .ok_or(CONFLICT)?;
            b.plans.remove(&key);
            Ok(())
        });
        let _ = CalendarChanged.emit(app);
    }
}

pub(super) fn launch_twin(app: &tauri::AppHandle, session: String) {
    #[cfg(feature = "voice-clone")]
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if twin_may_open(&app, &session) {
                crate::voice_clone::lease_cache::refresh_if_stale(&app).await;
                if let Some(controller) =
                    app.try_state::<crate::voice_clone::twin_runtime::TwinController>()
                {
                    controller.open_calendar(&app, session);
                    return;
                }
            }
            twin_finished(&app, &session);
        });
    }
    #[cfg(not(feature = "voice-clone"))]
    app.state::<Scheduler>().missed(&session);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn twin_and_live_transcription_have_independent_grants_and_deadlines() {
        let mut b = super::super::tests::booking();
        let mut plan = b.plans["occurrence"].clone();
        let recording = b.plans.get_mut("occurrence").unwrap();
        recording.purpose = Purpose::Live;
        recording.processing = Some((None, Organizer::Off));
        plan.purpose = Purpose::Twin;
        plan.session = "twin".into();
        let key = twin_key("occurrence");
        let window = plan.window;
        b.plans.insert(key.clone(), plan);
        assert!(twin_action(TwinAction::Arm, b.plans.get(&key), window, 500) == TwinAction::Cancel);
        assert!(b.claim(&key, "twin", 1000, true, true).unwrap());
        assert!(b.plans["occurrence"].status == BookingState::Armed);
        assert!(owns_session(&b.plans[&key], "twin", 1000));
        assert!(!owns_session(&b.plans[&key], "other", 1000));
        assert!(!owns_session(&b.plans[&key], "twin", window.stop));
        assert!(!owns_session(&b.plans["occurrence"], "one", 1000));
        assert!(b.claim("occurrence", "one", 1000, true, true).unwrap());
        assert!(!owns_session(&b.plans["occurrence"], "one", 1000));
    }
}
