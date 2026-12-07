//! 训练模式（TDD-18 §6.6、PRD-22-010/012–019）。Rust 持有全部状态与判定，前端只渲染快照。
//!
//! - 只录专门的训练样本（不从会议录音取样）；样本只在内存，提交成功、确认离页、退出或收尾即清空。
//! - 时长：有效语音判下限、实际提交总时长判上限；短于供应商单段下限的段标出且不计入、不提交。
//! - 提交：操作 ID 设备生成并按账户记下；结果未知先查询、确认失败才允许重试；因权益或名额被拒
//!   保留本批样本。

use std::sync::{Arc, Mutex};

use luna_audio::training::{
    analyze_segment, apply_gain, concat_segments, level_zone, start_training_capture, to_s16,
    wav_bytes, QualityHint, SegmentAnalysis, TrainingCaptureHandle,
};
use luna_cloud::voice::{VoiceDto, VoiceSample, VoiceState};
use serde::Serialize;
use specta::Type;

use super::script::TRAINING_SCRIPT;

// ---------------------------------------------------------------------------------------------
// 纯判定
// ---------------------------------------------------------------------------------------------

/// 录制的接收方（wire 与权益 `inference.speak.training.provider` 同名）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TrainingProvider {
    /// ElevenLabs 即时克隆。
    Elevenlabs,
    /// Cartesia 即时克隆。
    Cartesia,
    /// DeepInfra（Qwen3-TTS 克隆）。
    Deepinfra,
    /// 阿里云百炼（国际站）。建声线是异步的：供应商审核通过才可用。
    Bailian,
}

impl TrainingProvider {
    /// wire 名。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Elevenlabs => "elevenlabs",
            Self::Cartesia => "cartesia",
            Self::Deepinfra => "deepinfra",
            Self::Bailian => "bailian",
        }
    }

    /// 解析 wire 名（不认识的供应商不列出）。
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "elevenlabs" => Some(Self::Elevenlabs),
            "cartesia" => Some(Self::Cartesia),
            "deepinfra" => Some(Self::Deepinfra),
            "bailian" => Some(Self::Bailian),
            _ => None,
        }
    }

    /// 应用内的时长要求（TDD-18 §4.3）。
    #[must_use]
    pub fn requirements(self) -> Requirements {
        match self {
            Self::Elevenlabs => Requirements {
                min_voiced_ms: 60_000,
                max_total_ms: 180_000,
                min_segment_ms: 5_000,
                min_continuous_ms: 0,
            },
            Self::Cartesia => Requirements {
                min_voiced_ms: 10_000,
                max_total_ms: 60_000,
                min_segment_ms: 0,
                min_continuous_ms: 0,
            },
            Self::Deepinfra => Requirements {
                min_voiced_ms: 10_000,
                max_total_ms: 30_000,
                min_segment_ms: 0,
                min_continuous_ms: 0,
            },
            // 百炼要求样本里至少有一段连续朗读够 5 秒。拼成一段上传后服务端看不到分段，只能在这里判。
            Self::Bailian => Requirements {
                min_voiced_ms: 10_000,
                max_total_ms: 20_000,
                min_segment_ms: 0,
                min_continuous_ms: 5_000,
            },
        }
    }

    /// 各段拼成一段上传（只有 ElevenLabs 逐段收）。
    #[must_use]
    pub fn single_sample(self) -> bool {
        !matches!(self, Self::Elevenlabs)
    }
}

/// 一家的时长要求。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
pub struct Requirements {
    /// 有效语音下限（毫秒）。
    pub min_voiced_ms: u32,
    /// 实际提交总时长上限（毫秒）。
    pub max_total_ms: u32,
    /// 单段时长下限（毫秒；0 = 无）。
    pub min_segment_ms: u32,
    /// 计入的段里至少要有一段连续语音不短于它（毫秒；0 = 无。连续的口径见
    /// [`luna_audio::training::longest_run_ms`]）。
    pub min_continuous_ms: u32,
}

/// 时长与可提交判定。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct TrainingProgress {
    /// 计入的有效语音（毫秒）。
    pub voiced_ms: u32,
    /// 将要提交的总时长（毫秒）。
    pub total_ms: u32,
    /// 计入的段里最长的一段连续语音（毫秒）。
    pub longest_run_ms: u32,
    /// 要求。
    pub requirements: Requirements,
    /// 达到下限、未超上限，可以提交。
    pub ready: bool,
    /// 超过上限（提示删减）。
    pub over_limit: bool,
}

/// 一段是否短于单段下限（短的标出、不计入、不提交）。
#[must_use]
pub fn too_short(requirements: Requirements, duration_ms: u64) -> bool {
    duration_ms < u64::from(requirements.min_segment_ms)
}

/// 一段参与计时的长度（毫秒）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentLengths {
    /// 实际时长。
    pub duration_ms: u64,
    /// 有效语音。
    pub voiced_ms: u64,
    /// 最长的一段连续语音。
    pub longest_run_ms: u64,
}

/// 按供应商判定一批段。
#[must_use]
pub fn assess(provider: TrainingProvider, segments: &[SegmentLengths]) -> TrainingProgress {
    let requirements = provider.requirements();
    let counted: Vec<&SegmentLengths> = segments
        .iter()
        .filter(|s| !too_short(requirements, s.duration_ms))
        .collect();
    let sum = |f: fn(&SegmentLengths) -> u64| {
        u32::try_from(counted.iter().map(|s| f(s)).sum::<u64>()).unwrap_or(u32::MAX)
    };
    let voiced_ms = sum(|s| s.voiced_ms);
    let total_ms = sum(|s| s.duration_ms);
    let longest_run_ms = u32::try_from(counted.iter().map(|s| s.longest_run_ms).max().unwrap_or(0))
        .unwrap_or(u32::MAX);
    let over_limit = total_ms > requirements.max_total_ms;
    TrainingProgress {
        voiced_ms,
        total_ms,
        longest_run_ms,
        requirements,
        ready: voiced_ms >= requirements.min_voiced_ms
            && longest_run_ms >= requirements.min_continuous_ms
            && !over_limit,
        over_limit,
    }
}

/// 不能提交的原因（提交按钮旁直接写出；没有原因 = 可以提交）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SubmitBlocker {
    /// 正在上传。
    Submitting,
    /// 上一次提交结果暂不确定：只能先查询（TDD-18 §6.6）。
    Unknown,
    /// 正在录音。
    Recording,
    /// 此刻暂停录制（权益里没有录制去向）。
    TrainingClosed,
    /// 超过总时长上限：丢弃几段。
    OverLimit {
        /// 超出的秒数（向上取整）。
        excess_seconds: u32,
    },
    /// 有效语音不够。
    NeedMoreSpeech {
        /// 还差的秒数（向上取整：差半秒也说差 1 秒，不说差 0 秒）。
        missing_seconds: u32,
    },
    /// 没有一段连续语音够长（百炼）：重录一段，连贯读完、中间不停。
    NeedContinuousSpeech {
        /// 要求的连续秒数。
        seconds: u32,
    },
}

fn ceil_seconds(ms: u32) -> u32 {
    ms.div_ceil(1_000)
}

/// 此刻不能提交的原因。先说正在进行的事（上传、未知、录音），再说时长：超上限先于不够，
/// 因为丢弃几段之后「还差多少」才有意义；总量够了才说「没有一段连续够长」。
fn submit_blocker(
    submission: &SubmissionDto,
    recording: bool,
    progress: Option<&TrainingProgress>,
) -> Option<SubmitBlocker> {
    match submission {
        SubmissionDto::Submitting => return Some(SubmitBlocker::Submitting),
        SubmissionDto::Unknown => return Some(SubmitBlocker::Unknown),
        SubmissionDto::Idle | SubmissionDto::Accepted { .. } => {}
    }
    if recording {
        return Some(SubmitBlocker::Recording);
    }
    let Some(progress) = progress else {
        return Some(SubmitBlocker::TrainingClosed);
    };
    let requirements = progress.requirements;
    if progress.over_limit {
        return Some(SubmitBlocker::OverLimit {
            excess_seconds: ceil_seconds(progress.total_ms - requirements.max_total_ms),
        });
    }
    if progress.voiced_ms < requirements.min_voiced_ms {
        return Some(SubmitBlocker::NeedMoreSpeech {
            missing_seconds: ceil_seconds(requirements.min_voiced_ms - progress.voiced_ms),
        });
    }
    if progress.longest_run_ms < requirements.min_continuous_ms {
        return Some(SubmitBlocker::NeedContinuousSpeech {
            seconds: ceil_seconds(requirements.min_continuous_ms),
        });
    }
    None
}

/// 「结果待确认」：服务端至少在最后一次送出这么久之后，才可能判定供应商「确认没有」（TDD-18 §4.1：
/// 上游请求超时加余量、至少 10 分钟，且连续两次完整列表都没有）。
pub const UNKNOWN_SETTLE_SECS: u32 = 10 * 60;

/// 「结果待确认」持续这么久仍无法确认即转运营人工处理（TDD-18 §4.1）。
pub const UNKNOWN_MANUAL_SECS: u32 = 24 * 60 * 60;

