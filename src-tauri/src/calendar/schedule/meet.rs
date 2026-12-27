//! PRD-24-012。会议卡上的「开会」：录音（两路、实时转写）和会议分身是一份授权、一起开、一起停。
use super::*;

/// 开场前这么久之内点「开会」就直接开；再早是预约。
const JOIN_EARLY_MS: i64 = 15 * 60_000;

/// 「开会」此刻是哪一种。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MeetAction {
    Install,
    Setup,
    Arm,
    Start,
}

/// 开着「开会」要的东西齐不齐；没有这项能力的构建为 `None`。
pub(super) fn meet_option(app: &tauri::AppHandle, state: &AppState) -> Option<MeetAction> {
    if !cfg!(feature = "voice-clone") {
        return None;
    }
    if !luna_config::apps::is_enabled(
        &state.settings_snapshot(),
        luna_config::apps::VOICE_CLONE_APP.id,
    ) {
        return Some(MeetAction::Install);
    }
    Some(if twin_ready(app, state) {
        MeetAction::Arm
    } else {
        MeetAction::Setup
    })
}

/// 会议分身此刻开得出来：能用，也有声音。
#[cfg(feature = "voice-clone")]
pub(crate) fn twin_ready(app: &tauri::AppHandle, state: &AppState) -> bool {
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

/// 这场日程给不给「开会」。正在录的、散了的、已经约好还没到时候的都不给。
pub(super) fn meet_action(
    option: MeetAction,
    plan: Option<&Plan>,
    running: bool,
    window: Window,
    now: i64,
) -> Option<MeetAction> {
    let soon = now >= window.start - JOIN_EARLY_MS;
    let armed = plan.is_some_and(|p| p.status == BookingState::Armed);
    if running || now >= window.stop || (armed && !soon) {
        return None;
    }
    Some(match option {
        MeetAction::Arm if soon => MeetAction::Start,
        _ => option,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meet_starts_right_before_the_meeting_and_books_further_out() {
        let mut b = super::super::tests::booking();
        let plan = b.plans.get_mut("occurrence").unwrap();
        let window = Window {
            start: 10 * JOIN_EARLY_MS,
            stop: 12 * JOIN_EARLY_MS,
        };
        let at = |plan: Option<&Plan>, running, now| {
            meet_action(MeetAction::Arm, plan, running, window, now)
        };
        assert_eq!(at(None, false, 0), Some(MeetAction::Arm));
        assert_eq!(
            at(None, false, window.start - JOIN_EARLY_MS),
            Some(MeetAction::Start)
        );
        assert_eq!(at(None, false, window.stop), None, "散会了");
        assert_eq!(at(Some(plan), false, 0), None, "约好了就只留取消");
        assert_eq!(
            at(Some(plan), false, window.start),
            Some(MeetAction::Start),
            "等不及可以先开"
        );
        plan.status = BookingState::Claimed;
        assert_eq!(at(Some(plan), true, window.start), None, "正在开");
        assert_eq!(
            at(Some(plan), false, window.start),
            Some(MeetAction::Start),
            "停了可以再开"
        );
        assert_eq!(
            meet_action(MeetAction::Setup, None, false, window, window.start),
            Some(MeetAction::Setup)
        );
    }
}
