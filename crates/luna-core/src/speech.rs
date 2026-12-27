//! Speak 会话接缝（语音克隆，TDD-18 §3.2 / §6.3）。
//!
//! 与流式 ASR 的 [`crate::StreamingAsr`] 同一形状：编排层先 [`StreamingSpeech::register_speech`]
//! 拿句柄、再提交 [`crate::JobKind::Speak`]；Job 在 `execute` 里摘走登记、建连并在会话期间
//! 收发。句柄的命令端发「说一段 / 取消一句」，事件端收连接状态、PCM 与逐句结果——音频不进
//! `JobEvent`、不经前端（ADR-003、ADR-011），由编排层交给 `luna_audio::playback`。
//!
//! 单独一个 trait 而不是塞进 [`crate::AIProvider`]：只有 Speak 有「会话」这回事。

use serde::{Deserialize, Serialize};

/// 网关下行的 Speak 音频采样率（TDD-18 §3.1：PCM s16le、24 kHz、单声道）：桌面播放、网页播放与存文件同用这一个数。
pub const SPEAK_PCM_SAMPLE_RATE: u32 = 24_000;

/// 握手的 `purpose`：发声来自哪个模式。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakPurpose {
    /// 试听（「我的声音」与设置向导的试听步）。
    Preview,
    /// 会议分身。
    Twin,
    /// 语音助手。
    Assistant,
}

impl SpeakPurpose {
    /// wire 值（握手查询串）。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Preview => "preview",
            Self::Twin => "twin",
            Self::Assistant => "assistant",
        }
    }
}

/// 合成语速（协议 v22，握手查询串 `speed`）。一条会话固定一个语速，改了就要重新握手。
///
/// 按百分比整数存（100 = 1.0 倍）：合法值是 0.7–1.2 之间 0.05 的整数倍，用小数表示步长会有
/// 浮点误差，而服务端对越界、不合步长一律回 400 `speed_invalid`、不替客户端夹到边界。范围的
/// 唯一出处是这里的常量（设置注册表的滑块也引用它们）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SpeakSpeed(u8);

impl SpeakSpeed {
    /// 下界（百分比，含）。
    pub const MIN_PERCENT: u8 = 70;
    /// 上界（百分比，含）。
    pub const MAX_PERCENT: u8 = 120;
    /// 步长（百分比）。
    pub const STEP_PERCENT: u8 = 5;
    /// 默认语速（1.0 倍）。
    pub const DEFAULT: Self = Self(100);

    /// 由百分比构造；越界或不合步长 = `None`（不夹、不取整）。
    #[must_use]
    pub fn from_percent(percent: i64) -> Option<Self> {
        let percent = u8::try_from(percent).ok()?;
        ((Self::MIN_PERCENT..=Self::MAX_PERCENT).contains(&percent)
            && percent % Self::STEP_PERCENT == 0)
            .then_some(Self(percent))
    }

    /// 百分比。
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// 握手查询串里的值（如 `0.90`）；默认语速不带（`None`）。
    #[must_use]
    pub fn query_value(self) -> Option<String> {
        (self != Self::DEFAULT).then(|| format!("{}.{:02}", self.0 / 100, self.0 % 100))
    }
}

impl Default for SpeakSpeed {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// 两跳连接状态（服务端下行的状态帧，TDD-18 §3.4）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakSessionState {
    /// 服务端正在建到供应商的连接。
    Preparing,
    /// 两跳都已就绪，可以说话。
    Ready,
    /// 上游重建中。
    Reconnecting,
    /// 账单主体的连接或会话预算已满（不排队，立即提示「服务繁忙」）。
    CapacityFull,
}