/// 失败的原因归类（按服务端稳定失败码，TDD-18 §4.1）。只有样本问题才建议重录；其余都说明不是样本
/// 的问题、本批样本可以原样再提交，并按码给出能做的事。所有 `failed` 都已释放名额。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FailureReason {
    /// 供应商明确说样本有问题（`sample_rejected`）：重录。
    Sample,
    /// 本人验证没有通过或超时（`verification_failed`）：重新提交并完成验证。
    Verification,
    /// 服务方在这家的套餐或密钥权限不含即时克隆（`clone_not_permitted`）：换另一家，或等运营处理。
    NotPermitted,
    /// 供应商侧的声线名额已满（`provider_voice_limit`）：稍后再试或换另一家。
    ProviderVoiceLimit,
    /// 供应商限流或并发已满（`provider_busy`）：过几分钟再提交。
    ProviderBusy,
    /// 服务端或配置问题，归运营处理（`request_rejected` / `provider_unauthorized`）：稍后再试，仍失败
    /// 联系支持并附上码。
    Operator {
        /// 原样的失败码（给支持看）。
        code: String,
    },
    /// 通用「没建成」（`provider_rejected`），以及不认识的码（按它兜底，带上原码）。
    Generic {
        /// 不认识的码原样带上；`provider_rejected` 与没有码时为 `None`。
        code: Option<String>,
    },
}

/// 失败码 → 原因归类。
#[must_use]
pub fn failure_reason(code: Option<&str>) -> FailureReason {
    match code {
        Some("sample_rejected") => FailureReason::Sample,
        Some("verification_failed") => FailureReason::Verification,
        Some("clone_not_permitted") => FailureReason::NotPermitted,
        Some("provider_voice_limit") => FailureReason::ProviderVoiceLimit,
        Some("provider_busy") => FailureReason::ProviderBusy,
        Some(code @ ("request_rejected" | "provider_unauthorized")) => FailureReason::Operator {
            code: code.to_owned(),
        },
        Some("provider_rejected") | None => FailureReason::Generic { code: None },
        Some(other) => FailureReason::Generic {
            code: Some(other.to_owned()),
        },
    }
}

/// 一条声线（或这一次提交）此刻走到哪一步：状态卡与声线列表共用。时刻均为 Unix 秒。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceProgress {
    /// 正在上传样本。
    Submitting,
    /// 供应商处理中（`creating` / `processing`）。
    Processing,
    /// 已就绪，可以试听。
    Ready,
    /// 供应商要求本人验证。
    PendingVerification,
    /// 失败。
    Failed {
        /// 原因归类。
        reason: FailureReason,
    },
    /// 结果待确认：服务端后台核对。
    Unknown {
        /// 送出时刻（不知道为 `None`）。
        submitted_at: Option<u32>,
        /// 最早约何时有结论（送出 + [`UNKNOWN_SETTLE_SECS`]）。
        settle_after: Option<u32>,
        /// 最迟何时转人工（送出 + [`UNKNOWN_MANUAL_SECS`]）。
        manual_after: Option<u32>,
    },
    /// 删除中（`deleting` / `delete_unknown`）。
    Deleting,
    /// 被供应商停用。
    Disabled,
    /// 供应商侧已没有这条声线。
    Revoked,
}

/// 声线状态 → 进展。`submitted_at` 只用于「结果待确认」写时刻。
#[must_use]
pub fn progress_of(
    state: VoiceState,
    failure_code: Option<&str>,
    submitted_at: Option<u32>,
) -> VoiceProgress {
    match state {
        VoiceState::Creating | VoiceState::Processing => VoiceProgress::Processing,
        VoiceState::Ready => VoiceProgress::Ready,
        VoiceState::PendingVerification => VoiceProgress::PendingVerification,
        VoiceState::Failed => VoiceProgress::Failed {
            reason: failure_reason(failure_code),
        },
        VoiceState::CreateUnknown => VoiceProgress::Unknown {
            submitted_at,
            settle_after: submitted_at.map(|t| t.saturating_add(UNKNOWN_SETTLE_SECS)),
            manual_after: submitted_at.map(|t| t.saturating_add(UNKNOWN_MANUAL_SECS)),
        },
        VoiceState::Deleting | VoiceState::DeleteUnknown => VoiceProgress::Deleting,
        VoiceState::Disabled => VoiceProgress::Disabled,
        VoiceState::Revoked => VoiceProgress::Revoked,
    }
}

/// 服务端还在推进、过一会儿会变的状态：有它就自动刷新。
#[must_use]
pub fn is_pending(state: VoiceState) -> bool {
    matches!(
        state,
        VoiceState::Creating
            | VoiceState::CreateUnknown
            | VoiceState::PendingVerification
            | VoiceState::Processing
            | VoiceState::Deleting
            | VoiceState::DeleteUnknown
    )
}

/// 自动刷新的第一次间隔。
pub const POLL_FIRST: std::time::Duration = std::time::Duration::from_secs(15);
/// 自动刷新的间隔上限。
pub const POLL_MAX: std::time::Duration = std::time::Duration::from_secs(60);

/// 第 `round` 次（从 0 起）自动刷新前等多久：15 秒起、逐次翻倍、封顶 60 秒。
#[must_use]
pub fn poll_delay(round: u32) -> std::time::Duration {
    POLL_FIRST
        .saturating_mul(1u32 << round.min(8))
        .min(POLL_MAX)
}

/// 提交后的状态卡：这一次提交走到哪一步。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct StatusCard {
    /// 供应商（wire 名）。
    pub provider: String,
    /// 进展。
    pub progress: VoiceProgress,
    /// 本批样本是否还在（失败后可原样再提交，不必重录）。
    pub samples_kept: bool,
}

/// 「你的声线」的一行。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct VoiceRow {
    /// Lunarca 声线 ID。
    pub id: String,
    /// 供应商（wire 名）。
    pub provider: String,
    /// 显示名。
    pub label: String,
    /// 创建时刻（Unix 秒；同名的多条据它区分）。
    pub created_at: Option<u32>,
    /// 进展。
    pub progress: VoiceProgress,
    /// 认不认语速（不认的不显示语速）。
    pub supports_speed: bool,
    /// 这家此刻没有可用的合成模型：要重新录制。
    pub needs_rerecord: bool,
}

impl VoiceRow {
    /// 声线列表里的一条。
    #[must_use]
    pub fn of(voice: &VoiceDto) -> Self {
        let created_at = voice.created_at_secs();
        Self {
            id: voice.id.clone(),
            provider: voice.provider.clone(),
            label: voice.label.clone(),
            created_at,
            progress: progress_of(voice.state, voice.failure_code.as_deref(), created_at),
            supports_speed: voice.supports_speed,
            needs_rerecord: voice.needs_rerecord,
        }
    }
}

fn now_secs() -> Option<u32> {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_secs();
    u32::try_from(secs).ok()
}

/// 电平条上的合适区间（与电平帧同一量化，0..=255；电平条显示自动增益后的电平）：下沿 = 离麦
/// 太远的判据（增益用满仍够不着的线），上沿 = 削波线。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
pub struct LevelZone {
    /// 下沿。
    pub low: u8,
    /// 上沿。
    pub high: u8,
}

// ---------------------------------------------------------------------------------------------
// 快照（前端只渲染它）
// ---------------------------------------------------------------------------------------------

/// 一段的质量提示（wire）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TakeHint {
    /// 没收到声音（整段数字静音）：不计入、不提交，检查麦克风后重录。
    NoSignal,
    /// 环境太吵。
    Noisy,
    /// 削波：默认建议重录，用户可坚持保留。
    Clipped,
    /// 离麦太远。
    TooFar,
}

impl From<QualityHint> for TakeHint {
    fn from(hint: QualityHint) -> Self {
        match hint {
            QualityHint::NoSignal => Self::NoSignal,
            QualityHint::Noisy => Self::Noisy,
            QualityHint::Clipped => Self::Clipped,
            QualityHint::TooFar => Self::TooFar,
        }
    }
}

/// 一段已录的样本。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct TakeDto {
    /// 段在朗读稿里的序号。
    pub script_index: u32,
    /// 实际时长（毫秒）。
    pub duration_ms: u32,
    /// 有效语音（毫秒）。
    pub voiced_ms: u32,
    /// 质量提示。
    pub hints: Vec<TakeHint>,
    /// 短于单段下限：不计入、不提交。
    pub too_short: bool,
    /// 削波但用户坚持保留。
    pub keep_clipped: bool,
    /// 自动增益（dB，四舍五入到整数）：这一段被放大了多少。
    pub gain_db: u8,
}

/// 朗读稿的一段与它的录音。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct ScriptLineDto {
    /// 原文。
    pub text: String,
    /// 已录的样本（未录为 `None`）。
    pub take: Option<TakeDto>,
}

/// 麦克风被谁占着（训练被拒时说给用户）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum MicOccupant {
    /// 语音输入。
    VoiceInput,
    /// 录音。
    Recording,
    /// 应用即将重启。
    AppRestart,
}

