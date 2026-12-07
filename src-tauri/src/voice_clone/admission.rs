//! 语音克隆的模式准入（TDD-18 §6.3 准入表，Rust 单一所有者裁决）。
//!
//! 行是已在进行的一方，列是新请求；一格的结论只有三种：放行、带副作用放行、拒绝。多方同时在
//! 进行时逐方裁决：任一方拒绝即拒绝，否则合并全部副作用。表本身是纯数据（[`cell`]），测试逐格
//! 对照规格，执行副作用的是编排层。

/// 已在进行的一方（准入表的行）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Activity {
    /// 训练录音（含供应商验证录音）。
    TrainingRecording,
    /// 试听打开（「我的声音」页或向导试听步，持有 Speak 会话，未必在发声）。
    PreviewOpen,
    /// 会议分身的本场。
    TwinSession,
    /// 语音对话。
    VoiceAssistant,
    /// 会议录音。
    MeetingRecording,
    /// 语音输入。
    VoiceInput,
    /// 系统朗读在播（暂停不算在播）。
    SystemTtsPlaying,
}

/// 新请求（准入表的列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    /// 开始训练录音。
    TrainingRecording,
    /// 试听发声（合成或重播一句）。
    PreviewSpeech,
    /// 开本场。
    TwinSession,
    /// 开始语音对话。
    VoiceAssistant,
    /// 开始会议录音。
    MeetingRecording,
    /// 开始语音输入。
    VoiceInput,
    /// 开始或继续系统朗读。
    SystemTts,
}

/// 放行时编排层须先做的事。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Effect {
    /// 录制期间试听不发声。
    MutePreviewSpeech,
    /// 关闭试听的 Speak 会话。
    ClosePreviewSession,
    /// 停掉正在播的克隆句（取消原因 `tts_preempted`）。
    StopCloneSpeech,
    /// 停系统朗读（须等主线程确认已停才开声）。
    StopSystemTts,
    /// 会议分身的自动队列暂停出队。
    PauseAutoQueue,
}

/// 拒绝原因（界面按它选文案）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Rejection {
    /// 训练录音进行中。
    TrainingInProgress,
    /// 会议分身本场进行中。
    TwinInProgress,
    /// 语音对话进行中。
    AssistantInProgress,
    /// 麦克风被占用（占用者另由麦克风仲裁给出）。
    MicrophoneBusy,
    /// 系统朗读在播（训练录音不能开始，避免录进样本）。
    SystemTtsPlaying,
}

/// 一格的结论。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell {
    /// 放行。
    Allow,
    /// 放行，但先做这些事。
    AllowWith(&'static [Effect]),
    /// 拒绝。
    Reject(Rejection),
    /// 不归本表：按现行麦克风仲裁（会议录音与语音输入之间）。
    MicArbiter,
}

/// 准入表的一格。
#[must_use]
pub const fn cell(active: Activity, request: Request) -> Cell {
    use Activity as A;
    use Cell::{Allow, AllowWith, MicArbiter, Reject};
    use Effect as E;
    use Rejection as X;
    use Request as R;
    match (active, request) {
        // 训练录音：任何克隆声与系统朗读都不出声，避免录进样本。
        (A::TrainingRecording, R::TrainingRecording) => Reject(X::TrainingInProgress),
        (A::TrainingRecording, R::PreviewSpeech | R::TwinSession | R::SystemTts) => {
            Reject(X::TrainingInProgress)
        }
        (A::TrainingRecording, R::VoiceAssistant | R::MeetingRecording | R::VoiceInput) => {
            Reject(X::MicrophoneBusy)
        }
        // 试听打开。
        (A::PreviewOpen, R::TrainingRecording) => AllowWith(&[E::MutePreviewSpeech]),
        (A::PreviewOpen, R::PreviewSpeech) => Allow,
        (A::PreviewOpen, R::TwinSession | R::VoiceAssistant) => {
            AllowWith(&[E::ClosePreviewSession])
        }
        (A::PreviewOpen, R::MeetingRecording | R::VoiceInput) => Allow,
        (A::PreviewOpen, R::SystemTts) => AllowWith(&[E::StopCloneSpeech]),
        // 本场。
        (A::TwinSession, R::TrainingRecording | R::PreviewSpeech | R::TwinSession) => {
            Reject(X::TwinInProgress)
        }
        (A::TwinSession, R::VoiceAssistant) => Reject(X::TwinInProgress),
        (A::TwinSession, R::MeetingRecording | R::VoiceInput) => Allow,
        (A::TwinSession, R::SystemTts) => AllowWith(&[E::StopCloneSpeech, E::PauseAutoQueue]),
        // 语音对话。
        (A::VoiceAssistant, R::TrainingRecording | R::MeetingRecording | R::VoiceInput) => {
            Reject(X::MicrophoneBusy)
        }
        (A::VoiceAssistant, R::PreviewSpeech | R::TwinSession | R::VoiceAssistant) => {
            Reject(X::AssistantInProgress)
        }
        (A::VoiceAssistant, R::SystemTts) => AllowWith(&[E::StopCloneSpeech]),
        // 会议录音 / 语音输入。
        (A::MeetingRecording | A::VoiceInput, R::TrainingRecording | R::VoiceAssistant) => {
            Reject(X::MicrophoneBusy)
        }
        (A::MeetingRecording | A::VoiceInput, R::PreviewSpeech | R::TwinSession | R::SystemTts) => {
            Allow
        }
        (A::MeetingRecording | A::VoiceInput, R::MeetingRecording | R::VoiceInput) => MicArbiter,
        // 系统朗读在播。
        (A::SystemTtsPlaying, R::TrainingRecording) => Reject(X::SystemTtsPlaying),
        (A::SystemTtsPlaying, R::PreviewSpeech | R::VoiceAssistant) => {
            AllowWith(&[E::StopSystemTts])
        }
        (A::SystemTtsPlaying, R::TwinSession) => AllowWith(&[E::PauseAutoQueue]),
        (A::SystemTtsPlaying, R::MeetingRecording | R::VoiceInput | R::SystemTts) => Allow,
    }
}

