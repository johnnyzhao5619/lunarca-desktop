//! 两态判定（TDD-18 §6.7）：语音克隆空间此刻是设置向导还是会议分身首页，向导在哪一步、为什么回到
//! 录制。纯函数，输入是本人声线列表与本账户的向导进度；前端只按结果渲染（ADR-003）。
//!
//! - **当前声线**：不带 `replaces`、状态在 `creating` / `create_unknown` / `pending_verification` /
//!   `processing` / `ready` / `disabled` 之一（与服务端「每账户一条」同一口径，TDD-18 §4.1）。
//! - **替换声线**：带 `replaces` 的那条。替换在途不改变两态：当前声线可用时照常是首页。
//! - 当前声线 `ready` 且不需重录 → 向导做完（试听、连接两步都完成或跳过）即首页，否则停在没做完的
//!   那一步；当前声线在建 → `waiting`；当前声线不能说话（`needs_rerecord`、`disabled`）或没有当前声线
//!   → 有在建的替换就 `waiting`，否则 `record` 并带原因（最新一条是失败的就报失败原因）。

use luna_cloud::voice::{VoiceDto, VoiceState};
use serde::{Deserialize, Serialize};

use super::training::{failure_reason, FailureReason};

/// 空间显示哪一面。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// 设置向导。
    Setup,
    /// 会议分身首页。
    Home,
}

/// 向导的步骤。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SetupStep {
    /// 录制。
    Record,
    /// 等声音做好。
    Waiting,
    /// 试听。
    Preview,
    /// 连接助手（可跳过）。
    Connect,
}

/// 回到录制的原因。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupReason {
    /// 这家此刻没有可用的合成模型：声音不能说话，要重新录制。
    NeedsRerecord,
    /// 声音被供应商停用。
    Disabled,
    /// 最近一次没做成。
    Failed {
        /// 原因归类。
        reason: FailureReason,
    },
}

/// 本账户的向导进度（按账户存，TDD-18 §6.1；做完或跳过的步骤之后不再出现）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupProgress {
    /// 试听步做完。
    #[serde(default)]
    pub preview_done: bool,
    /// 连接步做完或跳过。
    #[serde(default)]
    pub connect_done: bool,
}

impl SetupProgress {
    /// 记一步做完（只有试听与连接两步可记；其余步骤由声线状态决定）。
    pub fn complete(&mut self, step: SetupStep) {
        match step {
            SetupStep::Preview => self.preview_done = true,
            SetupStep::Connect => self.connect_done = true,
            SetupStep::Record | SetupStep::Waiting => {}
        }
    }
}

/// 判定结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decision {
    /// 哪一面。
    pub surface: Surface,
    /// 向导步骤（首页为 `None`）。
    pub setup_step: Option<SetupStep>,
    /// 回到录制的原因（只在 `record` 步可能有）。
    pub setup_reason: Option<SetupReason>,
}

impl Decision {
    fn setup(step: SetupStep, reason: Option<SetupReason>) -> Self {
        Self {
            surface: Surface::Setup,
            setup_step: Some(step),
            setup_reason: reason,
        }
    }
}

fn is_creating(state: VoiceState) -> bool {
    matches!(
        state,
        VoiceState::Creating
            | VoiceState::CreateUnknown
            | VoiceState::PendingVerification
            | VoiceState::Processing
    )
}

/// 本账户的当前声线。
#[must_use]
pub fn current_voice(voices: &[VoiceDto]) -> Option<&VoiceDto> {
    voices.iter().find(|voice| {
        voice.replaces.is_none()
            && (is_creating(voice.state)
                || matches!(voice.state, VoiceState::Ready | VoiceState::Disabled))
    })
}

/// 替换中的声线（失败、删除中的不算）。
#[must_use]
pub fn replacement_voice(voices: &[VoiceDto]) -> Option<&VoiceDto> {
    voices.iter().find(|voice| {
        voice.replaces.is_some() && (is_creating(voice.state) || voice.state == VoiceState::Ready)
    })
}

