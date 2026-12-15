//! 倒计时只投影已授权的预约，不提前打开设备。跳过以会话标识为准。
use super::*;

#[derive(Clone, PartialEq, Eq, Serialize, Type)]
pub(crate) struct Countdown {
    session: String,
    seconds: u8,
}

#[derive(Clone, Serialize, Type, tauri_specta::Event)]
pub(crate) struct MeetingCountdown(Option<Countdown>);

fn upcoming(book: &Book, now: i64) -> Option<Countdown> {
    if book.paused {
        return None;
    }
    let p = book
        .plans
        .values()
        .filter(|p| {
            p.purpose != Purpose::Twin
                && p.status == BookingState::Armed
                && p.window.start > now
                && p.window.start <= now + 10_000
        })
        .min_by_key(|p| p.window.start)?;
    Some(Countdown {
        session: p.session.clone(),
        seconds: ((p.window.start - now + 999) / 1000) as u8,
    })
}

pub(super) fn update_countdown(app: &tauri::AppHandle, state: &AppState, scheduler: &Scheduler) {
    let mut next = scheduler
        .book
        .lock()
        .ok()
        .and_then(|b| upcoming(&b, Utc::now().timestamp_millis()));
    if next.is_some() && (!unlocked() || state.recording().state().session_open()) {
        next = None;
    }
    let Ok(mut slot) = scheduler.countdown.lock() else {
        return;
    };
    if slot.as_ref().map(|(value, _)| value) == next.as_ref() {
        return;
    }
    let mut shown_here = slot.as_ref().is_some_and(|(_, shown)| *shown);
    if let Some(value) = &next {
        if slot.is_none() {
            let visible = app
                .get_webview_window("recording-hud")
                .is_some_and(|w| w.is_visible().unwrap_or(true));
            shown_here = !visible && crate::show_recording_hud(app);
        }
        *slot = Some((value.clone(), shown_here));
    } else {
        *slot = None;
        if shown_here && !state.recording().state().session_open() {
            crate::hide_recording_hud(app);
        }
    }
    let _ = MeetingCountdown(next).emit_to(app, "recording-hud");
}

fn skip_countdown(book: &mut Book, session: &str) -> Result<(), String> {
    let plan = book
        .plans
        .values_mut()
        .find(|p| {
            p.session == session && p.purpose != Purpose::Twin && p.status == BookingState::Armed
        })
        .ok_or(CONFLICT)?;
    plan.status = BookingState::Skipped;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub(crate) fn calendar_skip_countdown(
    app: tauri::AppHandle,
    window: tauri::Window,
    session: String,
) -> Result<(), String> {
    if window.label() != "recording-hud" {
        return Err(INVALID.into());
    }
    let scheduler = app.try_state::<Scheduler>().ok_or(STORAGE)?;
    scheduler.commit(|book| skip_countdown(book, &session))?;
    let _ = CalendarChanged.emit(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_pending_recordings_count_down_and_skip_is_session_bound() {
        let mut b = super::super::tests::booking();
        let p = b.plans.get_mut("occurrence").unwrap();
        p.window.start = 11_000;
        assert!(upcoming(&b, 999).is_none());
        assert_eq!(upcoming(&b, 1000).unwrap().seconds, 10);
        assert_eq!(upcoming(&b, 10_999).unwrap().seconds, 1);
        assert!(upcoming(&b, 11_000).is_none());
        assert!(skip_countdown(&mut b, "old").is_err());
        b.paused = true;
        assert!(upcoming(&b, 1000).is_none());
        b.paused = false;
        skip_countdown(&mut b, "one").unwrap();
        assert!(upcoming(&b, 1000).is_none());
        assert!(b.claim("occurrence", "one", 11000, true, true).is_err());
    }
}