/// 训练页此刻要说的一句话（提示，不是错误弹窗）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrainingNotice {
    /// 麦克风未授权：给系统设置去处。
    MicPermissionDenied,
    /// 麦克风被占用：给出持有者。
    MicBusy {
        /// 持有者。
        holder: MicOccupant,
    },
    /// 本场 / 语音对话 / 系统朗读等让训练不能开始。
    Blocked,
    /// 打不开麦克风。
    MicUnavailable,
    /// 屏幕锁定或休眠，当前这段已停止。
    StoppedByLock,
    /// 提交时网络或服务端不可达：结果未知，先查询。
    SubmitUnknown,
    /// 移除失败的声线没有成功：可以稍后再试。
    RemoveFailed {
        /// 哪一条（提示写在那一行下面）。
        voice_id: String,
        /// 服务端的稳定码（如 `voice_unavailable`：创建结果还在核对）；网络问题或服务端受理了却
        /// 没动它为 `None`。
        code: Option<String>,
    },
    /// 被服务端拒绝（稳定码：名额、权益、样本……）；本批样本保留。
    SubmitRejected {
        /// 稳定码。
        code: String,
    },
}

/// 一次提交的处境（内部状态机；界面读 [`StatusCard`]）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SubmissionDto {
    /// 没有进行中的提交。
    #[default]
    Idle,
    /// 上传中。
    Submitting,
    /// 结果未知（操作 ID 在案，按它查询）。
    Unknown,
    /// 服务端已受理：这次操作的处境。
    Accepted {
        /// 状态。
        status: VoiceState,
        /// 失败码（`failed` 时）。
        failure_code: Option<String>,
    },
}

/// 训练页快照——命令返回值与 `voice_clone://training` 事件负载（低频）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type, tauri_specta::Event)]
#[tauri_specta(event_name = "voice_clone://training")]
pub struct TrainingSnapshot {
    /// 新录制的去向（时长要求、验证步骤与提交确认里的接收方都按它；暂停录制为 `None`）。
    pub provider: Option<TrainingProvider>,
    /// 朗读稿与各段录音。
    pub lines: Vec<ScriptLineDto>,
    /// 正在录的段（`None` = 不在录）。
    pub recording: Option<u32>,
    /// 正在试听的段。
    pub previewing: Option<u32>,
    /// 时长判定（暂停录制为 `None`）。
    pub progress: Option<TrainingProgress>,
    /// 这一次提交走到哪一步（没有提交过为 `None`）。
    pub status_card: Option<StatusCard>,
    /// 此刻能不能提交（= 没有 [`Self::submit_blocker`]）。
    pub can_submit: bool,
    /// 不能提交的原因（提交按钮旁照写）。
    pub submit_blocker: Option<SubmitBlocker>,
    /// 电平条上的合适区间。
    pub level_zone: LevelZone,
    /// 失败的声线：默认折叠，可以移除（不占名额，越积越多只会挡住有用的条目）。
    pub failed_voices: Vec<VoiceRow>,
    /// 提示。
    pub notice: Option<TrainingNotice>,
}

// ---------------------------------------------------------------------------------------------
// 控制器
// ---------------------------------------------------------------------------------------------

struct Take {
    script_index: usize,
    samples: Vec<f32>,
    analysis: SegmentAnalysis,
    keep_clipped: bool,
}

#[derive(Default)]
struct State {
    takes: Vec<Take>,
    recording: Option<(usize, TrainingCaptureHandle)>,
    previewing: PreviewSlot<luna_audio::PlaybackHandle>,
    submission: SubmissionDto,
    /// 收尾代次：每次收尾加一；提交的结果带着发出时的代次，回来时代次变了即作废（TDD-18 §6.1）。
    epoch: u64,
    /// 正在上传的那次提交的中止端：收尾时触发，上传随即放弃（严格本地、停用、换账户都不能再外发）。
    abort_upload: Option<tokio::sync::oneshot::Sender<()>>,
    /// 这一次提交的供应商（状态卡用）。
    card_provider: Option<String>,
    /// 这一次提交的送出时刻（Unix 秒；服务端条目的 `created_at` 优先，没有时用本机发出时刻）。
    submitted_at: Option<u32>,
    /// 自动刷新：训练页是否开着、它的代次（开关一次加一）、正在跑的刷新属于哪一代。
    watch_open: bool,
    watch_gen: u64,
    poll_running: Option<u64>,
    voices: Vec<VoiceDto>,
    /// 本人声线取到过（收尾后作废）。
    voices_loaded: bool,
    notice: Option<TrainingNotice>,
}

/// 声线名称的字数上限（按字符计；服务端超出回 400）。
pub const LABEL_MAX_CHARS: usize = 64;

/// 一次提交：样本、发出时的收尾代次与上传的中止端。
pub struct Submission {
    /// 供应商。
    pub provider: TrainingProvider,
    /// 样本。
    pub samples: Vec<VoiceSample>,
    /// 发出时的收尾代次（交回 [`TrainingController::finish_submission`]）。
    pub ticket: u64,
    /// 收尾时触发：上传随即放弃。
    pub abort: tokio::sync::oneshot::Receiver<()>,
}

/// 试听槽：每次开始换一个序号，自然结束只认自己的序号——同一段连点两次试听时，上一次结束的
/// 回报不能把这一次停掉。
struct PreviewSlot<H> {
    serial: u64,
    current: Option<(u64, usize, H)>,
}

impl<H> Default for PreviewSlot<H> {
    fn default() -> Self {
        Self {
            serial: 0,
            current: None,
        }
    }
}

impl<H> PreviewSlot<H> {
    /// 开始一次试听；返回它的序号与被替换的上一次句柄（交给调用方在锁外放下）。
    fn start(&mut self, index: usize, handle: H) -> (u64, Option<H>) {
        self.serial += 1;
        let previous = self.current.replace((self.serial, index, handle));
        (self.serial, previous.map(|(_, _, h)| h))
    }

    /// 某一次试听结束：序号对得上才清。
    fn end(&mut self, serial: u64) -> Option<H> {
        if self.current.as_ref().is_some_and(|(s, _, _)| *s == serial) {
            self.current.take().map(|(_, _, h)| h)
        } else {
            None
        }
    }

    fn clear(&mut self) -> Option<H> {
        self.current.take().map(|(_, _, h)| h)
    }

    fn index(&self) -> Option<usize> {
        self.current.as_ref().map(|(_, i, _)| *i)
    }
}

/// 训练模式的唯一所有者（Tauri 托管）。
pub struct TrainingController {
    state: Mutex<State>,
    mic: Arc<Mutex<crate::arbiter::MicArbiter>>,
}

/// 收到这些稳定码即撤权（TDD-18 §6.1）。
const REVOKING_CODES: [&str; 3] = [
    "capability_not_allowed",
    "account_frozen",
    "account_erasing",
];

