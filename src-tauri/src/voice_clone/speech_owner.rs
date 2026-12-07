//! 发声仲裁（TDD-18 §6.4 ⑤）：克隆声与系统朗读的开始 / 继续只由这一个 Rust 所有者裁决。
//!
//! - 切换先停前一方：克隆声要开口时系统朗读在播，须先停朗读、**等主线程确认已停**才开声；
//!   用户开始或继续系统朗读时克隆声在播，先停克隆声（取消原因 `tts_preempted`）。
//! - 训练录音期间两方都不许出声（PRD-22-003 的例外），避免录进样本。
//! - 系统朗读暂停不算在播。
//!
//! 纯状态机，不碰平台：调用方拿到裁决后去执行停止 / 开声，再回报结果。

/// 此刻谁在发声。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Voicing {
    /// 没有人。
    Idle,
    /// 克隆声在播这一代次。
    Clone {
        /// 代次。
        generation: u64,
    },
    /// 克隆声等系统朗读停下（主线程确认前不开声）。
    CloneAwaitingTtsStop {
        /// 代次。
        generation: u64,
    },
    /// 系统朗读在播。
    SystemTts,
}

/// 克隆声开口的裁决。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneStart {
    /// 直接开声。
    Go,
    /// 先停系统朗读；收到主线程确认（[`SpeechOwner::system_tts_stopped`]）后才可开声。
    StopSystemTtsFirst,
}

/// 系统朗读开始 / 继续的裁决。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TtsStart {
    /// 直接朗读。
    Go,
    /// 先停这一代克隆声（取消原因 `tts_preempted`），再朗读。
    StopCloneFirst {
        /// 被停的代次。
        generation: u64,
    },
}

/// 发声被拒。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoicingBlocked {
    /// 训练录音进行中。
    TrainingInProgress,
}

/// 发声所有者。
#[derive(Debug)]
pub struct SpeechOwner {
    voicing: Voicing,
    training: bool,
}

impl Default for SpeechOwner {
    fn default() -> Self {
        Self {
            voicing: Voicing::Idle,
            training: false,
        }
    }
}

impl SpeechOwner {
    /// 此刻谁在发声。
    #[must_use]
    pub fn voicing(&self) -> Voicing {
        self.voicing
    }

    /// 训练录音开始 / 结束。开始时若有人在发声，返回须停的那一方。
    pub fn set_training(&mut self, training: bool) -> Voicing {
        self.training = training;
        if training {
            std::mem::replace(&mut self.voicing, Voicing::Idle)
        } else {
            Voicing::Idle
        }
    }

    /// 克隆声要开口（测试发声 / 本场手动说出 / 助手回复）。
    ///
    /// # Errors
    /// 训练录音进行中。
    pub fn begin_clone(&mut self, generation: u64) -> Result<CloneStart, VoicingBlocked> {
        if self.training {
            return Err(VoicingBlocked::TrainingInProgress);
        }
        if self.voicing == Voicing::SystemTts {
            self.voicing = Voicing::CloneAwaitingTtsStop { generation };
            return Ok(CloneStart::StopSystemTtsFirst);
        }
        self.voicing = Voicing::Clone { generation };
        Ok(CloneStart::Go)
    }

    /// 主线程确认系统朗读已停（或已暂停）。返回此刻可以开声的克隆代次。
    pub fn system_tts_stopped(&mut self) -> Option<u64> {
        match self.voicing {
            Voicing::CloneAwaitingTtsStop { generation } => {
                self.voicing = Voicing::Clone { generation };
                Some(generation)
            }
            Voicing::SystemTts => {
                self.voicing = Voicing::Idle;
                None
            }
            _ => None,
        }
    }

    /// 克隆声这一代结束（播完、停止或失败）。旧代次的回报不影响新代次。
    pub fn clone_ended(&mut self, generation: u64) {
        if matches!(
            self.voicing,
            Voicing::Clone { generation: g } | Voicing::CloneAwaitingTtsStop { generation: g }
                if g == generation
        ) {
            self.voicing = Voicing::Idle;
        }
    }

    /// 用户开始或继续系统朗读。
    ///
    /// # Errors
    /// 训练录音进行中。
    pub fn begin_system_tts(&mut self) -> Result<TtsStart, VoicingBlocked> {
        if self.training {
            return Err(VoicingBlocked::TrainingInProgress);
        }
        let decision = match self.voicing {
            Voicing::Clone { generation } | Voicing::CloneAwaitingTtsStop { generation } => {
                TtsStart::StopCloneFirst { generation }
            }
            Voicing::Idle | Voicing::SystemTts => TtsStart::Go,
        };
        self.voicing = Voicing::SystemTts;
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_speech_waits_for_the_system_tts_to_be_confirmed_stopped() {
        let mut owner = SpeechOwner::default();
        assert_eq!(owner.begin_system_tts(), Ok(TtsStart::Go));
        assert_eq!(owner.begin_clone(1), Ok(CloneStart::StopSystemTtsFirst));
        assert_eq!(
            owner.voicing(),
            Voicing::CloneAwaitingTtsStop { generation: 1 }
        );
        assert_eq!(owner.system_tts_stopped(), Some(1), "主线程确认后才开声");
        assert_eq!(owner.voicing(), Voicing::Clone { generation: 1 });
    }

    #[test]
    fn starting_or_resuming_system_tts_stops_the_clone_first() {
        let mut owner = SpeechOwner::default();
        assert_eq!(owner.begin_clone(3), Ok(CloneStart::Go));
        assert_eq!(
            owner.begin_system_tts(),
            Ok(TtsStart::StopCloneFirst { generation: 3 })
        );
        assert_eq!(owner.voicing(), Voicing::SystemTts);
        // 被停的克隆句晚到的结束回报不改变当前发声者。
        owner.clone_ended(3);
        assert_eq!(owner.voicing(), Voicing::SystemTts);
        // 朗读暂停不算在播：克隆声可直接开口。
        assert_eq!(owner.system_tts_stopped(), None);
        assert_eq!(owner.begin_clone(4), Ok(CloneStart::Go));
    }

    #[test]
    fn training_silences_both_and_refuses_new_voicing() {
        let mut owner = SpeechOwner::default();
        assert_eq!(owner.begin_clone(1), Ok(CloneStart::Go));
        assert_eq!(owner.set_training(true), Voicing::Clone { generation: 1 });
        assert_eq!(
            owner.begin_clone(2),
            Err(VoicingBlocked::TrainingInProgress)
        );
        assert_eq!(
            owner.begin_system_tts(),
            Err(VoicingBlocked::TrainingInProgress)
        );
        owner.set_training(false);
        assert_eq!(owner.begin_system_tts(), Ok(TtsStart::Go));
    }

    #[test]
    fn stale_generations_do_not_end_the_current_clone() {
        let mut owner = SpeechOwner::default();
        assert_eq!(owner.begin_clone(5), Ok(CloneStart::Go));
        owner.clone_ended(4);
        assert_eq!(owner.voicing(), Voicing::Clone { generation: 5 });
        owner.clone_ended(5);
        assert_eq!(owner.voicing(), Voicing::Idle);
    }
}
