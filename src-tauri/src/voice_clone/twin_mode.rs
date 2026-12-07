//! 会议分身的状态机（TDD-18 §6.8，PRD-22-024…038 / 040）：纯逻辑，输入进、指令出。
//!
//! 输入是本场与订阅事件、用户命令、Speak 会话事件、本机播放事件与时钟；输出是按顺序执行的
//! [`Effect`]。IO 全在编排层（`voice_clone::twin_runtime`），这里只裁决「此刻该做什么」：
//!
//! - **两个槽**：当前稿（编辑中或播放中，至多一条）与新稿（按到达顺序）。新稿永不替换当前稿；
//!   当前稿只能由用户从新稿里选（半自动），或由自动队列出队。
//! - **收稿再校验**：本场、到期、`draft_id` 去重在 Rust 里再查一次，无效的只计数、不留正文。
//!   到期按服务端下发的剩余 TTL 换算成本机单调时钟期限，不比较墙钟。
//! - **自动**：切自动先取水位，取到才算开启；只让严格大于水位的实时新稿入队，重连快照只回列表。
//!   编辑中的当前稿挡住自动队列；系统朗读在播时暂停出队；出队时再查租约、连接、会话与 TTL，
//!   排队中过期的回报跳过。上一句本机播完或取消排空才放下一句。
//! - **停止**：「停止」停当前一句、排队的退回新稿、模式仍为自动；「切回半自动」同时关掉自动。
//!   锁屏、断网、失去输出或租约立即静音并退回半自动。不提供重播。
//! - **迟到不说**：自触发（手动点「说出」或自动出队）起 2 秒仍无有效出声即取消（PRD-22-038）。
//! - **回执**：开始出声、说完按设备实际播放边界产生；出声后取消带最终文字，未出声即取消只带稿 ID、
//!   原因与时刻；自动跳过只带稿 ID、原因与时刻（TDD-18 §5.5）。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use luna_audio::{PlaybackCommand, PlaybackEvent};
use luna_cloud::twin::{
    CancelReasonDto, DraftSourceDto, ReceiptOrigin, ReceiptTypeDto, SkipReasonDto, TwinDraftDto,
};
use luna_core::{SpeakErrorCode, SpeakSessionState, SpeakSpeed, SpeechCommand, SpeechEvent};
use serde::Serialize;

use super::preview_mode::{notice_for, LaneState, SpeakNotice, VoiceRef, MAX_SENTENCE_CHARS};

/// 自触发起多久仍无有效出声即取消（PRD-22-038）。
pub const SPEAK_DEADLINE: Duration = Duration::from_secs(2);

/// 到期、跳过的新稿在列表里再留多久（界面淡出），之后移除。
pub const ENDED_LINGER: Duration = Duration::from_secs(3);

/// 一条草稿的状态（TDD-18 §6.8）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DraftState {
    /// 在新稿列表里。
    Received,
    /// 当前稿，编辑中。
    Editing,
    /// 当前稿，正在说。
    Speaking,
    /// 说完了。
    Spoken,
    /// 被停下（用户、锁屏、断网、失去输出、系统朗读抢占）。
    Cancelled,
    /// 没能说出（迟到、出错）。
    Failed,
    /// 没说就到期了。
    Expired,
    /// 用户舍弃。
    Discarded,
    /// 自动排队中过期，跳过。
    Skipped,
}

/// 自动开关。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TwinMode {
    /// 半自动（默认）：没有用户点击，任何草稿都不出声。
    #[default]
    SemiAuto,
    /// 正在取水位：取到才算自动开启。
    Arming,
    /// 自动：水位之后到达的有效稿依次说出。
    Auto,
}

/// 会议分身的提示（界面按它选文案）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "kind", content = "notice")]
pub enum TwinNotice {
    /// 与试听同口径的发声问题（服务繁忙、额度、设备、正文……）。
    Speak(SpeakNotice),
    /// 2 秒内没能说出（PRD-22-038）。
    Late,
    /// 屏幕已锁：停下并退回半自动。
    Locked,
    /// 网络断开：停下并退回半自动。
    NetworkLost,
    /// 播放租约失效：停下并退回半自动。
    LeaseLost,
    /// 没取到水位，自动没有开启。
    WatermarkFailed,
    /// 另一台设备接管了本场。
    TakenOver,
    /// 本场已结束（服务端结束、中转重启或权益变化）。
    SessionEnded,
}

/// 本场为什么从服务端一侧结束。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndCause {
    /// 本场结束（含中转重启、租约到期）。
    Ended,
    /// 另一台设备接管。
    TakenOver,
}

/// 一条回执（编排层补上墙钟换算后上报，TDD-18 §5.5）。
#[derive(Clone, PartialEq, Eq)]
pub struct Receipt {
    /// 场次。
    pub session_id: String,
    /// 租约代次。
    pub epoch: u64,
    /// 种类。
    pub kind: ReceiptTypeDto,
    /// 句子编号（跳过没有）。
    pub utterance_no: Option<u64>,
    /// 稿 ID。
    pub draft_id: String,
    /// 这句从哪来（播放回执必带，跳过不带）。
    pub origin: Option<ReceiptOrigin>,
    /// 最终文字（开始出声、说完、出声后取消才有）。
    pub text: Option<String>,
    /// 取消原因。
    pub cancel_reason: Option<CancelReasonDto>,
    /// 跳过原因。
    pub skip_reason: Option<SkipReasonDto>,
    /// 设备播放边界（已补偿输出延迟的单调时刻）。
    pub at: Instant,
}

/// 最终文字不进 `Debug`。
impl std::fmt::Debug for Receipt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Receipt")
            .field("epoch", &self.epoch)
            .field("kind", &self.kind)
            .field("utterance_no", &self.utterance_no)
            .field("origin", &self.origin)
            .field("cancel_reason", &self.cancel_reason)
            .field("skip_reason", &self.skip_reason)
            .finish_non_exhaustive()
    }
}