impl TrainingController {
    /// 构造。
    #[must_use]
    pub fn new(mic: Arc<Mutex<crate::arbiter::MicArbiter>>) -> Self {
        Self {
            state: Mutex::new(State::default()),
            mic,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 快照。`provider` 是权益里的录制去向（调用方读出）。
    #[must_use]
    pub fn snapshot(&self, provider: Option<TrainingProvider>) -> TrainingSnapshot {
        let state = self.lock();
        let requirements = provider.map(TrainingProvider::requirements);
        let lines = TRAINING_SCRIPT
            .iter()
            .enumerate()
            .map(|(index, text)| ScriptLineDto {
                text: (*text).to_owned(),
                take: state
                    .takes
                    .iter()
                    .find(|t| t.script_index == index)
                    .map(|t| take_dto(t, requirements)),
            })
            .collect();
        let progress = provider.map(|p| assess(p, &submittable_lengths(&state.takes)));
        let blocker = submit_blocker(
            &state.submission,
            state.recording.is_some(),
            progress.as_ref(),
        );
        let (low, high) = level_zone();
        let status_card = status_card(&state);
        // 只列没做成的（可用与在途的声音由空间快照给）；已撤销的不列（服务端列表仍带它，见
        // `without_revoked`）；轮询判定照旧看完整列表。
        let failed_voices: Vec<VoiceRow> = state
            .voices
            .iter()
            .filter(|voice| voice.state != VoiceState::Revoked)
            .map(VoiceRow::of)
            .filter(|row| matches!(row.progress, VoiceProgress::Failed { .. }))
            .collect();
        TrainingSnapshot {
            provider,
            lines,
            recording: state.recording.as_ref().map(|(i, _)| index_u32(*i)),
            previewing: state.previewing.index().map(index_u32),
            can_submit: blocker.is_none(),
            submit_blocker: blocker,
            level_zone: LevelZone { low, high },
            progress,
            status_card,
            failed_voices,
            notice: state.notice.clone(),
        }
    }

    /// 是否有未提交的段（离页前确认）。
    #[must_use]
    pub fn has_unsubmitted(&self) -> bool {
        !self.lock().takes.is_empty()
    }

    /// 记一条提示。
    pub fn set_notice(&self, notice: Option<TrainingNotice>) {
        self.lock().notice = notice;
    }

    /// 开始录一段：调用方已通过准入、权限与麦克风仲裁检查。返回是否开始了。
    #[must_use]
    pub fn start_recording(
        &self,
        script_index: usize,
        device: Option<&str>,
        on_level: impl FnMut(Vec<u8>) + Send + 'static,
    ) -> bool {
        if script_index >= TRAINING_SCRIPT.len() {
            return false;
        }
        let mut state = self.lock();
        if state.recording.is_some() || state.submission == SubmissionDto::Submitting {
            return false;
        }
        // 电平条的实时增益从上一段落定的增益起步：同一台设备、同一距离，开录就在位。
        let initial_gain = state.takes.last().map_or(0.0, |t| t.analysis.gain_db);
        let Ok(handle) = start_training_capture(device, initial_gain, on_level) else {
            return false;
        };
        state.recording = Some((script_index, handle));
        state.notice = None;
        true
    }

    /// 停止录这一段并分析。`keep` = 保留（正常停止）；`false` = 丢弃半截（锁屏、收尾）。
    pub fn stop_recording(&self, keep: bool) -> bool {
        let Some((index, handle)) = self.lock().recording.take() else {
            return false;
        };
        let mut samples = handle.stop();
        self.release_mic();
        if keep && !samples.is_empty() {
            // 质量判据按原始电平判（增益救不了信噪比与削波），判完整段乘上同一个自动增益：
            // 试听、提交的都是增益后的样本。
            let analysis = analyze_segment(&samples);
            apply_gain(&mut samples, analysis.gain_db);
            // 校准远距门限用（PRD-22-015 待真机校准）：只有数字，只在调试构建里打。
            #[cfg(debug_assertions)]
            eprintln!(
                "[语音克隆] 训练段 {}：{}",
                index + 1,
                analysis.calibration_line()
            );
            let mut state = self.lock();
            state.takes.retain(|t| t.script_index != index);
            state.takes.push(Take {
                script_index: index,
                samples,
                analysis,
                keep_clipped: false,
            });
        }
        true
    }

    fn release_mic(&self) {
        if let Ok(mut mic) = self.mic.lock() {
            mic.release(crate::arbiter::MicHolder::VoiceCloneTraining);
        }
    }

    /// 丢弃一段。
    pub fn discard(&self, script_index: usize) {
        self.lock().takes.retain(|t| t.script_index != script_index);
    }

    /// 削波段坚持保留 / 改回建议重录。
    pub fn keep_clipped(&self, script_index: usize, keep: bool) {
        if let Some(take) = self
            .lock()
            .takes
            .iter_mut()
            .find(|t| t.script_index == script_index)
        {
            take.keep_clipped = keep;
        }
    }

    /// 试听一段：取出这段的样本（44.1 kHz），由调用方交给播放层；`handle` 记在这里以便停止。
    #[must_use]
    pub fn take_samples(&self, script_index: usize) -> Option<Vec<f32>> {
        self.lock()
            .takes
            .iter()
            .find(|t| t.script_index == script_index)
            .map(|t| t.samples.clone())
    }

    /// 记下正在试听的播放句柄（替换并停掉上一次试听），返回这一次试听的序号。
    pub fn start_preview(&self, script_index: usize, handle: luna_audio::PlaybackHandle) -> u64 {
        let (serial, previous) = self.lock().previewing.start(script_index, handle);
        drop(previous);
        serial
    }

    /// 停止试听。
    pub fn stop_preview(&self) {
        let previous = self.lock().previewing.clear();
        drop(previous);
    }

    /// 某一次试听自然结束：只清掉同一次的句柄（之后又开始的试听——哪怕是同一段——不动）。
    pub fn end_preview(&self, serial: u64) {
        let previous = self.lock().previewing.end(serial);
        drop(previous);
    }

    /// 清空本批样本并停掉录音与试听（成功、确认离页、退出、收尾）。
    pub fn clear(&self) {
        self.stop_recording(false);
        let mut state = self.lock();
        state.takes.clear();
        let previous = state.previewing.clear();
        drop(previous);
        if state.submission != SubmissionDto::Submitting {
            state.submission = SubmissionDto::Idle;
        }
    }

    /// 收尾钩子：撤权只停录音与试听、保留样本（TDD-18 §6.6「因权益被拒保留本批样本」）；其余原因
    /// 一律清空（重新启用从空闲开始）。
    pub fn on_teardown(&self, reason: super::TeardownReason) {
        self.stop_recording(false);
        {
            let mut state = self.lock();
            let previous = state.previewing.clear();
            drop(previous);
            // 在途的提交作废并中止上传：之后回来的结果不得恢复旧处境。
            state.epoch += 1;
            // 自动刷新随之停下（页面重新打开时再开）。
            state.watch_open = false;
            state.watch_gen += 1;
            if let Some(abort) = state.abort_upload.take() {
                let _ = abort.send(());
            }
            if state.submission == SubmissionDto::Submitting {
                state.submission = SubmissionDto::Idle;
            }
        }
        if reason != super::TeardownReason::EntitlementRevoked {
            let mut state = self.lock();
            state.takes.clear();
            state.submission = SubmissionDto::Idle;
            state.voices.clear();
            state.voices_loaded = false;
            state.notice = None;
        }
    }

    /// 锁屏或休眠：停当前段（半截丢弃），已录的段保留。
    pub fn on_screen_locked(&self) -> bool {
        let stopped = self.stop_recording(false);
        if stopped {
            self.lock().notice = Some(TrainingNotice::StoppedByLock);
        }
        stopped
    }

    /// 构造提交：用户在确认框里看到的接收方与可提交的段（不计入的短段不提交；除 ElevenLabs 外都拼成
    /// 单段）。上一次结果未知时不构造：只能先按操作 ID 查询，确认失败才可重试（TDD-18 §6.6）。
    #[must_use]
    pub fn build_submission(&self, provider: TrainingProvider) -> Option<Submission> {
        let mut state = self.lock();
        let progress = assess(provider, &submittable_lengths(&state.takes));
        if submit_blocker(
            &state.submission,
            state.recording.is_some(),
            Some(&progress),
        )
        .is_some()
        {
            return None;
        }
        let requirements = provider.requirements();
        let mut ordered: Vec<&Take> = state
            .takes
            .iter()
            .filter(|t| counted(t, requirements))
            .collect();
        ordered.sort_by_key(|t| t.script_index);
        let pcm: Vec<Vec<i16>> = ordered.iter().map(|t| to_s16(&t.samples)).collect();
        let pieces = if provider.single_sample() {
            vec![concat_segments(&pcm)]
        } else {
            pcm
        };
        let samples = pieces
            .iter()
            .filter_map(|p| wav_bytes(p).ok())
            .map(|wav| VoiceSample { wav })
            .collect();
        state.submission = SubmissionDto::Submitting;
        state.card_provider = Some(provider.as_str().to_owned());
        state.submitted_at = now_secs();
        state.notice = None;
        let (abort_tx, abort) = tokio::sync::oneshot::channel();
        state.abort_upload = Some(abort_tx);
        Some(Submission {
            provider,
            samples,
            ticket: state.epoch,
            abort,
        })
    }

    /// 此刻的收尾代次（查询这类不经 [`Self::build_submission`] 的落账用）。
    #[must_use]
    pub fn ticket(&self) -> u64 {
        self.lock().epoch
    }

    /// 服务端不认这个操作 ID（没建成）：结果未知解除，允许重新提交。
    pub fn operation_not_found(&self, ticket: u64) {
        let mut state = self.lock();
        if state.epoch == ticket && state.submission == SubmissionDto::Unknown {
            state.submission = SubmissionDto::Idle;
            state.notice = None;
        }
    }

    /// 提交结果落账。`ticket` 是发出时的代次：期间收过尾（停用、严格本地、换账户、撤权）即作废，
    /// 不恢复旧处境。返回是否撤权（调用方据此收尾并重取权益）。
    pub fn finish_submission(&self, ticket: u64, result: SubmitOutcome) -> bool {
        let mut state = self.lock();
        if state.epoch != ticket {
            return false;
        }
        state.abort_upload = None;
        match result {
            SubmitOutcome::Accepted(op) => {
                let terminal_failure = op.state == VoiceState::Failed;
                state.card_provider = Some(op.provider.clone());
                state.submitted_at = op.created_at_secs().or(state.submitted_at);
                state.submission = SubmissionDto::Accepted {
                    status: op.state,
                    failure_code: op.failure_code,
                };
                // 成功即清空样本并释放麦克风；确认失败才允许重试（样本仍在）。
                if !terminal_failure {
                    state.takes.clear();
                }
                false
            }
            SubmitOutcome::Unknown => {
                state.submission = SubmissionDto::Unknown;
                state.notice = Some(TrainingNotice::SubmitUnknown);
                false
            }
            SubmitOutcome::Rejected(code) => {
                state.submission = SubmissionDto::Idle;
                let revoked = REVOKING_CODES.contains(&code.as_str());
                state.notice = Some(TrainingNotice::SubmitRejected { code });
                revoked
            }
        }
    }

    /// 查询结果落账（`None` = 仍查不到：保持结果未知）。
    pub fn apply_operation(&self, op: Option<VoiceDto>) {
        let mut state = self.lock();
        let Some(op) = op else {
            state.submission = SubmissionDto::Unknown;
            return;
        };
        let terminal_failure = op.state == VoiceState::Failed;
        state.card_provider = Some(op.provider.clone());
        state.submitted_at = op.created_at_secs().or(state.submitted_at);
        if op.state != VoiceState::CreateUnknown && !terminal_failure {
            state.takes.clear();
        }
        state.submission = if op.state == VoiceState::CreateUnknown {
            SubmissionDto::Unknown
        } else {
            SubmissionDto::Accepted {
                status: op.state,
                failure_code: op.failure_code,
            }
        };
        state.notice = None;
    }

    /// 记下本人声线列表。
    pub fn set_voices(&self, voices: Vec<VoiceDto>) {
        let mut state = self.lock();
        state.voices = voices;
        state.voices_loaded = true;
    }

    /// 上一次取到的本人声线（没取过或收尾后为 `None`）。
    #[must_use]
    pub fn known_voices(&self) -> Option<Vec<VoiceDto>> {
        let state = self.lock();
        state.voices_loaded.then(|| state.voices.clone())
    }

    /// 这条声线此刻是不是失败的（训练页只许移除失败的；其余去账户页删除）。
    #[must_use]
    pub fn is_failed_voice(&self, voice_id: &str) -> bool {
        self.lock()
            .voices
            .iter()
            .any(|v| v.id == voice_id && v.state == VoiceState::Failed)
    }

    /// 训练页开了 / 关了。开着且有待定状态时自动刷新；关了即停。返回要开始的刷新代次（见
    /// [`Self::begin_poll`]）。
    pub fn set_watching(&self, open: bool) -> Option<u64> {
        {
            let mut state = self.lock();
            state.watch_open = open;
            state.watch_gen += 1;
        }
        self.begin_poll()
    }

    /// 需要时开始一轮自动刷新：页开着、有待定状态、这一代还没有在跑。返回这一轮的代次。
    pub fn begin_poll(&self) -> Option<u64> {
        let mut state = self.lock();
        let gen = state.watch_gen;
        if state.watch_open && needs_poll(&state) && state.poll_running != Some(gen) {
            state.poll_running = Some(gen);
            Some(gen)
        } else {
            None
        }
    }

    /// 刷新循环每一轮醒来先问：还要不要接着刷。不要时同时把这一代记为已停。
    pub fn poll_continues(&self, gen: u64) -> bool {
        let mut state = self.lock();
        let go = state.watch_open && state.watch_gen == gen && needs_poll(&state);
        if !go && state.poll_running == Some(gen) {
            state.poll_running = None;
        }
        go
    }

    /// 刷新循环因外部原因退出（此刻不可用）：这一代记为已停。
    pub fn end_poll(&self, gen: u64) {
        let mut state = self.lock();
        if state.poll_running == Some(gen) {
            state.poll_running = None;
        }
    }
}

/// 有没有还会变的状态：列表里有待定的声线，或这一次提交还在路上 / 结果未知 / 供应商在处理。
fn needs_poll(state: &State) -> bool {
    let submission_pending = match &state.submission {
        SubmissionDto::Unknown => true,
        SubmissionDto::Accepted { status, .. } => is_pending(*status),
        SubmissionDto::Idle | SubmissionDto::Submitting => false,
    };
    submission_pending || state.voices.iter().any(|v| is_pending(v.state))
}

fn status_card(state: &State) -> Option<StatusCard> {
    let progress = match &state.submission {
        SubmissionDto::Idle => return None,
        SubmissionDto::Submitting => VoiceProgress::Submitting,
        SubmissionDto::Unknown => progress_of(VoiceState::CreateUnknown, None, state.submitted_at),
        SubmissionDto::Accepted {
            status,
            failure_code,
        } => progress_of(*status, failure_code.as_deref(), state.submitted_at),
    };
    Some(StatusCard {
        provider: state.card_provider.clone()?,
        progress,
        samples_kept: !state.takes.is_empty(),
    })
}

/// 一次上传的结果分类。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SubmitOutcome {
    /// 服务端受理。
    Accepted(VoiceDto),
    /// 超时 / 网络：结果未知，先查询。
    Unknown,
    /// 拒绝（稳定码）。
    Rejected(String),
}

/// 云端错误 → 提交结果。只有明确的业务拒绝算「拒绝」；网络与服务端 5xx 都是「结果未知」。
#[must_use]
pub fn classify_submit_error(error: &luna_cloud::CloudError) -> SubmitOutcome {
    match error {
        luna_cloud::CloudError::Server { status, error_code } if (400..500).contains(status) => {
            SubmitOutcome::Rejected(error_code.clone())
        }
        luna_cloud::CloudError::AccountFrozen => SubmitOutcome::Rejected("account_frozen".into()),
        // 注销进行中的冻结（TDD-18 §4.4，由 `luna_cloud::erasure` 投影而来）：同样撤权收尾，
        // 提示换成正在注销。
        luna_cloud::CloudError::AccountErasing => SubmitOutcome::Rejected("account_erasing".into()),
        _ => SubmitOutcome::Unknown,
    }
}

fn index_u32(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

fn take_dto(take: &Take, requirements: Option<Requirements>) -> TakeDto {
    TakeDto {
        script_index: index_u32(take.script_index),
        duration_ms: u32::try_from(take.analysis.duration_ms).unwrap_or(u32::MAX),
        voiced_ms: u32::try_from(take.analysis.voiced_ms).unwrap_or(u32::MAX),
        hints: take
            .analysis
            .hints
            .iter()
            .copied()
            .map(TakeHint::from)
            .collect(),
        too_short: requirements.is_some_and(|r| too_short(r, take.analysis.duration_ms)),
        keep_clipped: take.keep_clipped,
        gain_db: take.analysis.gain_db.round().clamp(0.0, f32::from(u8::MAX)) as u8,
    }
}

/// 一段是否计入、提交：够单段下限且收到了声音（没收到声音的段是一整段零，提交了只会让供应商
/// 拒收或训出静音）。
fn counted(take: &Take, requirements: Requirements) -> bool {
    !too_short(requirements, take.analysis.duration_ms) && !take.analysis.no_signal()
}

/// 移除请求回来的声线条目说明它真的在移除（置删除中或已撤销），不是原样仍是失败的。服务端对
/// 不能删的状态也回 202 并原样返回，只看「请求成功」会把没移除当成移除了。
#[must_use]
pub fn removal_took_effect(voice: &VoiceDto) -> bool {
    voice.state != VoiceState::Failed
}

/// 参与计时的段（短于下限的由 [`assess`] 再筛；没收到声音的这里就去掉）。
fn submittable_lengths(takes: &[Take]) -> Vec<SegmentLengths> {
    takes
        .iter()
        .filter(|t| !t.analysis.no_signal())
        .map(|t| SegmentLengths {
            duration_ms: t.analysis.duration_ms,
            voiced_ms: t.analysis.voiced_ms,
            longest_run_ms: t.analysis.longest_run_ms,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn controller() -> TrainingController {
        TrainingController::new(Arc::new(Mutex::new(crate::arbiter::MicArbiter::new())))
    }

    fn take(index: usize, duration_ms: u64, voiced_ms: u64) -> Take {
        Take {
            script_index: index,
            samples: vec![0.1; 441],
            analysis: SegmentAnalysis {
                duration_ms,
                voiced_ms,
                longest_run_ms: voiced_ms,
                hints: Vec::new(),
                levels: luna_audio::training::SegmentLevels {
                    floor_p10: None,
                    speech_median: None,
                    speech_level: None,
                    peak: luna_audio::DBFS_FLOOR,
                },
                gain_db: 0.0,
            },
            keep_clipped: false,
        }
    }

    /// 按（时长，有效语音）判定；连续语音当作与有效语音一样长（只看时长的用例不关心连续）。
    fn judge(provider: TrainingProvider, segments: &[(u64, u64)]) -> TrainingProgress {
        let lengths: Vec<SegmentLengths> = segments
            .iter()
            .map(|&(duration_ms, voiced_ms)| SegmentLengths {
                duration_ms,
                voiced_ms,
                longest_run_ms: voiced_ms,
            })
            .collect();
        assess(provider, &lengths)
    }

    #[test]
    fn every_provider_round_trips_its_wire_name() {
        for (provider, wire) in [
            (TrainingProvider::Elevenlabs, "elevenlabs"),
            (TrainingProvider::Cartesia, "cartesia"),
            (TrainingProvider::Deepinfra, "deepinfra"),
            (TrainingProvider::Bailian, "bailian"),
        ] {
            assert_eq!(provider.as_str(), wire);
            assert_eq!(TrainingProvider::parse(wire), Some(provider));
            assert_eq!(
                serde_json::to_string(&provider).unwrap(),
                format!("\"{wire}\"")
            );
            assert_eq!(provider.single_sample(), wire != "elevenlabs");
        }
        assert_eq!(TrainingProvider::parse("someone_else"), None);
    }

    #[test]
    fn deepinfra_and_bailian_take_10_seconds_up_to_their_caps() {
        // DeepInfra：10 秒起、30 秒封顶、没有单段下限与连续要求。
        assert!(judge(TrainingProvider::Deepinfra, &[(3_000, 2_600); 4]).ready);
        assert!(!judge(TrainingProvider::Deepinfra, &[(9_000, 8_000)]).ready);
        assert!(judge(TrainingProvider::Deepinfra, &[(15_500, 15_000); 2]).over_limit);
        // 百炼：10 秒起、20 秒封顶。
        assert!(judge(TrainingProvider::Bailian, &[(6_000, 5_500); 2]).ready);
        let over = judge(TrainingProvider::Bailian, &[(7_000, 6_500); 3]);
        assert!(over.over_limit && !over.ready, "21 秒超过 20 秒上限");
    }

    #[test]
    fn bailian_needs_one_take_with_5_seconds_of_continuous_speech() {
        let lengths = |runs: &[u64]| -> Vec<SegmentLengths> {
            runs.iter()
                .map(|&longest_run_ms| SegmentLengths {
                    duration_ms: 6_500,
                    voiced_ms: 6_000,
                    longest_run_ms,
                })
                .collect()
        };
        let idle = SubmissionDto::Idle;
        // 有效语音 12 秒够了，但每段都在停顿处断开，最长连续不到 5 秒。
        let choppy = assess(TrainingProvider::Bailian, &lengths(&[4_900, 3_000]));
        assert_eq!(choppy.longest_run_ms, 4_900);
        assert!(!choppy.ready);
        assert_eq!(
            submit_blocker(&idle, false, Some(&choppy)),
            Some(SubmitBlocker::NeedContinuousSpeech { seconds: 5 })
        );
        // 只要有一段够 5 秒就行，不要求每段都够。
        let fluent = assess(TrainingProvider::Bailian, &lengths(&[5_000, 3_000]));
        assert!(fluent.ready);
        assert_eq!(submit_blocker(&idle, false, Some(&fluent)), None);
        // 别家不看连续。
        assert!(assess(TrainingProvider::Cartesia, &lengths(&[1_000, 1_000])).ready);
        // 总量还不够时先说差多少有效语音。
        let thin = assess(TrainingProvider::Bailian, &lengths(&[4_000]));
        assert_eq!(
            submit_blocker(&idle, false, Some(&thin)),
            Some(SubmitBlocker::NeedMoreSpeech { missing_seconds: 4 })
        );
        // 不计入的段（没收到声音）不算连续。
        let c = controller();
        {
            let mut state = c.lock();
            let mut silent = take(1, 6_000, 6_000);
            silent.analysis.hints = vec![QualityHint::NoSignal];
            let mut choppy = take(0, 12_000, 11_000);
            choppy.analysis.longest_run_ms = 4_000;
            state.takes = vec![choppy, silent];
        }
        assert_eq!(
            c.snapshot(Some(TrainingProvider::Bailian)).submit_blocker,
            Some(SubmitBlocker::NeedContinuousSpeech { seconds: 5 })
        );
        assert!(c.build_submission(TrainingProvider::Bailian).is_none());
        c.lock().takes[0].analysis.longest_run_ms = 5_200;
        let submission = c
            .build_submission(TrainingProvider::Bailian)
            .expect("可提交");
        assert_eq!(submission.samples.len(), 1, "百炼拼成一段");
        assert_eq!(
            submission.samples[0].wav.len(),
            44 + 441 * 2,
            "没收到声音的段不拼进去"
        );
    }

    #[test]
    fn a_removal_that_left_the_voice_failed_did_not_take_effect() {
        let entry = |state| voice("v1", state, Some("provider_rejected"), None);
        assert!(
            !removal_took_effect(&entry(VoiceState::Failed)),
            "原样返回 = 没移除"
        );
        assert!(removal_took_effect(&entry(VoiceState::Deleting)));
        assert!(removal_took_effect(&entry(VoiceState::Revoked)));
    }

    #[test]
    fn requirements_follow_the_provider_limits() {
        // ElevenLabs：60 秒有效语音起、180 秒总时长封顶、短于 5 秒的段不计入。
        let short = judge(TrainingProvider::Elevenlabs, &[(4_900, 4_800); 20]);
        assert_eq!(short.voiced_ms, 0, "短段不计入");
        assert!(!short.ready);
        let enough = judge(TrainingProvider::Elevenlabs, &[(12_000, 10_000); 6]);
        assert_eq!(enough.voiced_ms, 60_000);
        assert!(enough.ready);
        let too_long = judge(TrainingProvider::Elevenlabs, &[(16_000, 15_000); 12]);
        assert!(too_long.over_limit && !too_long.ready, "超上限提示删减");
        // Cartesia：10 秒起、60 秒封顶、没有单段下限。
        let cartesia = judge(TrainingProvider::Cartesia, &[(3_000, 2_600); 4]);
        assert_eq!(cartesia.voiced_ms, 10_400);
        assert!(cartesia.ready);
        assert!(judge(TrainingProvider::Cartesia, &[(31_000, 30_000); 2]).over_limit);
        // 空白不算有效语音：时长够了、有效语音不够仍不可提交。
        assert!(!judge(TrainingProvider::Cartesia, &[(20_000, 5_000)]).ready);
    }

    #[test]
    fn cartesia_gets_one_concatenated_sample_and_elevenlabs_one_per_counted_take() {
        let c = controller();
        {
            let mut state = c.lock();
            state.takes = vec![take(1, 12_000, 11_000), take(0, 12_000, 11_000)];
        }
        let submission = c
            .build_submission(TrainingProvider::Cartesia)
            .expect("可提交");
        assert_eq!(submission.provider, TrainingProvider::Cartesia);
        assert_eq!(submission.samples.len(), 1, "Cartesia 只收单段");
        // 44 字节 WAV 头 + 两段各 441 个 s16 样本。
        assert_eq!(submission.samples[0].wav.len(), 44 + 882 * 2, "两段拼接");
        assert_eq!(c.lock().submission.clone(), SubmissionDto::Submitting);
        assert!(
            c.build_submission(TrainingProvider::Cartesia).is_none(),
            "提交中不能再提交"
        );

        let c = controller();
        {
            let mut state = c.lock();
            state.takes = (0..6)
                .map(|i| take(i, 12_000, 10_000))
                .chain(std::iter::once(take(6, 3_000, 3_000)))
                .collect();
        }
        let submission = c
            .build_submission(TrainingProvider::Elevenlabs)
            .expect("可提交");
        assert_eq!(submission.samples.len(), 6, "短于 5 秒的段不提交");
    }

    #[test]
    fn a_take_without_signal_is_flagged_and_neither_counted_nor_submitted() {
        let c = controller();
        let mut silent = take(6, 15_000, 0);
        silent.analysis.hints = vec![QualityHint::NoSignal];
        {
            let mut state = c.lock();
            state.takes = (0..6).map(|i| take(i, 12_000, 10_000)).collect();
            state.takes.push(silent);
        }
        let snapshot = c.snapshot(Some(TrainingProvider::Elevenlabs));
        assert_eq!(
            snapshot.progress.as_ref().map(|p| p.total_ms),
            Some(72_000),
            "没收到声音的段不计入总时长"
        );
        let hints = snapshot.lines[6].take.as_ref().map(|t| t.hints.clone());
        assert_eq!(hints, Some(vec![TakeHint::NoSignal]));
        let submission = c
            .build_submission(TrainingProvider::Elevenlabs)
            .expect("可提交");
        assert_eq!(submission.samples.len(), 6, "没收到声音的段不提交");
    }

    #[test]
    fn every_blocker_is_named_and_the_order_puts_what_is_happening_first() {
        let cartesia = |segments: &[(u64, u64)]| judge(TrainingProvider::Cartesia, segments);
        let enough = cartesia(&[(12_000, 11_000)]);
        let short = cartesia(&[(9_000, 8_200)]);
        let over = cartesia(&[(40_000, 30_000), (21_500, 18_000)]);
        let idle = SubmissionDto::Idle;
        assert_eq!(submit_blocker(&idle, false, Some(&enough)), None);
        assert_eq!(
            submit_blocker(&idle, false, Some(&short)),
            Some(SubmitBlocker::NeedMoreSpeech { missing_seconds: 2 }),
            "差 1.8 秒说差 2 秒"
        );
        assert_eq!(
            submit_blocker(&idle, false, Some(&cartesia(&[(10_000, 9_999)]))),
            Some(SubmitBlocker::NeedMoreSpeech { missing_seconds: 1 }),
            "差 1 毫秒也不说差 0 秒"
        );
        assert_eq!(
            submit_blocker(&idle, false, Some(&over)),
            Some(SubmitBlocker::OverLimit { excess_seconds: 2 })
        );
        assert_eq!(
            submit_blocker(&idle, false, Some(&cartesia(&[(61_000, 5_000)]))),
            Some(SubmitBlocker::OverLimit { excess_seconds: 1 }),
            "既超上限又不够：先丢段"
        );
        assert_eq!(
            submit_blocker(&idle, false, None),
            Some(SubmitBlocker::TrainingClosed)
        );
        assert_eq!(
            submit_blocker(&idle, true, Some(&enough)),
            Some(SubmitBlocker::Recording)
        );
        assert_eq!(
            submit_blocker(&SubmissionDto::Submitting, true, Some(&short)),
            Some(SubmitBlocker::Submitting)
        );
        assert_eq!(
            submit_blocker(&SubmissionDto::Unknown, true, Some(&enough)),
            Some(SubmitBlocker::Unknown)
        );
        let accepted = SubmissionDto::Accepted {
            status: VoiceState::Ready,
            failure_code: None,
        };
        assert_eq!(
            submit_blocker(&accepted, false, Some(&enough)),
            None,
            "上一次已受理不挡下一次"
        );
    }

    /// 快照里的原因与 `can_submit` 一致，`build_submission` 也按同一判定放行。
    #[test]
    fn the_snapshot_blocker_agrees_with_can_submit_and_the_submission_gate() {
        let c = controller();
        let check = |c: &TrainingController,
                     provider: Option<TrainingProvider>,
                     expected: Option<SubmitBlocker>| {
            let snapshot = c.snapshot(provider);
            assert_eq!(snapshot.submit_blocker, expected);
            assert_eq!(snapshot.can_submit, snapshot.submit_blocker.is_none());
        };
        check(&c, None, Some(SubmitBlocker::TrainingClosed));
        c.lock().takes = vec![take(0, 14_000, 11_000), take(1, 14_000, 10_000)];
        check(
            &c,
            Some(TrainingProvider::Elevenlabs),
            Some(SubmitBlocker::NeedMoreSpeech {
                missing_seconds: 39,
            }),
        );
        assert!(c.build_submission(TrainingProvider::Elevenlabs).is_none());
        check(&c, Some(TrainingProvider::Cartesia), None);
        c.lock().submission = SubmissionDto::Unknown;
        check(
            &c,
            Some(TrainingProvider::Cartesia),
            Some(SubmitBlocker::Unknown),
        );
        assert!(c.build_submission(TrainingProvider::Cartesia).is_none());
        c.lock().submission = SubmissionDto::Idle;
        assert!(c.build_submission(TrainingProvider::Cartesia).is_some());
        check(
            &c,
            Some(TrainingProvider::Cartesia),
            Some(SubmitBlocker::Submitting),
        );
        let zone = c.snapshot(Some(TrainingProvider::Cartesia)).level_zone;
        assert_eq!((zone.low, zone.high), level_zone(), "区间与判据同源");
    }

    #[test]
    fn each_take_reports_how_much_it_was_raised() {
        let c = controller();
        let mut quiet = take(0, 6_000, 5_000);
        quiet.analysis.gain_db = 17.6;
        let mut loud = take(1, 6_000, 5_000);
        loud.analysis.gain_db = 0.0;
        c.lock().takes = vec![quiet, loud];
        let lines = c.snapshot(None).lines;
        let gains: Vec<Option<u8>> = lines
            .iter()
            .take(2)
            .map(|line| line.take.as_ref().map(|t| t.gain_db))
            .collect();
        assert_eq!(gains, vec![Some(18), Some(0)]);
    }

    fn voice(
        id: &str,
        state: VoiceState,
        code: Option<&str>,
        created_at: Option<&str>,
    ) -> VoiceDto {
        VoiceDto {
            id: id.into(),
            provider: "cartesia".into(),
            label: "John".into(),
            state,
            failure_code: code.map(Into::into),
            replaces: None,
            supports_speed: true,
            needs_rerecord: false,
            created_at: created_at.map(Into::into),
        }
    }

    #[test]
    fn failure_codes_map_to_reasons_and_unknown_codes_fall_back() {
        assert_eq!(
            failure_reason(Some("sample_rejected")),
            FailureReason::Sample
        );
        assert_eq!(
            failure_reason(Some("verification_failed")),
            FailureReason::Verification
        );
        assert_eq!(
            failure_reason(Some("clone_not_permitted")),
            FailureReason::NotPermitted
        );
        assert_eq!(
            failure_reason(Some("provider_voice_limit")),
            FailureReason::ProviderVoiceLimit
        );
        assert_eq!(
            failure_reason(Some("provider_busy")),
            FailureReason::ProviderBusy
        );
        for code in ["request_rejected", "provider_unauthorized"] {
            assert_eq!(
                failure_reason(Some(code)),
                FailureReason::Operator { code: code.into() },
                "归运营处理，带码给支持"
            );
        }
        assert_eq!(
            failure_reason(Some("provider_rejected")),
            FailureReason::Generic { code: None }
        );
        assert_eq!(
            failure_reason(Some("plan_limit_reached")),
            FailureReason::Generic {
                code: Some("plan_limit_reached".into())
            },
            "不认识的码按 provider_rejected 兜底，带上原码"
        );
        assert_eq!(failure_reason(None), FailureReason::Generic { code: None });
    }

    #[test]
    fn every_voice_state_has_a_progress_and_unknown_carries_its_times() {
        let at = Some(1_796_040_000);
        assert_eq!(
            progress_of(VoiceState::Creating, None, at),
            VoiceProgress::Processing
        );
        assert_eq!(
            progress_of(VoiceState::Processing, None, at),
            VoiceProgress::Processing
        );
        assert_eq!(
            progress_of(VoiceState::Ready, None, at),
            VoiceProgress::Ready
        );
        assert_eq!(
            progress_of(VoiceState::PendingVerification, None, at),
            VoiceProgress::PendingVerification
        );
        assert_eq!(
            progress_of(VoiceState::Failed, Some("sample_rejected"), at),
            VoiceProgress::Failed {
                reason: FailureReason::Sample
            }
        );
        assert_eq!(
            progress_of(VoiceState::CreateUnknown, None, at),
            VoiceProgress::Unknown {
                submitted_at: at,
                settle_after: Some(1_796_040_000 + 600),
                manual_after: Some(1_796_040_000 + 86_400),
            }
        );
        assert_eq!(
            progress_of(VoiceState::CreateUnknown, None, None),
            VoiceProgress::Unknown {
                submitted_at: None,
                settle_after: None,
                manual_after: None
            },
            "不知道何时送出就不写时刻"
        );
        assert_eq!(
            progress_of(VoiceState::Deleting, None, at),
            VoiceProgress::Deleting
        );
        assert_eq!(
            progress_of(VoiceState::DeleteUnknown, None, at),
            VoiceProgress::Deleting
        );
        assert_eq!(
            progress_of(VoiceState::Disabled, None, at),
            VoiceProgress::Disabled
        );
        assert_eq!(
            progress_of(VoiceState::Revoked, None, at),
            VoiceProgress::Revoked
        );
    }

    #[test]
    fn the_status_card_follows_the_submission_from_upload_to_outcome() {
        let c = controller();
        assert_eq!(c.snapshot(None).status_card, None, "没有提交过：没有卡");
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        let submission = c
            .build_submission(TrainingProvider::Cartesia)
            .expect("可提交");
        let card = c
            .snapshot(Some(TrainingProvider::Cartesia))
            .status_card
            .expect("提交中有卡");
        assert_eq!(card.provider, "cartesia");
        assert_eq!(card.progress, VoiceProgress::Submitting);

        // 上传结果未知：用本机发出时刻写时间。
        c.finish_submission(submission.ticket, SubmitOutcome::Unknown);
        let VoiceProgress::Unknown {
            submitted_at,
            settle_after,
            manual_after,
        } = c
            .snapshot(Some(TrainingProvider::Cartesia))
            .status_card
            .unwrap()
            .progress
        else {
            panic!("结果未知")
        };
        let sent = submitted_at.expect("本机记下了发出时刻");
        assert_eq!(settle_after, Some(sent + UNKNOWN_SETTLE_SECS));
        assert_eq!(manual_after, Some(sent + UNKNOWN_MANUAL_SECS));

        // 查询回来：服务端条目的创建时刻优先。
        c.apply_operation(Some(voice(
            "v1",
            VoiceState::CreateUnknown,
            None,
            Some("2026-11-30T12:00:00Z"),
        )));
        assert!(matches!(
            c.snapshot(Some(TrainingProvider::Cartesia))
                .status_card
                .unwrap()
                .progress,
            VoiceProgress::Unknown {
                submitted_at: Some(1_796_040_000),
                ..
            }
        ));

        for (state, expected) in [
            (VoiceState::Processing, VoiceProgress::Processing),
            (
                VoiceState::PendingVerification,
                VoiceProgress::PendingVerification,
            ),
            (VoiceState::Ready, VoiceProgress::Ready),
        ] {
            c.apply_operation(Some(voice("v1", state, None, None)));
            assert_eq!(
                c.snapshot(Some(TrainingProvider::Cartesia))
                    .status_card
                    .unwrap()
                    .progress,
                expected
            );
        }
    }

    /// 失败后本批样本保留，原样再提交即可，不必重录。
    #[test]
    fn a_failed_creation_keeps_the_batch_and_it_can_be_submitted_again() {
        let c = controller();
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        let submission = c
            .build_submission(TrainingProvider::Cartesia)
            .expect("可提交");
        c.finish_submission(
            submission.ticket,
            SubmitOutcome::Accepted(voice(
                "v1",
                VoiceState::Failed,
                Some("provider_rejected"),
                None,
            )),
        );
        let snapshot = c.snapshot(Some(TrainingProvider::Cartesia));
        let card = snapshot.status_card.unwrap();
        assert_eq!(
            card.progress,
            VoiceProgress::Failed {
                reason: FailureReason::Generic { code: None }
            }
        );
        assert!(card.samples_kept);
        assert!(snapshot.can_submit, "不必重录，直接再提交");
        assert!(c.build_submission(TrainingProvider::Cartesia).is_some());
    }

    #[test]
    fn failed_voices_are_listed_apart_and_only_they_can_be_removed_here() {
        let c = controller();
        c.set_voices(vec![
            voice("ok", VoiceState::Ready, None, Some("2026-11-30T12:00:00Z")),
            voice("bad1", VoiceState::Failed, Some("sample_rejected"), None),
            voice("bad2", VoiceState::Failed, None, None),
            voice("wait", VoiceState::CreateUnknown, None, None),
        ]);
        let snapshot = c.snapshot(None);
        let ids = |rows: &[VoiceRow]| rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&snapshot.failed_voices), ["bad1", "bad2"]);
        assert!(c.is_failed_voice("bad1"));
        assert!(!c.is_failed_voice("ok"), "可用的声线去账户页删除");
        assert!(!c.is_failed_voice("nope"));
    }

    #[test]
    fn polling_backs_off_from_15_seconds_to_a_60_second_cap() {
        let secs: Vec<u64> = (0..5).map(|round| poll_delay(round).as_secs()).collect();
        assert_eq!(secs, [15, 30, 60, 60, 60]);
        assert_eq!(poll_delay(u32::MAX).as_secs(), 60);
    }

    #[test]
    fn polling_runs_only_while_the_page_is_open_and_something_is_pending() {
        let c = controller();
        c.set_voices(vec![voice("ok", VoiceState::Ready, None, None)]);
        assert_eq!(c.set_watching(true), None, "没有待定状态不刷");

        c.set_voices(vec![voice("wait", VoiceState::CreateUnknown, None, None)]);
        let gen = c.begin_poll().expect("有待定状态即开始");
        assert_eq!(c.begin_poll(), None, "同一代只跑一个");
        assert!(c.poll_continues(gen));

        // 关页即停；重新打开换一代，旧的那轮醒来自己退出。
        assert_eq!(c.set_watching(false), None);
        assert!(!c.poll_continues(gen));
        let next = c.set_watching(true).expect("重新打开接着刷");
        assert_ne!(next, gen);
        assert!(!c.poll_continues(gen));
        assert!(c.poll_continues(next));

        // 状态有了定论即停，之后再出现待定状态可以重新开始。
        c.set_voices(vec![voice("wait", VoiceState::Ready, None, None)]);
        assert!(!c.poll_continues(next));
        c.set_voices(vec![voice("w2", VoiceState::Processing, None, None)]);
        assert_eq!(c.begin_poll(), Some(next));

        // 收尾即停。
        c.on_teardown(super::super::TeardownReason::Disabled);
        assert!(!c.poll_continues(next));
        assert_eq!(c.begin_poll(), None);

        // 这一次提交结果未知也算待定。
        let c = controller();
        c.set_watching(true);
        c.lock().submission = SubmissionDto::Unknown;
        assert!(c.begin_poll().is_some());
        let gen = c.lock().watch_gen;
        c.end_poll(gen);
        assert!(c.begin_poll().is_some(), "外部原因停下后可以重新开始");
    }

    #[test]
    fn outcomes_keep_or_clear_the_samples_as_specified() {
        let accepted = VoiceDto {
            id: "v1".into(),
            provider: "elevenlabs".into(),
            label: "Me".into(),
            state: VoiceState::Processing,
            failure_code: None,
            replaces: None,
            supports_speed: true,
            needs_rerecord: false,
            created_at: None,
        };
        let c = controller();
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        assert!(!c.finish_submission(c.ticket(), SubmitOutcome::Accepted(accepted.clone())));
        assert!(!c.has_unsubmitted(), "受理即清空样本");

        let c = controller();
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        assert!(!c.finish_submission(
            c.ticket(),
            SubmitOutcome::Rejected("voice_limit_reached".into())
        ));
        assert!(c.has_unsubmitted(), "名额被拒保留本批样本");
        assert_eq!(
            c.snapshot(None).notice,
            Some(TrainingNotice::SubmitRejected {
                code: "voice_limit_reached".into()
            })
        );
        // 同一操作 ID 异体重放（422）：拒绝、不重试，样本保留，换新操作 ID 重新提交。
        assert!(!c.finish_submission(
            c.ticket(),
            SubmitOutcome::Rejected("idempotency_key_reused".into())
        ));
        assert!(c.has_unsubmitted());
        assert!(c.finish_submission(
            c.ticket(),
            SubmitOutcome::Rejected("capability_not_allowed".into())
        ));
        assert!(c.has_unsubmitted(), "撤权同样保留样本");

        let c = controller();
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        c.finish_submission(c.ticket(), SubmitOutcome::Unknown);
        assert_eq!(c.lock().submission.clone(), SubmissionDto::Unknown);
        assert!(c.has_unsubmitted(), "结果未知不清空，也不允许盲目重发");
        assert!(
            c.build_submission(TrainingProvider::Cartesia).is_none(),
            "结果未知只能先查询，不能用新操作 ID 重提"
        );
        assert!(!c.snapshot(Some(TrainingProvider::Cartesia)).can_submit);
        c.operation_not_found(c.ticket());
        assert_eq!(
            c.lock().submission.clone(),
            SubmissionDto::Idle,
            "服务端不认这个操作 ID（没建成）：解除未知，允许重提"
        );
        assert!(c.build_submission(TrainingProvider::Cartesia).is_some());
        c.finish_submission(c.ticket(), SubmitOutcome::Unknown);
        c.apply_operation(None);
        assert_eq!(c.lock().submission.clone(), SubmissionDto::Unknown);
        let failed = VoiceDto {
            state: VoiceState::Failed,
            failure_code: Some("sample_rejected".into()),
            ..accepted.clone()
        };
        c.apply_operation(Some(failed));
        assert!(c.has_unsubmitted(), "确认失败才允许重试：样本还在");
        c.apply_operation(Some(accepted));
        assert!(!c.has_unsubmitted());
    }

    /// 上传途中收尾（停用、严格本地、换账户、撤权）：上传被中止，之后回来的结果作废、不恢复旧处境。
    #[test]
    fn a_teardown_during_upload_aborts_it_and_discards_the_late_result() {
        let c = controller();
        {
            let mut state = c.lock();
            state.takes = vec![take(0, 12_000, 11_000), take(1, 12_000, 11_000)];
        }
        let mut submission = c
            .build_submission(TrainingProvider::Cartesia)
            .expect("可提交");
        c.on_teardown(super::super::TeardownReason::Disabled);
        assert!(
            submission.abort.try_recv().is_ok(),
            "收尾触发中止，上传随即放弃"
        );
        let late = VoiceDto {
            id: "v1".into(),
            provider: "cartesia".into(),
            label: "Me".into(),
            state: VoiceState::Processing,
            failure_code: None,
            replaces: None,
            supports_speed: true,
            needs_rerecord: false,
            created_at: None,
        };
        assert!(!c.finish_submission(submission.ticket, SubmitOutcome::Accepted(late)));
        assert_eq!(
            c.lock().submission.clone(),
            SubmissionDto::Idle,
            "收尾之后回来的结果不恢复旧处境"
        );
        assert!(
            !c.finish_submission(
                submission.ticket,
                SubmitOutcome::Rejected("capability_not_allowed".into())
            ),
            "作废的结果也不再触发撤权"
        );
    }

    /// 同一段连点两次试听：第一次结束的回报不能停掉第二次。
    #[test]
    fn a_finished_preview_only_clears_itself() {
        let mut slot = PreviewSlot::default();
        let (first, _) = slot.start(3, "first");
        let (second, replaced) = slot.start(3, "second");
        assert_eq!(replaced, Some("first"));
        assert_eq!(slot.end(first), None, "上一次的结束不动这一次");
        assert_eq!(slot.index(), Some(3));
        assert_eq!(slot.end(second), Some("second"));
        assert_eq!(slot.index(), None);
    }

    #[test]
    fn network_and_server_errors_are_unknown_and_4xx_are_rejections() {
        assert_eq!(
            classify_submit_error(&luna_cloud::CloudError::Server {
                status: 409,
                error_code: "workspace_voice_limit_reached".into()
            }),
            SubmitOutcome::Rejected("workspace_voice_limit_reached".into())
        );
        assert_eq!(
            classify_submit_error(&luna_cloud::CloudError::Server {
                status: 503,
                error_code: "upstream_unavailable".into()
            }),
            SubmitOutcome::Unknown
        );
        assert_eq!(
            classify_submit_error(&luna_cloud::CloudError::AccountFrozen),
            SubmitOutcome::Rejected("account_frozen".into())
        );
        assert_eq!(
            classify_submit_error(&luna_cloud::CloudError::AccountErasing),
            SubmitOutcome::Rejected("account_erasing".into())
        );
    }

    #[test]
    fn teardown_clears_everything_except_on_revocation() {
        let c = controller();
        c.lock().takes = vec![take(0, 12_000, 11_000)];
        c.on_teardown(super::super::TeardownReason::EntitlementRevoked);
        assert!(c.has_unsubmitted(), "撤权保留样本供处理后重试");
        c.on_teardown(super::super::TeardownReason::Disabled);
        assert!(!c.has_unsubmitted(), "停用即清空");
    }
}