/// Speak 通道的稳定错误码（TDD-18 §3.7；设备令牌失效沿用实时转写的 `unauthorized`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeakErrorCode {
    /// 声线不可用（不属于本账户、非可用状态、模型不匹配等）。
    VoiceUnavailable,
    /// 个人声线名额已满。
    VoiceLimitReached,
    /// 账单主体的声线槽位已满。
    WorkspaceVoiceLimitReached,
    /// 本月供应商声线操作配额用尽。
    ProviderOperationsExhausted,
    /// 上一句还在途。
    SpeakBusy,
    /// 发送结果未知的段，拒绝重放。
    SegmentUnknown,
    /// 同一段号异值。
    SegmentConflict,
    /// 跳号。
    SegmentGap,
    /// 整句为空白。
    TextEmpty,
    /// 整句超过句长上限。
    TextTooLong,
    /// 没有可路由的上游。
    RouteLaneEmpty,
    /// 字符额度用尽。
    QuotaExceeded,
    /// 支出上限已到。
    SpendCapReached,
    /// 账户已冻结。
    AccountFrozen,
    /// 上游失败。
    UpstreamFailed,
    /// 上游超时。
    UpstreamTimeout,
    /// 凭据作用域不对（API Key 不能用 Speak）。
    KeyScope,
    /// 账户未获授 Speak。
    CapabilityNotAllowed,
    /// 设备令牌失效：换一枚令牌重连。
    Unauthorized,
    /// 帧不认识、二进制上行、超长等协议错误（会话级）。
    InvalidInput,
    /// 握手被限流（HTTP 429，TDD-16 §6）：暂时性的，退避重连仍被限流才报。
    RateLimited,
    /// 握手的语速越界、不合步长或不是数字（HTTP 400）。
    SpeedInvalid,
    /// 这台设备内存不足，本机没能合成。只由客户端的本机腿产生，服务端不发（不在 [`Self::KNOWN`]）。
    LocalMemoryLow,
    /// 本客户端不认识的码（服务端更新于客户端之后）；按失败处理，不猜含义。
    Unknown,
}

impl SpeakErrorCode {
    /// 服务端会发的全部已知码（不含 [`Self::LocalMemoryLow`] 与 [`Self::Unknown`]）。
    pub const KNOWN: [Self; 22] = [
        Self::VoiceUnavailable,
        Self::VoiceLimitReached,
        Self::WorkspaceVoiceLimitReached,
        Self::ProviderOperationsExhausted,
        Self::SpeakBusy,
        Self::SegmentUnknown,
        Self::SegmentConflict,
        Self::SegmentGap,
        Self::TextEmpty,
        Self::TextTooLong,
        Self::RouteLaneEmpty,
        Self::QuotaExceeded,
        Self::SpendCapReached,
        Self::AccountFrozen,
        Self::UpstreamFailed,
        Self::UpstreamTimeout,
        Self::KeyScope,
        Self::CapabilityNotAllowed,
        Self::Unauthorized,
        Self::InvalidInput,
        Self::RateLimited,
        Self::SpeedInvalid,
    ];

    /// wire 值。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::VoiceUnavailable => "voice_unavailable",
            Self::VoiceLimitReached => "voice_limit_reached",
            Self::WorkspaceVoiceLimitReached => "workspace_voice_limit_reached",
            Self::ProviderOperationsExhausted => "provider_operations_exhausted",
            Self::SpeakBusy => "speak_busy",
            Self::SegmentUnknown => "segment_unknown",
            Self::SegmentConflict => "segment_conflict",
            Self::SegmentGap => "segment_gap",
            Self::TextEmpty => "text_empty",
            Self::TextTooLong => "text_too_long",
            Self::RouteLaneEmpty => "route_lane_empty",
            Self::QuotaExceeded => "quota_exceeded",
            Self::SpendCapReached => "spend_cap_reached",
            Self::AccountFrozen => "account_frozen",
            Self::UpstreamFailed => "upstream_failed",
            Self::UpstreamTimeout => "upstream_timeout",
            Self::KeyScope => "key_scope",
            Self::CapabilityNotAllowed => "capability_not_allowed",
            Self::Unauthorized => "unauthorized",
            Self::InvalidInput => "invalid_input",
            Self::RateLimited => "rate_limited",
            Self::SpeedInvalid => "speed_invalid",
            Self::LocalMemoryLow => "local_memory_low",
            Self::Unknown => "unknown",
        }
    }

    /// 解析 wire 值；不认识的一律 [`Self::Unknown`]。
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        Self::KNOWN
            .into_iter()
            .find(|code| code.as_str() == raw)
            .unwrap_or(Self::Unknown)
    }

    /// 是否是撤权（收到即调用应用收尾钩子收回当前模式，TDD-18 §6.1「撤权」）。
    #[must_use]
    pub fn revokes_entitlement(self) -> bool {
        matches!(self, Self::CapabilityNotAllowed | Self::AccountFrozen)
    }
}