/// 说出的一句（存进本机合成记录）。
#[derive(Clone, PartialEq, Eq)]
pub struct Take {
    /// 声线。
    pub voice: VoiceRef,
    /// 语速。
    pub speed: SpeakSpeed,
    /// 最终文字（只进本机记录，不进日志）。
    pub text: String,
    /// 实际播出的音频（24 kHz 单声道）。
    pub pcm: Vec<i16>,
    /// 是否完整播完。
    pub complete: bool,
}

impl std::fmt::Debug for Take {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Take")
            .field("voice", &self.voice.id)
            .field("samples", &self.pcm.len())
            .field("complete", &self.complete)
            .finish_non_exhaustive()
    }
}

/// 编排层要按顺序执行的指令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// 发声仲裁：失败时编排层回送 [`Input::VoicingBlocked`]，并跳过同一批里其后的指令。
    Arbitrate {
        /// 代次。
        generation: u64,
    },
    /// 本机立即静音并作废这一代（不等网络）。
    SilenceNow {
        /// 代次。
        generation: u64,
    },
    /// 交给播放层的命令。
    Playback(PlaybackCommand),
    /// 交给本场 Speak 会话的命令。
    Send(SpeechCommand),
    /// 这一代发声结束，告诉发声仲裁者。
    VoicingEnded {
        /// 代次。
        generation: u64,
    },
    /// 上报一条回执。
    Receipt(Receipt),
    /// 说出的一句存进本机合成记录。
    Synthesized(Take),
    /// 取当前水位（切自动）。
    FetchWatermark {
        /// 场次。
        session_id: String,
        /// 代次。
        epoch: u64,
    },
    /// 本机已静音排空：向服务端退场（用户结束、或确认被接管）。
    EndSession {
        /// 场次。
        session_id: String,
        /// 代次。
        epoch: u64,
    },
    /// 关闭本场的 Speak 会话。
    CloseLane,
    /// 撤权：收尾并重取权益。
    Revoke,
    /// 刷新声线列表。
    RefreshVoices,
}

/// 状态机的输入。
#[derive(Clone, Debug)]
pub enum Input {
    /// 开场成功（或接管成功）。`lease_until` 由请求发出时的单调时钟加租期算出（保守）。
    Opened {
        /// 场次。
        session_id: String,
        /// 代次。
        epoch: u64,
        /// 租约期限。
        lease_until: Instant,
    },
    /// 续租成功。
    Renewed {
        /// 代次。
        epoch: u64,
        /// 新期限。
        lease_until: Instant,
    },
    /// 续租被拒（代次过期、本场不在）：本场到此为止。
    RenewRejected {
        /// 代次。
        epoch: u64,
    },
    /// 订阅（重）连上后的快照。
    Snapshot {
        /// 代次。
        epoch: u64,
        /// 未过期的草稿（只回列表，不进自动队列）。
        drafts: Vec<TwinDraftDto>,
    },
    /// 实时到达的一条草稿。
    Draft(TwinDraftDto),
    /// 订阅断了（断网）。
    Disconnected,
    /// 另一台设备请求接管：静音、清队、退出自动，再退场确认排空。
    Revoked,
    /// 本场从服务端一侧结束。
    Ended(EndCause),
    /// 用户结束本场。
    End,
    /// 本场的 Speak 会话建好（替换旧会话）。
    LaneOpened {
        /// 声线。
        voice: VoiceRef,
        /// 语速。
        speed: SpeakSpeed,
        /// 会话代次。
        epoch: u64,
    },
    /// Speak 会话结束。
    LaneClosed {
        /// 会话代次。
        epoch: u64,
    },
    /// Speak 会话事件。
    Lane {
        /// 会话代次。
        epoch: u64,
        /// 事件。
        event: SpeechEvent,
    },
    /// 从新稿里选一条做当前稿（`None` = 最早到的那条）。
    Select {
        /// 稿 ID。
        draft_id: Option<String>,
    },
    /// 改当前稿的正文。没有当前稿时写进空白的本地稿（自己输入一句，PRD-22-063）；本地稿改回空白即
    /// 回到空白。
    Edit {
        /// 新正文。
        text: String,
    },
    /// 填入一条常用句（PRD-22-064）：只在没有当前稿（空白本地稿）时生效，不出声。
    Fill {
        /// 常用句正文。
        text: String,
    },
    /// 说出当前稿（手动）。
    Speak {
        /// 动作 ID。
        action_id: String,
        /// 句 ID。
        utterance_id: String,
    },
    /// 舍弃当前稿。
    Discard,
    /// 停止当前一句，排队的退回新稿（模式不变）。
    Stop,
    /// 切自动 / 切回半自动。
    SetAuto(bool),
    /// 水位取到了。
    Watermark {
        /// 代次。
        epoch: u64,
        /// 水位。
        watermark: u64,
    },
    /// 水位没取到。
    WatermarkFailed {
        /// 代次。
        epoch: u64,
    },
    /// 自动出队要用的一对新标识（动作 ID、句 ID）：编排层在每批指令执行后补足。
    Ids {
        /// 动作 ID。
        action_id: String,
        /// 句 ID。
        utterance_id: String,
    },
    /// 系统朗读在播 / 停了（暂停不算在播）。
    SystemTts {
        /// 在播。
        playing: bool,
    },
    /// 仲裁者已经本机静音了这一代（系统朗读抢占、「停止说话」键）。
    Preempted {
        /// 代次。
        generation: u64,
        /// 是否系统朗读抢占（否则是「停止说话」键）。
        by_tts: bool,
    },
    /// 仲裁失败。
    VoicingBlocked {
        /// 代次。
        generation: u64,
    },
    /// 播放事件。
    Playback(PlaybackEvent),
    /// 播放流打不开（指定设备不在）。
    PlaybackUnavailable,
    /// 锁屏或休眠（停下并退回半自动；锁着时界面点不到，不需要另记锁定态）。
    Locked,
    /// 收尾（停用、卸载、换账户、严格本地、撤权）：本机静音并清空一切，不再上报。
    Teardown,
    /// 时钟。
    Tick,
}