/// 能说话的声线：当前声线可用且不需重录（试听、会议分身都用它）。
#[must_use]
pub fn speaking_voice(voices: &[VoiceDto]) -> Option<&VoiceDto> {
    current_voice(voices).filter(|voice| voice.state.can_speak() && !voice.needs_rerecord)
}

/// 最新的一条（按创建时刻；读不出时刻的排最前）。
fn newest(voices: &[VoiceDto]) -> Option<&VoiceDto> {
    voices
        .iter()
        .filter(|voice| voice.state != VoiceState::Revoked)
        .max_by_key(|voice| voice.created_at_secs())
}

/// 两态与向导步骤。
#[must_use]
pub fn decide(voices: &[VoiceDto], progress: SetupProgress) -> Decision {
    let current = current_voice(voices);
    if speaking_voice(voices).is_some() {
        return if !progress.preview_done {
            Decision::setup(SetupStep::Preview, None)
        } else if !progress.connect_done {
            Decision::setup(SetupStep::Connect, None)
        } else {
            Decision {
                surface: Surface::Home,
                setup_step: None,
                setup_reason: None,
            }
        };
    }
    let replacing = replacement_voice(voices).is_some();
    if current.is_some_and(|voice| is_creating(voice.state)) || replacing {
        return Decision::setup(SetupStep::Waiting, None);
    }
    let failed = newest(voices)
        .filter(|voice| voice.state == VoiceState::Failed)
        .map(|voice| SetupReason::Failed {
            reason: failure_reason(voice.failure_code.as_deref()),
        });
    let reason = failed.or_else(|| {
        current.map(|voice| {
            if voice.state == VoiceState::Disabled {
                SetupReason::Disabled
            } else {
                SetupReason::NeedsRerecord
            }
        })
    });
    Decision::setup(SetupStep::Record, reason)
}