/// 编排层 → Speak 会话的命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechCommand {
    /// 说一段（一次发声 = 一个 `utterance_id`，段号从 1 连号，`is_final` 封口）。
    Speak {
        /// 用户动作 ID（点播 / 出队 / 助手轮次）。
        action_id: String,
        /// 句 ID。
        utterance_id: String,
        /// 段号（从 1 起）。
        segment_no: u32,
        /// 正文。
        text: String,
        /// 是否封口。
        is_final: bool,
    },
    /// 取消一句。
    Cancel {
        /// 句 ID。
        utterance_id: String,
    },
}

/// Speak 会话 → 编排层的事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpeechEvent {
    /// 连接状态变化。
    State(SpeakSessionState),
    /// 当前在途句的一段 PCM（s16le、24 kHz、单声道）。
    Audio {
        /// 句 ID。
        utterance_id: String,
        /// 原始字节。
        pcm: Vec<u8>,
    },
    /// 该句音频下发完成（不是本机播放完成）。
    Done {
        /// 句 ID。
        utterance_id: String,
        /// 计量的 Unicode 标量数。
        characters: u32,
    },
    /// 该句已取消。
    Cancelled {
        /// 句 ID。
        utterance_id: String,
    },
    /// 错误（带句 ID 的只作用于那一句；不带的作用于整个会话）。
    Error {
        /// 错误码。
        code: SpeakErrorCode,
        /// 句 ID。
        utterance_id: Option<String>,
    },
}

/// 一次 Speak 会话登记：命令端、事件端与回收句柄。
pub struct SpeechRegistration {
    /// 命令发送端；丢掉即结束会话（关连接）。
    pub command_tx: std::sync::mpsc::Sender<SpeechCommand>,
    /// 事件接收端（编排层的阻塞线程读它，故用标准库通道）。
    pub event_rx: std::sync::mpsc::Receiver<SpeechEvent>,
    /// 登记的回收句柄（语义同 [`crate::StreamRelease`]：Job 走不到 `execute` 时由它撤登记）。
    pub release: crate::StreamRelease,
}

/// 支持 Speak 会话的 Provider。
pub trait StreamingSpeech: crate::AIProvider {
    /// 登记一次 Speak 会话。
    fn register_speech(&self, id: crate::ids::StreamId) -> SpeechRegistration;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_is_0_7_to_1_2_in_steps_of_0_05_and_the_default_is_left_off_the_wire() {
        assert_eq!(SpeakSpeed::default().percent(), 100);
        assert_eq!(SpeakSpeed::DEFAULT.query_value(), None, "1.0 不带");
        let wire = |p| SpeakSpeed::from_percent(p).and_then(SpeakSpeed::query_value);
        assert_eq!(wire(70).as_deref(), Some("0.70"));
        assert_eq!(wire(90).as_deref(), Some("0.90"));
        assert_eq!(wire(105).as_deref(), Some("1.05"));
        assert_eq!(wire(120).as_deref(), Some("1.20"));
        for bad in [65, 125, 92, 0, -100, 1_000] {
            assert_eq!(
                SpeakSpeed::from_percent(bad),
                None,
                "{bad} 不合法：不夹、不取整"
            );
        }
    }

    #[test]
    fn error_codes_round_trip_and_unknown_never_panics() {
        for code in SpeakErrorCode::KNOWN {
            assert_eq!(SpeakErrorCode::parse(code.as_str()), code);
            assert_eq!(
                serde_json::to_string(&code).unwrap(),
                format!("\"{}\"", code.as_str())
            );
        }
        assert_eq!(
            SpeakErrorCode::parse("something_new"),
            SpeakErrorCode::Unknown
        );
        assert!(SpeakErrorCode::CapabilityNotAllowed.revokes_entitlement());
        assert!(SpeakErrorCode::AccountFrozen.revokes_entitlement());
        assert!(!SpeakErrorCode::VoiceUnavailable.revokes_entitlement());
    }

    #[test]
    fn purposes_and_states_use_the_wire_spelling() {
        for (purpose, wire) in [
            (SpeakPurpose::Preview, "preview"),
            (SpeakPurpose::Twin, "twin"),
            (SpeakPurpose::Assistant, "assistant"),
        ] {
            assert_eq!(purpose.as_str(), wire);
            assert_eq!(
                serde_json::to_string(&purpose).unwrap(),
                format!("\"{wire}\"")
            );
        }
        let state: SpeakSessionState = serde_json::from_str("\"capacity_full\"").unwrap();
        assert_eq!(state, SpeakSessionState::CapacityFull);
    }
}