#[derive(Clone, Debug)]
struct Draft {
    seq: u64,
    draft_id: String,
    text: String,
    sources: Vec<DraftSourceDto>,
    origin: ReceiptOrigin,
    sender: Option<String>,
    /// 到期时刻；本地稿不过期（`None`）。
    expires_at: Option<Instant>,
    /// 实时到达（不是快照回填的）：只有它能进自动队列。
    live: bool,
    /// 在自动队列里。
    queued: bool,
    state: DraftState,
    /// 进入终态的时刻（列表里的到期 / 跳过稿据此淡出移除）。
    ended_at: Option<Instant>,
}

#[derive(Clone, Debug)]
struct Utterance {
    generation: u64,
    utterance_no: u64,
    utterance_id: String,
    take: (VoiceRef, SpeakSpeed),
    triggered_at: Instant,
    audible_at: Option<Instant>,
    heard: bool,
    /// 已本机静音、等播放层回报隔离完成；值是取消原因。
    stop: Option<CancelReasonDto>,
}

#[derive(Clone, Debug)]
struct Current {
    draft: Draft,
    utterance: Option<Utterance>,
}

#[derive(Clone, Debug)]
struct Session {
    session_id: String,
    epoch: u64,
    lease_until: Instant,
    lease_ok: bool,
    connected: bool,
    watermark: Option<u64>,
    utterances: u64,
}

#[derive(Clone, Debug)]
struct Lane {
    voice: VoiceRef,
    speed: SpeakSpeed,
    epoch: u64,
    state: LaneState,
}

/// 一条草稿的展示形态。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct TwinDraftView {
    /// 稿 ID（空白的本地稿还没有，说出时由桌面生成）。
    pub draft_id: String,
    /// 正文（当前稿是编辑后的）。
    pub text: String,
    /// 来源（每条带日期）。
    pub sources: Vec<DraftSourceDto>,
    /// 经中转收到的稿，还是自己输入的本地稿。
    pub origin: ReceiptOrigin,
    /// 送稿方（服务端给的凭据名字，按纯文本显示）；本地稿没有。
    pub sender: Option<String>,
    /// 状态。
    pub state: DraftState,
    /// 距到期还有多久（毫秒；已到期为 0）；本地稿不过期，为 `None`。
    pub expires_in_ms: Option<u32>,
    /// 在自动队列里。
    pub queued: bool,
}

/// 状态机此刻的展示形态（编排层再加上本场外的信息下发）。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, specta::Type)]
pub struct TwinMachineView {
    /// 本场进行中。
    pub active: bool,
    /// 自动开关。
    pub mode: TwinMode,
    /// 当前稿；本场中没有当前稿时是一条空白的本地稿（当前槽位就是输入框）。
    pub current: Option<TwinDraftView>,
    /// 当前槽空着（空白本地稿）：可以选新稿或填入常用句。
    pub slot_free: bool,
    /// 新稿（按到达顺序）。
    pub drafts: Vec<TwinDraftView>,
    /// 上一条当前稿的结局（说完、停下、舍弃、到期……）。
    pub last: Option<TwinDraftView>,
    /// 本机收到后忽略的无效稿条数（不显示正文）。
    pub ignored: u32,
    /// 提示。
    pub notice: Option<TwinNotice>,
    /// 订阅连着。
    pub connected: bool,
    /// 播放租约有效。
    pub lease_ok: bool,
    /// Speak 会话状态。
    pub lane: Option<LaneState>,
    /// 本场声线。
    pub voice: Option<VoiceRef>,
    /// 系统朗读在播（自动队列暂停出队）。
    pub tts_paused: bool,
}

/// 会议分身的状态机。
#[derive(Debug, Default)]
pub struct TwinMachine {
    session: Option<Session>,
    lane: Option<Lane>,
    mode: TwinMode,
    current: Option<Current>,
    drafts: Vec<Draft>,
    last: Option<Draft>,
    /// 本场见过的稿 ID（去重，保留到场末）。
    seen: HashSet<String>,
    ignored: u32,
    notice: Option<TwinNotice>,
    tts_playing: bool,
    next_generation: u64,
    /// 自动出队备用的一对标识（编排层补足）。
    ids: Option<(String, String)>,
}

fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

/// 正文能不能送去合成。
fn text_problem(text: &str) -> Option<SpeakNotice> {
    if text.trim().is_empty() {
        Some(SpeakNotice::TextEmpty)
    } else if text.chars().count() > MAX_SENTENCE_CHARS {
        Some(SpeakNotice::TextTooLong)
    } else {
        None
    }
}

/// 取消原因落到哪个终态。
fn ended_state(reason: CancelReasonDto) -> DraftState {
    match reason {
        CancelReasonDto::Late | CancelReasonDto::Error => DraftState::Failed,
        _ => DraftState::Cancelled,
    }
}

impl Draft {
    /// 一条本地稿（自己输入或常用句）：不经中转、不过期、不计入新稿；稿 ID 在说出时生成。
    fn local(text: String) -> Self {
        Self {
            seq: 0,
            draft_id: String::new(),
            text,
            sources: Vec::new(),
            origin: ReceiptOrigin::Local,
            sender: None,
            expires_at: None,
            live: false,
            queued: false,
            state: DraftState::Editing,
            ended_at: None,
        }
    }
}