/// 多方同时在进行时的裁决：任一方拒绝即拒绝（按行的固定次序取第一个拒绝原因），否则合并
/// 全部副作用（去重、按固定次序）。麦克风仲裁的格不归本表，在这一层放行。
///
/// # Errors
/// 任一在进行的一方拒绝这个请求。
pub fn admit(active: &[Activity], request: Request) -> Result<Vec<Effect>, Rejection> {
    let mut effects = Vec::new();
    for &activity in active {
        match cell(activity, request) {
            Cell::Reject(reason) => return Err(reason),
            Cell::AllowWith(more) => effects.extend_from_slice(more),
            Cell::Allow | Cell::MicArbiter => {}
        }
    }
    effects.sort_unstable();
    effects.dedup();
    Ok(effects)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Activity as A;
    use Effect as E;
    use Rejection as X;
    use Request as R;

    const ROWS: [Activity; 7] = [
        A::TrainingRecording,
        A::PreviewOpen,
        A::TwinSession,
        A::VoiceAssistant,
        A::MeetingRecording,
        A::VoiceInput,
        A::SystemTtsPlaying,
    ];
    const COLS: [Request; 7] = [
        R::TrainingRecording,
        R::PreviewSpeech,
        R::TwinSession,
        R::VoiceAssistant,
        R::MeetingRecording,
        R::VoiceInput,
        R::SystemTts,
    ];

    /// TDD-18 §6.3 准入表逐格（行 = 已在进行，列 = 新请求）。对角线「—」取同类不叠加的含义：
    /// 训练、本场、语音对话不能开第二份；试听内发声与系统朗读自身的抢占由各自控制器管。
    fn expected(row: Activity, col: Request) -> Cell {
        use Cell::{Allow, AllowWith, MicArbiter, Reject};
        match (row, col) {
            (A::TrainingRecording, R::TrainingRecording) => Reject(X::TrainingInProgress),
            (A::TrainingRecording, R::PreviewSpeech) => Reject(X::TrainingInProgress),
            (A::TrainingRecording, R::TwinSession) => Reject(X::TrainingInProgress),
            (A::TrainingRecording, R::VoiceAssistant) => Reject(X::MicrophoneBusy),
            (A::TrainingRecording, R::MeetingRecording) => Reject(X::MicrophoneBusy),
            (A::TrainingRecording, R::VoiceInput) => Reject(X::MicrophoneBusy),
            (A::TrainingRecording, R::SystemTts) => Reject(X::TrainingInProgress),

            (A::PreviewOpen, R::TrainingRecording) => AllowWith(&[E::MutePreviewSpeech]),
            (A::PreviewOpen, R::PreviewSpeech) => Allow,
            (A::PreviewOpen, R::TwinSession) => AllowWith(&[E::ClosePreviewSession]),
            (A::PreviewOpen, R::VoiceAssistant) => AllowWith(&[E::ClosePreviewSession]),
            (A::PreviewOpen, R::MeetingRecording) => Allow,
            (A::PreviewOpen, R::VoiceInput) => Allow,
            (A::PreviewOpen, R::SystemTts) => AllowWith(&[E::StopCloneSpeech]),

            (A::TwinSession, R::TrainingRecording) => Reject(X::TwinInProgress),
            (A::TwinSession, R::PreviewSpeech) => Reject(X::TwinInProgress),
            (A::TwinSession, R::TwinSession) => Reject(X::TwinInProgress),
            (A::TwinSession, R::VoiceAssistant) => Reject(X::TwinInProgress),
            (A::TwinSession, R::MeetingRecording) => Allow,
            (A::TwinSession, R::VoiceInput) => Allow,
            (A::TwinSession, R::SystemTts) => AllowWith(&[E::StopCloneSpeech, E::PauseAutoQueue]),

            (A::VoiceAssistant, R::TrainingRecording) => Reject(X::MicrophoneBusy),
            (A::VoiceAssistant, R::PreviewSpeech) => Reject(X::AssistantInProgress),
            (A::VoiceAssistant, R::TwinSession) => Reject(X::AssistantInProgress),
            (A::VoiceAssistant, R::VoiceAssistant) => Reject(X::AssistantInProgress),
            (A::VoiceAssistant, R::MeetingRecording) => Reject(X::MicrophoneBusy),
            (A::VoiceAssistant, R::VoiceInput) => Reject(X::MicrophoneBusy),
            (A::VoiceAssistant, R::SystemTts) => AllowWith(&[E::StopCloneSpeech]),

            (A::MeetingRecording, R::TrainingRecording) => Reject(X::MicrophoneBusy),
            (A::MeetingRecording, R::PreviewSpeech) => Allow,
            (A::MeetingRecording, R::TwinSession) => Allow,
            (A::MeetingRecording, R::VoiceAssistant) => Reject(X::MicrophoneBusy),
            (A::MeetingRecording, R::MeetingRecording) => MicArbiter,
            (A::MeetingRecording, R::VoiceInput) => MicArbiter,
            (A::MeetingRecording, R::SystemTts) => Allow,

            (A::VoiceInput, R::TrainingRecording) => Reject(X::MicrophoneBusy),
            (A::VoiceInput, R::PreviewSpeech) => Allow,
            (A::VoiceInput, R::TwinSession) => Allow,
            (A::VoiceInput, R::VoiceAssistant) => Reject(X::MicrophoneBusy),
            (A::VoiceInput, R::MeetingRecording) => MicArbiter,
            (A::VoiceInput, R::VoiceInput) => MicArbiter,
            (A::VoiceInput, R::SystemTts) => Allow,

            (A::SystemTtsPlaying, R::TrainingRecording) => Reject(X::SystemTtsPlaying),
            (A::SystemTtsPlaying, R::PreviewSpeech) => AllowWith(&[E::StopSystemTts]),
            (A::SystemTtsPlaying, R::TwinSession) => AllowWith(&[E::PauseAutoQueue]),
            (A::SystemTtsPlaying, R::VoiceAssistant) => AllowWith(&[E::StopSystemTts]),
            (A::SystemTtsPlaying, R::MeetingRecording) => Allow,
            (A::SystemTtsPlaying, R::VoiceInput) => Allow,
            (A::SystemTtsPlaying, R::SystemTts) => Allow,
        }
    }

    #[test]
    fn every_cell_matches_the_spec_table() {
        for row in ROWS {
            for col in COLS {
                assert_eq!(cell(row, col), expected(row, col), "{row:?} × {col:?}");
            }
        }
    }

    #[test]
    fn combining_rejects_on_any_row_and_merges_effects() {
        // 试听开着、系统朗读在播，用户点「试听」：先停朗读，试听本身放行。
        assert_eq!(
            admit(&[A::PreviewOpen, A::SystemTtsPlaying], R::PreviewSpeech),
            Ok(vec![E::StopSystemTts])
        );
        // 录制期间试听仍开着：发声被录制拒绝。
        assert_eq!(
            admit(&[A::PreviewOpen, A::TrainingRecording], R::PreviewSpeech),
            Err(X::TrainingInProgress)
        );
        // 试听开着时开始录制：允许，期间试听不发声。
        assert_eq!(
            admit(&[A::PreviewOpen], R::TrainingRecording),
            Ok(vec![E::MutePreviewSpeech])
        );
        // 双轨录音进行中，试听照常发声（与转译并行）。
        assert_eq!(admit(&[A::MeetingRecording], R::PreviewSpeech), Ok(vec![]));
        // 什么都没在进行。
        assert_eq!(admit(&[], R::TrainingRecording), Ok(vec![]));
        // 副作用去重：两处都要求停克隆声，只出现一次。
        assert_eq!(
            admit(&[A::TwinSession, A::PreviewOpen], R::SystemTts),
            Ok(vec![E::StopCloneSpeech, E::PauseAutoQueue])
        );
    }
}