/// 重新录制时提交带的 `replaces`：已有当前声线就替换它。
#[must_use]
pub fn replaces_for_submission(voices: &[VoiceDto]) -> Option<String> {
    current_voice(voices).map(|voice| voice.id.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(id: &str, state: VoiceState, at: &str) -> VoiceDto {
        VoiceDto {
            id: id.into(),
            provider: "elevenlabs".into(),
            label: "Me".into(),
            state,
            failure_code: None,
            replaces: None,
            supports_speed: true,
            needs_rerecord: false,
            created_at: Some(format!("2026-12-0{at}T00:00:00Z")),
        }
    }

    fn replacing(id: &str, old: &str, state: VoiceState, at: &str) -> VoiceDto {
        VoiceDto {
            replaces: Some(old.into()),
            ..voice(id, state, at)
        }
    }

    const DONE: SetupProgress = SetupProgress {
        preview_done: true,
        connect_done: true,
    };

    fn step(voices: &[VoiceDto], progress: SetupProgress) -> (Surface, Option<SetupStep>) {
        let decision = decide(voices, progress);
        (decision.surface, decision.setup_step)
    }

    #[test]
    fn without_a_voice_the_wizard_starts_at_recording() {
        assert_eq!(
            decide(&[], SetupProgress::default()),
            Decision::setup(SetupStep::Record, None)
        );
        assert_eq!(
            decide(&[], DONE),
            Decision::setup(SetupStep::Record, None),
            "删掉声音后回到向导，即便向导做完过"
        );
    }

    #[test]
    fn a_voice_in_the_making_waits_and_every_creating_state_counts() {
        for state in [
            VoiceState::Creating,
            VoiceState::CreateUnknown,
            VoiceState::PendingVerification,
            VoiceState::Processing,
        ] {
            assert_eq!(
                step(&[voice("v1", state, "1")], SetupProgress::default()),
                (Surface::Setup, Some(SetupStep::Waiting)),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_ready_voice_walks_preview_then_connect_then_home() {
        let ready = [voice("v1", VoiceState::Ready, "1")];
        assert_eq!(
            step(&ready, SetupProgress::default()),
            (Surface::Setup, Some(SetupStep::Preview))
        );
        let mut progress = SetupProgress::default();
        progress.complete(SetupStep::Preview);
        assert_eq!(
            step(&ready, progress),
            (Surface::Setup, Some(SetupStep::Connect))
        );
        progress.complete(SetupStep::Connect);
        assert_eq!(step(&ready, progress), (Surface::Home, None));
        progress.complete(SetupStep::Record);
        assert_eq!(progress, DONE, "录制与等待两步不记进度");
    }

    /// 替换在途不改变两态：旧声音照常可用时仍是首页；替换失败时旧声音不动。
    #[test]
    fn a_replacement_in_flight_does_not_change_the_surface() {
        let old = voice("v1", VoiceState::Ready, "1");
        for state in [
            VoiceState::Creating,
            VoiceState::PendingVerification,
            VoiceState::Processing,
            VoiceState::Failed,
        ] {
            let voices = [old.clone(), replacing("v2", "v1", state, "2")];
            assert_eq!(step(&voices, DONE), (Surface::Home, None), "{state:?}");
            assert_eq!(speaking_voice(&voices).map(|v| v.id.as_str()), Some("v1"));
        }
        let voices = [
            old.clone(),
            replacing("v2", "v1", VoiceState::Processing, "2"),
        ];
        assert_eq!(
            replacement_voice(&voices).map(|v| v.id.as_str()),
            Some("v2")
        );
        assert_eq!(replaces_for_submission(&voices).as_deref(), Some("v1"));
        assert_eq!(replaces_for_submission(&[]), None, "首次录制不带 replaces");
    }

    #[test]
    fn a_voice_that_cannot_speak_goes_back_to_recording_with_its_reason() {
        let rerecord = VoiceDto {
            needs_rerecord: true,
            ..voice("v1", VoiceState::Ready, "1")
        };
        assert_eq!(
            decide(std::slice::from_ref(&rerecord), DONE),
            Decision::setup(SetupStep::Record, Some(SetupReason::NeedsRerecord))
        );
        assert_eq!(speaking_voice(std::slice::from_ref(&rerecord)), None);
        assert_eq!(
            replaces_for_submission(std::slice::from_ref(&rerecord)).as_deref(),
            Some("v1"),
            "重录替换掉不能说话的那条"
        );
        assert_eq!(
            decide(&[voice("v1", VoiceState::Disabled, "1")], DONE),
            Decision::setup(SetupStep::Record, Some(SetupReason::Disabled))
        );
        // 重录已在路上：等它。
        let voices = [rerecord, replacing("v2", "v1", VoiceState::Processing, "2")];
        assert_eq!(
            step(&voices, DONE),
            (Surface::Setup, Some(SetupStep::Waiting))
        );
    }

    #[test]
    fn the_newest_failure_is_the_reason_and_deleting_voices_are_not() {
        let failed = VoiceDto {
            failure_code: Some("sample_rejected".into()),
            ..voice("v1", VoiceState::Failed, "2")
        };
        assert_eq!(
            decide(std::slice::from_ref(&failed), SetupProgress::default()),
            Decision::setup(
                SetupStep::Record,
                Some(SetupReason::Failed {
                    reason: FailureReason::Sample
                })
            )
        );
        // 用户删掉的声音（删除中）不是当前声线，也不是原因。
        assert_eq!(
            decide(
                &[voice("v0", VoiceState::Deleting, "3"), failed.clone()],
                DONE
            ),
            Decision::setup(SetupStep::Record, None)
        );
        // 不能说话的声音之后又失败了一次替换：报失败原因。
        let rerecord = VoiceDto {
            needs_rerecord: true,
            ..voice("v0", VoiceState::Ready, "1")
        };
        let failed_replacement = VoiceDto {
            replaces: Some("v0".into()),
            ..failed
        };
        assert!(matches!(
            decide(&[rerecord, failed_replacement], DONE).setup_reason,
            Some(SetupReason::Failed { .. })
        ));
    }
}