impl TwinMachine {
    /// 新建（空闲）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            next_generation: 1,
            ..Self::default()
        }
    }

    /// 本场进行中。
    #[must_use]
    pub fn active(&self) -> bool {
        self.session.is_some()
    }

    /// 场次与代次。
    #[must_use]
    pub fn session(&self) -> Option<(&str, u64)> {
        self.session
            .as_ref()
            .map(|s| (s.session_id.as_str(), s.epoch))
    }

    /// 正在说（含停下后等排空）。
    #[must_use]
    pub fn speaking(&self) -> bool {
        self.current.as_ref().is_some_and(|c| c.utterance.is_some())
    }

    /// 当前槽空着（本场中即一条空白的本地稿）：常用句可以填入。
    #[must_use]
    pub fn slot_free(&self) -> bool {
        self.session.is_some() && self.current.is_none()
    }

    /// 自动出队还缺一对标识。
    #[must_use]
    pub fn wants_ids(&self) -> bool {
        self.session.is_some() && self.ids.is_none()
    }

    /// 自动开关。
    #[must_use]
    pub fn mode(&self) -> TwinMode {
        self.mode
    }

    /// 此刻的展示形态。
    #[must_use]
    pub fn view(&self, now: Instant) -> TwinMachineView {
        let show = |draft: &Draft| TwinDraftView {
            draft_id: draft.draft_id.clone(),
            text: draft.text.clone(),
            sources: draft.sources.clone(),
            origin: draft.origin,
            sender: draft.sender.clone(),
            state: draft.state,
            expires_in_ms: draft
                .expires_at
                .map(|at| millis(at.saturating_duration_since(now))),
            queued: draft.queued,
        };
        let current = match (&self.current, &self.session) {
            (Some(current), _) => Some(show(&current.draft)),
            (None, Some(_)) => Some(show(&Draft::local(String::new()))),
            (None, None) => None,
        };
        TwinMachineView {
            active: self.session.is_some(),
            mode: self.mode,
            current,
            slot_free: self.slot_free(),
            drafts: self.drafts.iter().map(show).collect(),
            last: self.last.as_ref().map(show),
            ignored: self.ignored,
            notice: self.notice,
            connected: self.session.as_ref().is_some_and(|s| s.connected),
            lease_ok: self.session.as_ref().is_some_and(|s| s.lease_ok),
            lane: self.lane.as_ref().map(|l| l.state),
            voice: self.lane.as_ref().map(|l| l.voice.clone()),
            tts_paused: self.tts_playing && self.mode == TwinMode::Auto,
        }
    }

    /// 处理一个输入，返回按顺序执行的指令。
    pub fn handle(&mut self, input: Input, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        match input {
            Input::Opened {
                session_id,
                epoch,
                lease_until,
            } => {
                self.reset();
                self.session = Some(Session {
                    session_id,
                    epoch,
                    lease_until,
                    lease_ok: true,
                    connected: false,
                    watermark: None,
                    utterances: 0,
                });
            }
            Input::Renewed { epoch, lease_until } => {
                if let Some(session) = self.session.as_mut().filter(|s| s.epoch == epoch) {
                    session.lease_until = lease_until;
                    session.lease_ok = true;
                }
            }
            Input::RenewRejected { epoch } => {
                if self.session.as_ref().is_some_and(|s| s.epoch == epoch) {
                    self.close(TwinNotice::SessionEnded, false, now, &mut out);
                }
            }
            Input::Snapshot { epoch, drafts } => self.on_snapshot(epoch, drafts, now, &mut out),
            Input::Draft(draft) => self.on_draft(draft, now, &mut out),
            Input::Disconnected => {
                if let Some(session) = self.session.as_mut() {
                    session.connected = false;
                    self.interrupt(CancelReasonDto::Network, TwinNotice::NetworkLost, &mut out);
                }
            }
            Input::Revoked => {
                if self.session.is_some() {
                    self.close(TwinNotice::TakenOver, true, now, &mut out);
                }
            }
            Input::Ended(cause) => {
                if self.session.is_some() {
                    let notice = match cause {
                        EndCause::Ended => TwinNotice::SessionEnded,
                        EndCause::TakenOver => TwinNotice::TakenOver,
                    };
                    self.close(notice, false, now, &mut out);
                }
            }
            Input::End => {
                if self.session.is_some() {
                    self.abort_now(CancelReasonDto::User, true, now, &mut out);
                    if let Some(session) = self.session.as_ref() {
                        out.push(Effect::EndSession {
                            session_id: session.session_id.clone(),
                            epoch: session.epoch,
                        });
                    }
                    out.push(Effect::CloseLane);
                    self.reset();
                }
            }
            Input::LaneOpened {
                voice,
                speed,
                epoch,
            } => {
                if self.session.is_some() {
                    self.lane = Some(Lane {
                        voice,
                        speed,
                        epoch,
                        state: LaneState::Preparing,
                    });
                    self.try_dequeue(now, &mut out);
                }
            }
            Input::LaneClosed { epoch } => {
                if self.lane.as_ref().is_some_and(|l| l.epoch == epoch) {
                    self.lane = None;
                    // 在途一句断线即判失败，不重发（TDD-18 §6.3）。
                    if self.silence(CancelReasonDto::Network, &mut out) {
                        self.notice = Some(TwinNotice::Speak(SpeakNotice::Failed));
                    }
                }
            }
            Input::Lane { epoch, event } => self.on_lane_event(epoch, event, &mut out),
            Input::Select { draft_id } => self.select(draft_id.as_deref()),
            Input::Edit { text } => match self.current.as_mut() {
                Some(current) if current.utterance.is_none() => {
                    if current.draft.origin == ReceiptOrigin::Local && text.is_empty() {
                        self.current = None;
                    } else {
                        current.draft.text = text;
                    }
                }
                Some(_) => {}
                None => self.write_local(text),
            },
            Input::Fill { text } => {
                if self.current.is_none() {
                    self.write_local(text);
                }
            }
            Input::Speak {
                action_id,
                utterance_id,
            } => match self.current.as_ref() {
                Some(current) if current.utterance.is_none() => {
                    self.start_speaking(action_id, utterance_id, now, &mut out);
                }
                Some(_) => {}
                None if self.session.is_some() => {
                    self.notice = Some(TwinNotice::Speak(SpeakNotice::TextEmpty));
                }
                None => {}
            },
            Input::Discard => {
                if let Some(mut current) = self.current.take_if(|c| c.utterance.is_none()) {
                    current.draft.state = DraftState::Discarded;
                    self.last = Some(current.draft);
                    self.try_dequeue(now, &mut out);
                }
            }
            Input::Stop => {
                self.silence(CancelReasonDto::User, &mut out);
                self.unqueue();
            }
            Input::SetAuto(true) => self.arm(&mut out),
            Input::SetAuto(false) => {
                self.silence(CancelReasonDto::User, &mut out);
                self.back_to_semi_auto();
            }
            Input::Watermark { epoch, watermark } => {
                let arming = self.mode == TwinMode::Arming;
                if let Some(session) = self.session.as_mut().filter(|s| s.epoch == epoch && arming)
                {
                    session.watermark = Some(watermark);
                    self.mode = TwinMode::Auto;
                    // 取水位期间缓冲下来的实时新稿按水位分流。
                    for draft in &mut self.drafts {
                        draft.queued = draft.live
                            && draft.state == DraftState::Received
                            && draft.seq > watermark;
                    }
                    self.try_dequeue(now, &mut out);
                }
            }
            Input::WatermarkFailed { epoch } => {
                if self.mode == TwinMode::Arming
                    && self.session.as_ref().is_some_and(|s| s.epoch == epoch)
                {
                    self.mode = TwinMode::SemiAuto;
                    self.notice = Some(TwinNotice::WatermarkFailed);
                }
            }
            Input::Ids {
                action_id,
                utterance_id,
            } => {
                self.ids = Some((action_id, utterance_id));
                self.try_dequeue(now, &mut out);
            }
            Input::SystemTts { playing } => {
                self.tts_playing = playing;
                if !playing {
                    self.try_dequeue(now, &mut out);
                }
            }
            Input::Preempted { generation, by_tts } => {
                let reason = if by_tts {
                    CancelReasonDto::TtsPreempted
                } else {
                    CancelReasonDto::User
                };
                if let Some(utterance) = self.utterance_mut(generation) {
                    // 仲裁者已经本机静音过了：这里只补网络取消。
                    utterance.stop = Some(reason);
                    out.push(Effect::Send(SpeechCommand::Cancel {
                        utterance_id: utterance.utterance_id.clone(),
                    }));
                }
                if !by_tts {
                    self.unqueue();
                }
            }
            Input::VoicingBlocked { generation } => {
                if let Some(current) = self.current.as_mut().filter(|c| {
                    c.utterance
                        .as_ref()
                        .is_some_and(|u| u.generation == generation)
                }) {
                    // 仲裁没过：一个字也没发出去，当前稿留在原位、退回编辑。
                    current.utterance = None;
                    current.draft.state = DraftState::Editing;
                    self.notice = Some(TwinNotice::Speak(SpeakNotice::Blocked));
                }
            }
            Input::Playback(event) => self.on_playback(event, now, &mut out),
            Input::PlaybackUnavailable => {
                self.abort_now(CancelReasonDto::DeviceLost, true, now, &mut out);
                self.notice = Some(TwinNotice::Speak(SpeakNotice::DeviceUnavailable));
                self.back_to_semi_auto();
            }
            Input::Locked => {
                self.interrupt(CancelReasonDto::Locked, TwinNotice::Locked, &mut out);
            }
            Input::Teardown => {
                self.abort_now(CancelReasonDto::User, false, now, &mut out);
                if self.session.is_some() {
                    out.push(Effect::CloseLane);
                }
                self.reset();
            }
            Input::Tick => self.on_tick(now, &mut out),
        }
        out
    }

    /// 本场相关的一切清空（生成代次延续，作废的旧代次不会被复用）。
    fn reset(&mut self) {
        let next_generation = self.next_generation;
        let tts_playing = self.tts_playing;
        *self = Self {
            next_generation,
            tts_playing,
            ..Self::default()
        };
    }

    fn utterance_mut(&mut self, generation: u64) -> Option<&mut Utterance> {
        self.current
            .as_mut()
            .and_then(|c| c.utterance.as_mut())
            .filter(|u| u.generation == generation && u.stop.is_none())
    }

    /// 一条回执。`spoken` 是播放回执的（句子编号，来源）；跳过没有。
    fn receipt(
        &self,
        kind: ReceiptTypeDto,
        spoken: Option<(u64, ReceiptOrigin)>,
        draft_id: &str,
        text: Option<String>,
        reason: (Option<CancelReasonDto>, Option<SkipReasonDto>),
        at: Instant,
    ) -> Option<Effect> {
        let session = self.session.as_ref()?;
        Some(Effect::Receipt(Receipt {
            session_id: session.session_id.clone(),
            epoch: session.epoch,
            kind,
            utterance_no: spoken.map(|(no, _)| no),
            draft_id: draft_id.to_owned(),
            origin: spoken.map(|(_, origin)| origin),
            text,
            cancel_reason: reason.0,
            skip_reason: reason.1,
            at,
        }))
    }

    /// 收稿再校验：本场、到期、去重、正文。无效的只计数、不留正文。
    fn admit(&mut self, draft: &TwinDraftDto) -> bool {
        let valid = self.session.is_some()
            && draft.remaining_ttl_ms > 0
            && !self.seen.contains(&draft.draft_id)
            && text_problem(&draft.text).is_none();
        if valid {
            self.seen.insert(draft.draft_id.clone());
        }
        valid
    }

    fn push_draft(&mut self, dto: TwinDraftDto, live: bool, now: Instant) {
        let queued = live
            && self.mode == TwinMode::Auto
            && self
                .session
                .as_ref()
                .and_then(|s| s.watermark)
                .is_some_and(|w| dto.seq > w);
        self.drafts.push(Draft {
            seq: dto.seq,
            draft_id: dto.draft_id,
            text: dto.text,
            sources: dto.sources,
            origin: ReceiptOrigin::Assistant,
            sender: Some(dto.sender),
            expires_at: Some(now + Duration::from_millis(dto.remaining_ttl_ms)),
            live,
            queued,
            state: DraftState::Received,
            ended_at: None,
        });
    }

    fn on_draft(&mut self, dto: TwinDraftDto, now: Instant, out: &mut Vec<Effect>) {
        if !self.admit(&dto) {
            self.ignored = self.ignored.saturating_add(1);
            return;
        }
        self.push_draft(dto, true, now);
        self.try_dequeue(now, out);
    }

    fn on_snapshot(
        &mut self,
        epoch: u64,
        drafts: Vec<TwinDraftDto>,
        now: Instant,
        out: &mut Vec<Effect>,
    ) {
        let Some(session) = self.session.as_mut() else {
            return;
        };
        if session.epoch != epoch {
            // 代次变了：本机不再持有播放权。
            self.close(TwinNotice::TakenOver, false, now, out);
            return;
        }
        session.connected = true;
        // 快照只回列表：已见过的（含已说、已到期的）不重复出现，也不算无效。
        for draft in drafts {
            if self.seen.contains(&draft.draft_id) {
                continue;
            }
            if self.admit(&draft) {
                self.push_draft(draft, false, now);
            }
        }
    }

    /// 把正文写进空白的本地稿（本场中、当前槽空时）；空正文就仍是空白。
    fn write_local(&mut self, text: String) {
        if self.session.is_some() && self.current.is_none() && !text.is_empty() {
            self.current = Some(Current {
                draft: Draft::local(text),
                utterance: None,
            });
        }
    }

    fn select(&mut self, draft_id: Option<&str>) {
        if self.current.is_some() {
            return;
        }
        let index = self.drafts.iter().position(|d| {
            d.state == DraftState::Received && draft_id.is_none_or(|id| d.draft_id == id)
        });
        if let Some(index) = index {
            let mut draft = self.drafts.remove(index);
            draft.state = DraftState::Editing;
            draft.queued = false;
            self.current = Some(Current {
                draft,
                utterance: None,
            });
        }
    }

    fn arm(&mut self, out: &mut Vec<Effect>) {
        if self.mode != TwinMode::SemiAuto {
            return;
        }
        let Some(session) = self.session.as_ref() else {
            return;
        };
        if !session.connected || !session.lease_ok {
            self.notice = Some(TwinNotice::Speak(SpeakNotice::NotReady));
            return;
        }
        self.mode = TwinMode::Arming;
        self.notice = None;
        out.push(Effect::FetchWatermark {
            session_id: session.session_id.clone(),
            epoch: session.epoch,
        });
    }

    /// 排队的退回新稿（模式不变）。
    fn unqueue(&mut self) {
        for draft in &mut self.drafts {
            draft.queued = false;
        }
    }

    fn back_to_semi_auto(&mut self) {
        self.mode = TwinMode::SemiAuto;
        if let Some(session) = self.session.as_mut() {
            session.watermark = None;
        }
        self.unqueue();
    }

    /// 锁屏、断网、失去租约：立即静音并退回半自动。
    fn interrupt(&mut self, reason: CancelReasonDto, notice: TwinNotice, out: &mut Vec<Effect>) {
        let stopped = self.silence(reason, out);
        if stopped || self.mode != TwinMode::SemiAuto {
            self.notice = Some(notice);
        }
        self.back_to_semi_auto();
    }

    /// 停下正在说的一句：先本机静音、作废代次，再发网络取消。等播放层回报隔离完成再收尾。
    fn silence(&mut self, reason: CancelReasonDto, out: &mut Vec<Effect>) -> bool {
        let Some(utterance) = self
            .current
            .as_mut()
            .and_then(|c| c.utterance.as_mut())
            .filter(|u| u.stop.is_none())
        else {
            return false;
        };
        utterance.stop = Some(reason);
        out.push(Effect::SilenceNow {
            generation: utterance.generation,
        });
        out.push(Effect::Send(SpeechCommand::Cancel {
            utterance_id: utterance.utterance_id.clone(),
        }));
        true
    }

    /// 不等播放层回报、当场收尾（结束本场、设备不在、收尾）：本机静音并结束这一句。
    fn abort_now(
        &mut self,
        reason: CancelReasonDto,
        report: bool,
        now: Instant,
        out: &mut Vec<Effect>,
    ) {
        let Some(current) = self.current.as_ref() else {
            return;
        };
        let Some(utterance) = current.utterance.clone() else {
            return;
        };
        if utterance.stop.is_none() {
            out.push(Effect::SilenceNow {
                generation: utterance.generation,
            });
            out.push(Effect::Send(SpeechCommand::Cancel {
                utterance_id: utterance.utterance_id.clone(),
            }));
        }
        out.push(Effect::VoicingEnded {
            generation: utterance.generation,
        });
        let reason = utterance.stop.unwrap_or(reason);
        if report {
            let text = utterance.audible_at.map(|_| current.draft.text.clone());
            out.extend(self.receipt(
                ReceiptTypeDto::SpeechCancelled,
                Some((utterance.utterance_no, current.draft.origin)),
                &current.draft.draft_id,
                text,
                (Some(reason), None),
                now,
            ));
        }
        if let Some(mut current) = self.current.take() {
            current.draft.state = ended_state(reason);
            self.last = Some(current.draft);
        }
    }

    /// 本场到此为止（服务端结束、被接管、续租被拒）。`drain` = 还要向服务端确认排空（被请求接管）。
    fn close(&mut self, notice: TwinNotice, drain: bool, now: Instant, out: &mut Vec<Effect>) {
        // 旧场的回执服务端不再收（被请求接管时本场还在，照常报）。
        self.abort_now(CancelReasonDto::Network, drain, now, out);
        if drain {
            if let Some(session) = self.session.as_ref() {
                out.push(Effect::EndSession {
                    session_id: session.session_id.clone(),
                    epoch: session.epoch,
                });
            }
        }
        out.push(Effect::CloseLane);
        self.reset();
        self.notice = Some(notice);
    }

    /// 开说当前稿：仲裁 → 播放层开新代次 → 发正文（单段封口）。
    fn start_speaking(
        &mut self,
        action_id: String,
        utterance_id: String,
        now: Instant,
        out: &mut Vec<Effect>,
    ) -> bool {
        let problem = match self.session.as_ref() {
            None => return false,
            Some(s) if !s.connected => Some(TwinNotice::NetworkLost),
            Some(s) if !s.lease_ok => Some(TwinNotice::LeaseLost),
            Some(_) => match self.lane.as_ref().map(|l| l.state) {
                None => Some(TwinNotice::Speak(SpeakNotice::NotReady)),
                Some(LaneState::CapacityFull) => Some(TwinNotice::Speak(SpeakNotice::Busy)),
                Some(_) => None,
            },
        };
        let text_issue = self
            .current
            .as_ref()
            .and_then(|c| text_problem(&c.draft.text));
        if let Some(problem) = problem.or(text_issue.map(TwinNotice::Speak)) {
            self.notice = Some(problem);
            return false;
        }
        let (Some(session), Some(lane), Some(current)) = (
            self.session.as_mut(),
            self.lane.as_ref(),
            self.current.as_mut(),
        ) else {
            return false;
        };
        session.utterances += 1;
        if current.draft.draft_id.is_empty() {
            // 本地稿的稿 ID 由桌面生成（不经中转，服务端不要求它在中转里出现过）。
            current.draft.draft_id = format!("local-{utterance_id}");
        }
        let generation = self.next_generation;
        self.next_generation += 1;
        out.push(Effect::Arbitrate { generation });
        out.push(Effect::Playback(PlaybackCommand::Begin { generation }));
        out.push(Effect::Send(SpeechCommand::Speak {
            action_id,
            utterance_id: utterance_id.clone(),
            segment_no: 1,
            text: current.draft.text.clone(),
            is_final: true,
        }));
        current.draft.state = DraftState::Speaking;
        current.draft.queued = false;
        current.utterance = Some(Utterance {
            generation,
            utterance_no: session.utterances,
            utterance_id,
            take: (lane.voice.clone(), lane.speed),
            triggered_at: now,
            audible_at: None,
            heard: false,
            stop: None,
        });
        self.notice = None;
        self.last = None;
        true
    }

    /// 自动出队：当前槽空、没有一句在说或排空中、系统朗读不在播、租约连接会话都好。
    fn try_dequeue(&mut self, now: Instant, out: &mut Vec<Effect>) {
        let ready = self.mode == TwinMode::Auto
            && self.current.is_none()
            && !self.tts_playing
            && self.ids.is_some()
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.lease_ok && s.connected)
            && self
                .lane
                .as_ref()
                .is_some_and(|l| l.state != LaneState::CapacityFull);
        if !ready {
            return;
        }
        while let Some(index) = self
            .drafts
            .iter()
            .position(|d| d.queued && d.state == DraftState::Received)
        {
            if self.drafts[index].expires_at.is_some_and(|at| at <= now) {
                self.skip(index, now, out);
                continue;
            }
            let mut draft = self.drafts.remove(index);
            draft.state = DraftState::Editing;
            self.current = Some(Current {
                draft,
                utterance: None,
            });
            let Some((action_id, utterance_id)) = self.ids.take() else {
                return;
            };
            self.start_speaking(action_id, utterance_id, now, out);
            return;
        }
    }

    /// 排队中过期：回报跳过（只带稿 ID、原因与时刻）。
    fn skip(&mut self, index: usize, now: Instant, out: &mut Vec<Effect>) {
        let receipt = self.receipt(
            ReceiptTypeDto::DraftSkipped,
            None,
            &self.drafts[index].draft_id,
            None,
            (None, Some(SkipReasonDto::Expired)),
            now,
        );
        out.extend(receipt);
        let draft = &mut self.drafts[index];
        draft.state = DraftState::Skipped;
        draft.queued = false;
        draft.ended_at = Some(now);
    }

    fn on_lane_event(&mut self, epoch: u64, event: SpeechEvent, out: &mut Vec<Effect>) {
        let Some(lane) = self.lane.as_mut().filter(|l| l.epoch == epoch) else {
            return; // 旧会话的迟到事件。
        };
        match event {
            SpeechEvent::State(state) => {
                lane.state = state.into();
                if state == SpeakSessionState::CapacityFull {
                    let unheard = self.in_flight_any().is_some_and(|u| u.audible_at.is_none());
                    if unheard {
                        self.notice = Some(TwinNotice::Speak(SpeakNotice::Busy));
                        self.silence(CancelReasonDto::Error, out);
                    }
                }
            }
            SpeechEvent::Audio { utterance_id, pcm } => {
                if let Some(utterance) = self.in_flight(&utterance_id) {
                    utterance.heard |= !pcm.is_empty();
                    out.push(Effect::Playback(PlaybackCommand::Pcm {
                        generation: utterance.generation,
                        bytes: pcm,
                    }));
                }
            }
            SpeechEvent::Done { utterance_id, .. } => {
                if let Some(utterance) = self.in_flight(&utterance_id) {
                    out.push(Effect::Playback(PlaybackCommand::End {
                        generation: utterance.generation,
                    }));
                }
            }
            SpeechEvent::Cancelled { .. } => {}
            SpeechEvent::Error {
                code,
                utterance_id: Some(id),
            } => {
                if self.in_flight(&id).is_some() {
                    self.notice = Some(TwinNotice::Speak(notice_for(code)));
                    self.silence(CancelReasonDto::Error, out);
                }
                if code.revokes_entitlement() {
                    out.push(Effect::Revoke);
                }
            }
            SpeechEvent::Error {
                code,
                utterance_id: None,
            } => {
                // 会话级错误：本场的 Speak 会话结束。
                self.lane = None;
                self.silence(CancelReasonDto::Error, out);
                if code.revokes_entitlement() {
                    out.push(Effect::Revoke);
                } else {
                    if code == SpeakErrorCode::VoiceUnavailable {
                        out.push(Effect::RefreshVoices);
                    }
                    self.notice = Some(TwinNotice::Speak(notice_for(code)));
                }
            }
        }
    }

    fn in_flight_any(&self) -> Option<&Utterance> {
        self.current
            .as_ref()
            .and_then(|c| c.utterance.as_ref())
            .filter(|u| u.stop.is_none())
    }

    fn in_flight(&mut self, id: &str) -> Option<&mut Utterance> {
        self.current
            .as_mut()
            .and_then(|c| c.utterance.as_mut())
            .filter(|u| u.stop.is_none() && u.utterance_id == id)
    }

    fn on_playback(&mut self, event: PlaybackEvent, now: Instant, out: &mut Vec<Effect>) {
        match event {
            PlaybackEvent::Audible { generation, at } => {
                let Some(utterance) = self.utterance_mut(generation) else {
                    return;
                };
                if utterance.audible_at.is_some() {
                    return;
                }
                utterance.audible_at = Some(at);
                let utterance_no = utterance.utterance_no;
                if let Some(current) = self.current.as_ref() {
                    let receipt = self.receipt(
                        ReceiptTypeDto::SpeechStarted,
                        Some((utterance_no, current.draft.origin)),
                        &current.draft.draft_id,
                        Some(current.draft.text.clone()),
                        (None, None),
                        at,
                    );
                    out.extend(receipt);
                }
            }
            PlaybackEvent::Finished {
                generation,
                at,
                played,
            } => self.conclude(generation, Some(at), played.pcm, now, out),
            PlaybackEvent::Stopped { generation, played } => {
                self.conclude(generation, None, played.pcm, now, out);
            }
            PlaybackEvent::DeviceLost => {
                self.abort_now(CancelReasonDto::DeviceLost, true, now, out);
                self.notice = Some(TwinNotice::Speak(SpeakNotice::DeviceLost));
                self.back_to_semi_auto();
            }
            PlaybackEvent::Level(_) | PlaybackEvent::Rendered { .. } => {}
        }
    }

    /// 一句在设备上结束（播完 `finished_at` 有值，或停下后隔离完成）：回执、存记录、放下一句。
    fn conclude(
        &mut self,
        generation: u64,
        finished_at: Option<Instant>,
        pcm: Vec<i16>,
        now: Instant,
        out: &mut Vec<Effect>,
    ) {
        let matches = self.current.as_ref().is_some_and(|c| {
            c.utterance
                .as_ref()
                .is_some_and(|u| u.generation == generation)
        });
        if !matches {
            return;
        }
        let Some(mut current) = self.current.take() else {
            return;
        };
        let Some(utterance) = current.utterance.take() else {
            return;
        };
        out.push(Effect::VoicingEnded { generation });
        let heard = utterance.audible_at.is_some();
        // 停止与自然播完撞在一起时以播放层为准：它说播完了、且出过声，就是说完了。
        let (state, kind, reason, at) = match (finished_at, utterance.stop) {
            (Some(at), _) if heard => {
                (DraftState::Spoken, ReceiptTypeDto::SpeechFinished, None, at)
            }
            (Some(at), stop) => {
                // 句尾到了却没出过声：没能说出。
                let reason = stop.unwrap_or(CancelReasonDto::Error);
                if stop.is_none() {
                    self.notice = Some(TwinNotice::Speak(SpeakNotice::Failed));
                }
                (
                    ended_state(reason),
                    ReceiptTypeDto::SpeechCancelled,
                    Some(reason),
                    at,
                )
            }
            (None, stop) => {
                let reason = stop.unwrap_or(CancelReasonDto::Error);
                (
                    ended_state(reason),
                    ReceiptTypeDto::SpeechCancelled,
                    Some(reason),
                    now,
                )
            }
        };
        let text = heard.then(|| current.draft.text.clone());
        out.extend(self.receipt(
            kind,
            Some((utterance.utterance_no, current.draft.origin)),
            &current.draft.draft_id,
            text,
            (reason, None),
            at,
        ));
        if !pcm.is_empty() {
            let (voice, speed) = utterance.take;
            out.push(Effect::Synthesized(Take {
                voice,
                speed,
                text: current.draft.text.clone(),
                pcm,
                complete: state == DraftState::Spoken,
            }));
        }
        current.draft.state = state;
        self.last = Some(current.draft);
        self.try_dequeue(now, out);
    }

    fn on_tick(&mut self, now: Instant, out: &mut Vec<Effect>) {
        let lease_lapsed = self
            .session
            .as_ref()
            .is_some_and(|s| s.lease_ok && now >= s.lease_until);
        if lease_lapsed {
            if let Some(session) = self.session.as_mut() {
                session.lease_ok = false;
            }
            self.interrupt(CancelReasonDto::Network, TwinNotice::LeaseLost, out);
        }
        let late = self
            .in_flight_any()
            .is_some_and(|u| u.audible_at.is_none() && now >= u.triggered_at + SPEAK_DEADLINE);
        if late {
            self.notice = Some(TwinNotice::Late);
            self.silence(CancelReasonDto::Late, out);
        }
        // 编辑中的当前稿到期：淡出移除。
        if let Some(mut current) = self
            .current
            .take_if(|c| c.utterance.is_none() && c.draft.expires_at.is_some_and(|at| at <= now))
        {
            current.draft.state = DraftState::Expired;
            self.last = Some(current.draft);
        }
        for index in 0..self.drafts.len() {
            let draft = &mut self.drafts[index];
            if draft.state != DraftState::Received || draft.expires_at.is_none_or(|at| at > now) {
                continue;
            }
            if draft.queued {
                self.skip(index, now, out);
            } else {
                draft.state = DraftState::Expired;
                draft.ended_at = Some(now);
            }
        }
        self.drafts
            .retain(|d| d.ended_at.is_none_or(|at| now < at + ENDED_LINGER));
        self.try_dequeue(now, out);
    }
}

#[cfg(test)]
#[path = "twin_mode_tests.rs"]
mod tests;
