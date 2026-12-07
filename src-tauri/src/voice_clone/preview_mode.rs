//! 试听的状态机（TDD-18 §6.3 / §6.4 / §6.5 / §6.7）：纯逻辑，输入进、指令出。
//!
//! 输入是用户命令、Speak 会话事件、本机播放事件与时钟；输出是按顺序执行的 [`Effect`]（仲裁、
//! 本机静音、播放命令、发给会话的段与取消……）。IO 全在编排层（`voice_clone::preview_runtime`），
//! 这里只裁决「此刻该做什么、按什么顺序做」，便于用夹具钉住每一条时序约束：
//!
//! - **一条会话**：当前声线一条，`purpose = preview`；不对比、不显示时延（PRD-22-038、TDD-18 §6.7）。
//!   出声慢不取消——试听要听到结果；兜底只有会话的句超时（[`PreviewProblem::TimedOut`]）与句尾无样本
//!   （[`PreviewProblem::NoAudio`]）。
//! - **停止**：先本机静音、作废当前代次，再发网络取消——本机静音从不等网络确认。
//! - **免费重播**：正文、声线与语速与某条完整的历史相同时，编排层从「说过的话」取出那一句交进来
//!   （[`Input::PlayLocal`]），不走 Speak、不计量。合成的一句播完即交出完整音频，中途停下的交出已播出
//!   的部分并标为不完整（[`Effect::Synthesized`]），由编排层存进历史；一个样本也没播出的不存。
//! - **代次**：每句一个新代次；作废代次的 PCM、迟到的会话事件一律丢弃。

use std::time::{Duration, Instant};

use luna_audio::{PlaybackCommand, PlaybackEvent};
use luna_core::{SpeakErrorCode, SpeakSessionState, SpeechCommand, SpeechEvent};
use serde::Serialize;

/// 试听空闲多久关闭 Speak 会话（TDD-18 §6.3 的假设：10 分钟）。
pub const IDLE_CLOSE: Duration = Duration::from_secs(600);

/// 一句的字数上限（Unicode 标量，与服务端句长上限同口径，TDD-18 §3.6 的假设）。
pub const MAX_SENTENCE_CHARS: usize = 600;

/// 一条 Speak 会话此刻的连接状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum LaneState {
    /// 建连中。
    Preparing,
    /// 就绪。
    Ready,
    /// 重建中。
    Reconnecting,
    /// 服务繁忙（容量已满）。
    CapacityFull,
    /// 在会话池里排队等额度。
    Queued,
}

impl From<SpeakSessionState> for LaneState {
    fn from(state: SpeakSessionState) -> Self {
        match state {
            SpeakSessionState::Preparing => Self::Preparing,
            SpeakSessionState::Ready => Self::Ready,
            SpeakSessionState::Reconnecting => Self::Reconnecting,
            SpeakSessionState::CapacityFull => Self::CapacityFull,
        }
    }
}

/// 说话用的声线。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct VoiceRef {
    /// Lunarca 声线 ID。
    pub id: String,
    /// 显示名。
    pub label: String,
    /// 认不认语速（不认的握手一律按默认语速）。
    pub supports_speed: bool,
}

impl VoiceRef {
    /// 声线列表里的一条。
    #[must_use]
    pub fn of(voice: &luna_cloud::voice::VoiceDto) -> Self {
        Self {
            id: voice.id.clone(),
            label: voice.label.clone(),
            supports_speed: voice.supports_speed,
        }
    }
}

/// 一条会话的规格（编排层建好会话后交进来）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneSpec {
    /// 声线。
    pub voice: VoiceRef,
    /// 语速（握手时定下；设置改了，下一句之前就关旧建新）。
    pub speed: luna_core::SpeakSpeed,
    /// 会话代次：会话重建一次加一，旧会话的迟到事件据此丢弃。
    pub epoch: u64,
}

/// 最近一句没能出声的原因（不能停在「已就绪」什么都不发生）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PreviewProblem {
    /// 这一句结束了，却一个音频样本都没收到。
    NoAudio,
    /// 封口后等了太久没有任何回音（会话的句超时）。
    TimedOut,
}

/// 发声的提示（试听与会议分身共用，界面按它选文案）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SpeakNotice {
    /// 服务繁忙（容量已满）。
    Busy,
    /// 本应用的会话额度在排队（会话池忙）。
    SessionBusy,
    /// 指定的输出设备不在。
    DeviceUnavailable,
    /// 播放中输出设备失效。
    DeviceLost,
    /// 声音不可用（刷新声线列表）。
    VoiceUnavailable,
    /// 句子为空。
    TextEmpty,
    /// 句子太长。
    TextTooLong,
    /// 此刻不能发声（录制进行中）。
    Blocked,
    /// 还没有可用的声音或会话还没建好。
    NotReady,
    /// 字符额度用尽。
    QuotaExceeded,
    /// 本月支出上限已到。
    SpendCapReached,
    /// 服务端不认这个语速（越界或不合步长）。
    SpeedInvalid,
    /// 其余失败（上游失败、超时、网络）。
    Failed,
}

/// 编排层要按顺序执行的指令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// 发声仲裁（克隆声与系统朗读，TDD-18 §6.4 ⑤）：失败时编排层回送 [`Input::VoicingBlocked`]，
    /// 并跳过同一批里其后的指令。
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
    /// 交给 Speak 会话的命令。
    Send(SpeechCommand),
    /// 这一代发声结束（播完或停下），告诉发声仲裁者。
    VoicingEnded {
        /// 代次。
        generation: u64,
    },
    /// 空闲到期：关闭 Speak 会话。
    CloseLane,
    /// 撤权：收尾并重取权益。
    Revoke,
    /// 刷新声线列表。
    RefreshVoices,
    /// 合成的一句播完或被停下：实际播出的音频交给编排层存进历史。
    Synthesized {
        /// 声线。
        voice: VoiceRef,
        /// 语速。
        speed: luna_core::SpeakSpeed,
        /// 正文（只进本机历史，不进日志）。
        text: String,
        /// 实际播出的音频（24 kHz 单声道）。
        pcm: Vec<i16>,
        /// 是否完整播完（`false` = 中途停下，`pcm` 只是已播出的部分）。
        complete: bool,
    },
}

/// 状态机的输入。
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// 会话建好（替换旧会话）。
    LaneOpened(LaneSpec),
    /// 会话池排队中（还没拿到额度）。
    LaneQueued {
        /// 会话代次。
        epoch: u64,
    },
    /// 会话结束（Job 终态）。`busy` = 会话池等不到额度而放弃。
    LaneClosed {
        /// 会话代次。
        epoch: u64,
        /// 会话池忙。
        busy: bool,
    },
    /// 会话事件。
    Lane {
        /// 会话代次。
        epoch: u64,
        /// 事件。
        event: SpeechEvent,
    },
    /// 合成一句（发新请求）。
    Say {
        /// 正文。
        text: String,
        /// 动作 ID。
        action_id: String,
        /// 句 ID。
        utterance_id: String,
    },
    /// 播历史里的一句（不走 Speak、不计量；不需要会话）。
    PlayLocal {
        /// 音频（24 kHz 单声道）。
        pcm: Vec<i16>,
    },
    /// 停止。
    Stop,
    /// 仲裁者已经本机静音了这一代（系统朗读抢占、「停止说话」键）。
    Preempted {
        /// 代次。
        generation: u64,
    },
    /// 仲裁失败（录制进行中）。
    VoicingBlocked {
        /// 代次。
        generation: u64,
    },
    /// 播放事件。
    Playback(PlaybackEvent),
    /// 播放流打不开（指定设备不在）。
    PlaybackUnavailable,
    /// 锁屏或休眠。
    Locked,
    /// 收尾（停用、卸载、换账户、严格本地、撤权、离开试听）：清空一切。
    Teardown,
    /// 时钟。
    Tick,
}

/// 一句正在进行。
#[derive(Clone, Debug)]
struct Utterance {
    generation: u64,
    /// 合成的一句：声线与语速；`None` = 播历史里的。
    take: Option<(VoiceRef, luna_core::SpeakSpeed)>,
    utterance_id: String,
    text: String,
    /// 收到过这一句的音频（句尾到了却一帧都没有 = 没出声，要说出来）。
    heard: bool,
    /// 已本机静音、等播放层回报隔离完成。
    stopping: bool,
}

impl Utterance {
    /// 合成的一句结束：把实际播出的音频交给编排层存历史。历史里那句（`take` 为 `None`）不再存
    /// 一份；一个样本也没播出的不存。
    fn into_take(self, pcm: Vec<i16>, complete: bool, out: &mut Vec<Effect>) {
        let Some((voice, speed)) = self.take else {
            return;
        };
        if pcm.is_empty() {
            return;
        }
        out.push(Effect::Synthesized {
            voice,
            speed,
            text: self.text,
            pcm,
            complete,
        });
    }

    fn synthesized(&self) -> bool {
        self.take.is_some()
    }
}

#[derive(Clone, Debug)]
struct Lane {
    spec: LaneSpec,
    state: LaneState,
}

/// 试听的状态机。
#[derive(Debug, Default)]
pub struct PreviewMachine {
    lane: Option<Lane>,
    next_generation: u64,
    current: Option<Utterance>,
    problem: Option<PreviewProblem>,
    notice: Option<SpeakNotice>,
    last_activity: Option<Instant>,
}

fn pcm_bytes(pcm: &[i16]) -> Vec<u8> {
    pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Speak 的错误码 → 提示（试听与会议分身共用）。
pub(super) fn notice_for(code: SpeakErrorCode) -> SpeakNotice {
    match code {
        SpeakErrorCode::VoiceUnavailable => SpeakNotice::VoiceUnavailable,
        SpeakErrorCode::TextEmpty => SpeakNotice::TextEmpty,
        SpeakErrorCode::TextTooLong => SpeakNotice::TextTooLong,
        SpeakErrorCode::QuotaExceeded => SpeakNotice::QuotaExceeded,
        SpeakErrorCode::SpendCapReached => SpeakNotice::SpendCapReached,
        SpeakErrorCode::SpeedInvalid => SpeakNotice::SpeedInvalid,
        // 限流与会话池满一样，是「服务繁忙，稍后再试」。
        SpeakErrorCode::RateLimited => SpeakNotice::Busy,
        _ => SpeakNotice::Failed,
    }
}

impl PreviewMachine {
    /// 新建（空闲）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            next_generation: 1,
            ..Self::default()
        }
    }

    /// 会话状态（没有会话为 `None`）。
    #[must_use]
    pub fn lane_state(&self) -> Option<LaneState> {
        self.lane.as_ref().map(|lane| lane.state)
    }

    /// 会话规格。
    #[must_use]
    pub fn lane(&self) -> Option<&LaneSpec> {
        self.lane.as_ref().map(|lane| &lane.spec)
    }

    /// 正在播一句。
    #[must_use]
    pub fn speaking(&self) -> bool {
        self.current.is_some()
    }

    /// 正在播的是历史里的一句（不是刚合成的）。
    #[must_use]
    pub fn playing_local(&self) -> bool {
        self.current.as_ref().is_some_and(|u| !u.synthesized())
    }

    /// 最近一句没能出声的原因。
    #[must_use]
    pub fn problem(&self) -> Option<PreviewProblem> {
        self.problem
    }

    /// 当前提示。
    #[must_use]
    pub fn notice(&self) -> Option<SpeakNotice> {
        self.notice
    }

    /// 处理一个输入，返回按顺序执行的指令。
    pub fn handle(&mut self, input: Input, now: Instant) -> Vec<Effect> {
        let mut out = Vec::new();
        match input {
            Input::LaneOpened(spec) => {
                self.lane = Some(Lane {
                    spec,
                    state: LaneState::Preparing,
                });
                self.last_activity.get_or_insert(now);
            }
            Input::LaneQueued { epoch } => {
                if let Some(lane) = self.lane_mut(epoch) {
                    lane.state = LaneState::Queued;
                }
            }
            Input::LaneClosed { epoch, busy } => {
                if self.lane_mut(epoch).is_some() {
                    self.lane = None;
                    if busy {
                        self.notice = Some(SpeakNotice::SessionBusy);
                    }
                    self.abort_synthesis(&mut out);
                }
            }
            Input::Lane { epoch, event } => self.on_lane_event(epoch, event, &mut out),
            Input::Say {
                text,
                action_id,
                utterance_id,
            } => {
                if self.validate(&text) {
                    self.start_sentence(text, action_id, utterance_id, now, &mut out);
                }
            }
            Input::PlayLocal { pcm } => self.play_local(pcm, now, &mut out),
            Input::Stop | Input::Locked => self.stop(&mut out),
            Input::Preempted { generation } => {
                if let Some(current) = self.current.as_mut().filter(|u| u.generation == generation)
                {
                    // 仲裁者已经本机静音过了：这里只补网络取消。
                    if !current.stopping {
                        current.stopping = true;
                        if current.synthesized() {
                            out.push(Effect::Send(SpeechCommand::Cancel {
                                utterance_id: current.utterance_id.clone(),
                            }));
                        }
                    }
                }
            }
            Input::VoicingBlocked { generation } => {
                if self
                    .current
                    .as_ref()
                    .is_some_and(|u| u.generation == generation)
                {
                    self.current = None;
                    self.notice = Some(SpeakNotice::Blocked);
                }
            }
            Input::Playback(event) => self.on_playback(event, &mut out),
            Input::PlaybackUnavailable => {
                self.notice = Some(SpeakNotice::DeviceUnavailable);
                if let Some(current) = self.current.take() {
                    out.push(Effect::SilenceNow {
                        generation: current.generation,
                    });
                    if current.synthesized() {
                        out.push(Effect::Send(SpeechCommand::Cancel {
                            utterance_id: current.utterance_id,
                        }));
                    }
                    out.push(Effect::VoicingEnded {
                        generation: current.generation,
                    });
                }
            }
            Input::Teardown => {
                if let Some(current) = self.current.take() {
                    out.push(Effect::SilenceNow {
                        generation: current.generation,
                    });
                    out.push(Effect::VoicingEnded {
                        generation: current.generation,
                    });
                }
                let next_generation = self.next_generation;
                *self = Self {
                    next_generation,
                    ..Self::default()
                };
            }
            Input::Tick => self.on_tick(now, &mut out),
        }
        out
    }

    fn lane_mut(&mut self, epoch: u64) -> Option<&mut Lane> {
        self.lane.as_mut().filter(|lane| lane.spec.epoch == epoch)
    }

    fn validate(&mut self, text: &str) -> bool {
        if text.trim().is_empty() {
            self.notice = Some(SpeakNotice::TextEmpty);
            return false;
        }
        if text.chars().count() > MAX_SENTENCE_CHARS {
            self.notice = Some(SpeakNotice::TextTooLong);
            return false;
        }
        true
    }

    fn allocate_generation(&mut self) -> u64 {
        let generation = self.next_generation;
        self.next_generation += 1;
        generation
    }

    /// 开一句：仲裁 → 播放层开新代次 → 发正文（单段封口）。前一句还没结束时不开（上一句播完或取消
    /// 排空才允许下一句）。
    fn start_sentence(
        &mut self,
        text: String,
        action_id: String,
        utterance_id: String,
        now: Instant,
        out: &mut Vec<Effect>,
    ) {
        if self.current.is_some() {
            return;
        }
        let Some(lane) = self.lane.as_ref() else {
            self.notice = Some(SpeakNotice::NotReady);
            return;
        };
        if lane.state == LaneState::CapacityFull {
            self.notice = Some(SpeakNotice::Busy);
            return;
        }
        let take = Some((lane.spec.voice.clone(), lane.spec.speed));
        let generation = self.allocate_generation();
        self.notice = None;
        self.problem = None;
        self.last_activity = Some(now);
        out.push(Effect::Arbitrate { generation });
        out.push(Effect::Playback(PlaybackCommand::Begin { generation }));
        out.push(Effect::Send(SpeechCommand::Speak {
            action_id,
            utterance_id: utterance_id.clone(),
            segment_no: 1,
            text: text.clone(),
            is_final: true,
        }));
        self.current = Some(Utterance {
            generation,
            take,
            utterance_id,
            text,
            heard: false,
            stopping: false,
        });
    }

    /// 播历史里的一句：同样仲裁、同样走播放层（设备、锁屏、停止、录音混入照旧），只是不发 Speak。
    fn play_local(&mut self, pcm: Vec<i16>, now: Instant, out: &mut Vec<Effect>) {
        if self.current.is_some() {
            return;
        }
        let generation = self.allocate_generation();
        self.notice = None;
        self.problem = None;
        self.last_activity = Some(now);
        out.push(Effect::Arbitrate { generation });
        out.push(Effect::Playback(PlaybackCommand::Begin { generation }));
        out.push(Effect::Playback(PlaybackCommand::Pcm {
            generation,
            bytes: pcm_bytes(&pcm),
        }));
        out.push(Effect::Playback(PlaybackCommand::End { generation }));
        self.current = Some(Utterance {
            generation,
            take: None,
            utterance_id: String::new(),
            text: String::new(),
            heard: false,
            stopping: false,
        });
    }

    /// 停止：先本机静音、作废代次，再发网络取消。
    fn stop(&mut self, out: &mut Vec<Effect>) {
        let Some(current) = self.current.as_mut() else {
            return;
        };
        if current.stopping {
            return;
        }
        current.stopping = true;
        out.push(Effect::SilenceNow {
            generation: current.generation,
        });
        if current.synthesized() {
            out.push(Effect::Send(SpeechCommand::Cancel {
                utterance_id: current.utterance_id.clone(),
            }));
        }
    }

    /// 会话没了：在它上面合成的一句停下。
    fn abort_synthesis(&mut self, out: &mut Vec<Effect>) {
        if let Some(current) = self
            .current
            .as_mut()
            .filter(|u| u.synthesized() && !u.stopping)
        {
            current.stopping = true;
            out.push(Effect::SilenceNow {
                generation: current.generation,
            });
        }
    }

    fn on_lane_event(&mut self, epoch: u64, event: SpeechEvent, out: &mut Vec<Effect>) {
        if self.lane_mut(epoch).is_none() {
            return; // 旧会话的迟到事件。
        }
        match event {
            SpeechEvent::State(state) => {
                if let Some(lane) = self.lane_mut(epoch) {
                    lane.state = state.into();
                }
                // 服务端报容量已满：立即提示并取消这一句。
                if state == SpeakSessionState::CapacityFull
                    && self
                        .current
                        .as_ref()
                        .is_some_and(|u| u.synthesized() && !u.stopping && !u.heard)
                {
                    self.notice = Some(SpeakNotice::Busy);
                    self.stop(out);
                }
            }
            SpeechEvent::Audio { utterance_id, pcm } => {
                if let Some(current) = in_flight(self.current.as_mut(), &utterance_id) {
                    current.heard |= !pcm.is_empty();
                    out.push(Effect::Playback(PlaybackCommand::Pcm {
                        generation: current.generation,
                        bytes: pcm,
                    }));
                }
            }
            SpeechEvent::Done { utterance_id, .. } => {
                if let Some(current) = in_flight(self.current.as_mut(), &utterance_id) {
                    let generation = current.generation;
                    if !current.heard {
                        // 句尾到了却一帧音频都没有：照常收尾，但说清楚。
                        self.problem = Some(PreviewProblem::NoAudio);
                    }
                    out.push(Effect::Playback(PlaybackCommand::End { generation }));
                }
            }
            SpeechEvent::Cancelled { .. } => {}
            SpeechEvent::Error {
                code,
                utterance_id: Some(id),
            } => {
                if in_flight(self.current.as_mut(), &id).is_some() {
                    if code == SpeakErrorCode::UpstreamTimeout {
                        self.problem = Some(PreviewProblem::TimedOut);
                    } else {
                        self.notice = Some(notice_for(code));
                    }
                    self.stop(out);
                }
                // 撤权码不论从哪一路来都撤权（TDD-18 §6.1）：服务端在段预留时发现能力被收回或账户
                // 冻结，是以句级错误下发的。
                if code.revokes_entitlement() {
                    out.push(Effect::Revoke);
                }
            }
            SpeechEvent::Error {
                code,
                utterance_id: None,
            } => {
                // 会话级错误：会话结束。
                self.lane = None;
                self.abort_synthesis(out);
                if code.revokes_entitlement() {
                    out.push(Effect::Revoke);
                } else if code == SpeakErrorCode::VoiceUnavailable {
                    self.notice = Some(SpeakNotice::VoiceUnavailable);
                    out.push(Effect::RefreshVoices);
                } else {
                    self.notice = Some(notice_for(code));
                }
            }
        }
    }

    fn on_playback(&mut self, event: PlaybackEvent, out: &mut Vec<Effect>) {
        match event {
            PlaybackEvent::Finished {
                generation, played, ..
            } => {
                let Some(current) = self.current.take_if(|u| u.generation == generation) else {
                    return;
                };
                out.push(Effect::VoicingEnded { generation });
                // 停止与自然播完撞在一起时以播放层为准——它说播完了，就是整句。
                current.into_take(played.pcm, true, out);
            }
            PlaybackEvent::Stopped { generation, played } => {
                let Some(current) = self.current.take_if(|u| u.generation == generation) else {
                    return;
                };
                out.push(Effect::VoicingEnded { generation });
                // 中途停下（停止键、系统朗读抢占、锁屏）：只存已播出的部分，标为不完整。
                current.into_take(played.pcm, false, out);
            }
            PlaybackEvent::DeviceLost => {
                self.notice = Some(SpeakNotice::DeviceLost);
                if let Some(current) = self.current.take() {
                    if current.synthesized() && !current.stopping {
                        out.push(Effect::Send(SpeechCommand::Cancel {
                            utterance_id: current.utterance_id,
                        }));
                    }
                    out.push(Effect::VoicingEnded {
                        generation: current.generation,
                    });
                }
            }
            // 出声时刻不显示（不做时延）；已播出前缀逐块交给录音本人轨，由编排层分流。
            PlaybackEvent::Audible { .. }
            | PlaybackEvent::Level(_)
            | PlaybackEvent::Rendered { .. } => {}
        }
    }

    fn on_tick(&mut self, now: Instant, out: &mut Vec<Effect>) {
        let idle = self.current.is_none()
            && self.lane.is_some()
            && self
                .last_activity
                .is_some_and(|at| now.saturating_duration_since(at) >= IDLE_CLOSE);
        if idle {
            self.lane = None;
            self.last_activity = None;
            out.push(Effect::CloseLane);
        }
    }
}

/// 这一句还在途（合成的、没被停下）。
fn in_flight<'a>(current: Option<&'a mut Utterance>, id: &str) -> Option<&'a mut Utterance> {
    current.filter(|u| u.synthesized() && !u.stopping && u.utterance_id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use luna_audio::PlayedPrefix;

    fn voice() -> VoiceRef {
        VoiceRef {
            id: "v1".into(),
            label: "Me".into(),
            supports_speed: true,
        }
    }

    fn lane(epoch: u64) -> Input {
        Input::LaneOpened(LaneSpec {
            voice: voice(),
            speed: luna_core::SpeakSpeed::DEFAULT,
            epoch,
        })
    }

    fn ready(epoch: u64) -> Input {
        Input::Lane {
            epoch,
            event: SpeechEvent::State(SpeakSessionState::Ready),
        }
    }

    fn event(event: SpeechEvent) -> Input {
        Input::Lane { epoch: 1, event }
    }

    fn say(text: &str) -> Input {
        Input::Say {
            text: text.into(),
            action_id: "act".into(),
            utterance_id: "u1".into(),
        }
    }

    fn machine_with_lane(now: Instant) -> PreviewMachine {
        let mut m = PreviewMachine::new();
        m.handle(lane(1), now);
        m.handle(ready(1), now);
        m
    }

    fn prefix(n: usize) -> PlayedPrefix {
        PlayedPrefix {
            pcm: vec![100; n],
            started_at: None,
        }
    }

    fn sends(effects: &[Effect]) -> Vec<&SpeechCommand> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::Send(command) => Some(command),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn without_a_lane_nothing_is_sent_and_it_says_not_ready() {
        let t = Instant::now();
        let mut none = PreviewMachine::new();
        assert!(sends(&none.handle(say("Nobody."), t)).is_empty());
        assert_eq!(none.notice(), Some(SpeakNotice::NotReady));
        assert!(!none.speaking());
    }

    /// 历史里的一句：不走 Speak、不需要会话；照样仲裁、照样走播放层，播完不再存一份。
    #[test]
    fn a_stored_take_plays_locally_without_a_request() {
        let t = Instant::now();
        let mut m = PreviewMachine::new();
        let effects = m.handle(Input::PlayLocal { pcm: vec![100; 48] }, t);
        assert!(sends(&effects).is_empty(), "零请求");
        assert_eq!(effects[0], Effect::Arbitrate { generation: 1 });
        assert!(effects.contains(&Effect::Playback(PlaybackCommand::Pcm {
            generation: 1,
            bytes: pcm_bytes(&[100; 48])
        })));
        assert!(m.speaking() && m.playing_local());
        let done = m.handle(
            Input::Playback(PlaybackEvent::Finished {
                generation: 1,
                at: t,
                played: prefix(48),
            }),
            t,
        );
        assert_eq!(done, vec![Effect::VoicingEnded { generation: 1 }]);
        // 停历史里的一句：只本机静音，不发网络取消。
        m.handle(Input::PlayLocal { pcm: vec![1; 4] }, t);
        assert_eq!(
            m.handle(Input::Stop, t),
            vec![Effect::SilenceNow { generation: 2 }]
        );
    }

    /// 合成的一句播完交出整句；停下的一句交出已播出的部分、标为不完整；没播出声的不交。
    #[test]
    fn a_stopped_synthesis_hands_over_only_what_was_heard() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        m.handle(say("Keep me."), t);
        let finished = m.handle(
            Input::Playback(PlaybackEvent::Finished {
                generation: 1,
                at: t,
                played: prefix(48),
            }),
            t,
        );
        assert!(finished.iter().any(|e| matches!(
            e,
            Effect::Synthesized { voice, text, pcm, complete: true, .. }
                if voice.id == "v1" && text == "Keep me." && pcm.len() == 48
        )));

        let mut stopped = machine_with_lane(t);
        stopped.handle(say("Half of me."), t);
        stopped.handle(Input::Stop, t);
        let ended = stopped.handle(
            Input::Playback(PlaybackEvent::Stopped {
                generation: 1,
                played: prefix(24),
            }),
            t,
        );
        assert_eq!(ended[0], Effect::VoicingEnded { generation: 1 });
        assert!(ended.iter().any(|e| matches!(
            e,
            Effect::Synthesized { text, pcm, complete: false, .. }
                if text == "Half of me." && pcm.len() == 24
        )));

        let mut silent = machine_with_lane(t);
        silent.handle(say("Never heard."), t);
        silent.handle(Input::Stop, t);
        let nothing = silent.handle(
            Input::Playback(PlaybackEvent::Stopped {
                generation: 1,
                played: prefix(0),
            }),
            t,
        );
        assert_eq!(
            nothing,
            vec![Effect::VoicingEnded { generation: 1 }],
            "一个样本也没播出：不存"
        );
    }

    #[test]
    fn a_sentence_arbitrates_then_opens_playback_then_sends_one_final_segment() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        let effects = m.handle(say("Hello there."), t);
        assert_eq!(effects[0], Effect::Arbitrate { generation: 1 });
        assert_eq!(
            effects[1],
            Effect::Playback(PlaybackCommand::Begin { generation: 1 })
        );
        assert!(matches!(
            &effects[2],
            Effect::Send(SpeechCommand::Speak { segment_no: 1, is_final: true, text, .. })
                if text == "Hello there."
        ));
        assert!(
            m.handle(say("Not yet."), t).is_empty(),
            "上一句没结束不开下一句"
        );
        let audio = m.handle(
            event(SpeechEvent::Audio {
                utterance_id: "u1".into(),
                pcm: vec![1, 2],
            }),
            t,
        );
        assert_eq!(
            audio,
            vec![Effect::Playback(PlaybackCommand::Pcm {
                generation: 1,
                bytes: vec![1, 2]
            })]
        );
    }

    /// 试听不取消（PRD-22-038、TDD-18 §6.4 ④）：很久才出声照样播完。
    #[test]
    fn a_slow_sentence_still_plays_through() {
        let t = Instant::now();
        let later = t + Duration::from_secs(5);
        let mut m = machine_with_lane(t);
        m.handle(say("Hi."), t);
        assert!(m.handle(Input::Tick, later).is_empty(), "无声也不取消");
        let audio = m.handle(
            event(SpeechEvent::Audio {
                utterance_id: "u1".into(),
                pcm: vec![9],
            }),
            later,
        );
        assert!(matches!(
            audio[..],
            [Effect::Playback(PlaybackCommand::Pcm { generation: 1, .. })]
        ));
        let done = m.handle(
            event(SpeechEvent::Done {
                utterance_id: "u1".into(),
                characters: 3,
            }),
            later,
        );
        assert_eq!(
            done,
            vec![Effect::Playback(PlaybackCommand::End { generation: 1 })]
        );
        assert_eq!(m.problem(), None, "慢不算问题");
    }

    /// 停止先本机静音，再发网络取消；网络取消确认迟到不影响本机已经静音。
    #[test]
    fn stop_silences_locally_before_any_network_cancel() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        m.handle(say("Stop me."), t);
        assert_eq!(
            m.handle(Input::Stop, t),
            vec![
                Effect::SilenceNow { generation: 1 },
                Effect::Send(SpeechCommand::Cancel {
                    utterance_id: "u1".into()
                })
            ]
        );
        let late = m.handle(
            event(SpeechEvent::Audio {
                utterance_id: "u1".into(),
                pcm: vec![5],
            }),
            t + Duration::from_secs(2),
        );
        assert!(late.is_empty());
    }

    /// 收尾（停用、撤权、离开）之后，旧会话与旧代次的迟到帧一律无效；代次不复用。
    #[test]
    fn after_teardown_late_frames_are_ignored() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        m.handle(say("Bye."), t);
        assert_eq!(
            m.handle(Input::Teardown, t),
            vec![
                Effect::SilenceNow { generation: 1 },
                Effect::VoicingEnded { generation: 1 }
            ]
        );
        assert!(m
            .handle(
                event(SpeechEvent::Audio {
                    utterance_id: "u1".into(),
                    pcm: vec![7],
                }),
                t,
            )
            .is_empty());
        m.handle(lane(2), t);
        assert_eq!(
            m.handle(say("Hi."), t)[0],
            Effect::Arbitrate { generation: 2 }
        );
    }

    #[test]
    fn a_revoking_code_at_sentence_level_still_revokes() {
        for code in [
            SpeakErrorCode::CapabilityNotAllowed,
            SpeakErrorCode::AccountFrozen,
        ] {
            let t = Instant::now();
            let mut m = machine_with_lane(t);
            m.handle(say("Hi."), t);
            let effects = m.handle(
                event(SpeechEvent::Error {
                    code,
                    utterance_id: Some("u1".into()),
                }),
                t,
            );
            assert!(effects.contains(&Effect::Revoke), "{code:?} 句级也撤权");
            assert_eq!(effects[0], Effect::SilenceNow { generation: 1 });
        }
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        m.handle(say("Hi."), t);
        let effects = m.handle(
            event(SpeechEvent::Error {
                code: SpeakErrorCode::TextTooLong,
                utterance_id: Some("u1".into()),
            }),
            t,
        );
        assert!(!effects.contains(&Effect::Revoke));
    }

    #[test]
    fn capacity_full_cancels_immediately_and_session_errors_route_correctly() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        m.handle(say("Busy?"), t);
        let effects = m.handle(
            event(SpeechEvent::State(SpeakSessionState::CapacityFull)),
            t,
        );
        assert_eq!(effects[0], Effect::SilenceNow { generation: 1 });
        assert_eq!(m.notice(), Some(SpeakNotice::Busy));

        let mut revoked = machine_with_lane(t);
        let effects = revoked.handle(
            event(SpeechEvent::Error {
                code: SpeakErrorCode::CapabilityNotAllowed,
                utterance_id: None,
            }),
            t,
        );
        assert!(effects.contains(&Effect::Revoke));
        assert_eq!(revoked.lane_state(), None);

        let mut unavailable = machine_with_lane(t);
        let effects = unavailable.handle(
            event(SpeechEvent::Error {
                code: SpeakErrorCode::VoiceUnavailable,
                utterance_id: None,
            }),
            t,
        );
        assert_eq!(effects, vec![Effect::RefreshVoices]);
        assert_eq!(unavailable.lane_state(), None);
        assert_eq!(unavailable.notice(), Some(SpeakNotice::VoiceUnavailable));

        let mut speed = machine_with_lane(t);
        speed.handle(
            event(SpeechEvent::Error {
                code: SpeakErrorCode::SpeedInvalid,
                utterance_id: None,
            }),
            t,
        );
        assert_eq!(speed.notice(), Some(SpeakNotice::SpeedInvalid));
        assert_eq!(speed.lane_state(), None, "握手被拒 = 会话结束");
    }

    #[test]
    fn idle_sessions_close_after_ten_minutes_and_text_is_validated() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        assert!(m
            .handle(Input::Tick, t + Duration::from_secs(599))
            .is_empty());
        assert_eq!(
            m.handle(Input::Tick, t + IDLE_CLOSE),
            vec![Effect::CloseLane]
        );
        assert_eq!(m.lane_state(), None);

        let mut v = machine_with_lane(t);
        assert!(v.handle(say("   "), t).is_empty());
        assert_eq!(v.notice(), Some(SpeakNotice::TextEmpty));
        assert!(v
            .handle(say(&"a".repeat(MAX_SENTENCE_CHARS + 1)), t)
            .is_empty());
        assert_eq!(v.notice(), Some(SpeakNotice::TextTooLong));
    }

    /// 句尾到了却一帧音频都没有：照常收尾并说清楚，下一句开始即清掉；句超时同样标出。
    #[test]
    fn a_sentence_without_audio_or_with_a_timeout_says_so() {
        let t = Instant::now();
        let mut m = machine_with_lane(t);
        m.handle(say("Silent?"), t);
        let done = m.handle(
            event(SpeechEvent::Done {
                utterance_id: "u1".into(),
                characters: 7,
            }),
            t,
        );
        assert_eq!(
            done,
            vec![Effect::Playback(PlaybackCommand::End { generation: 1 })]
        );
        assert_eq!(m.problem(), Some(PreviewProblem::NoAudio));
        let finished = m.handle(
            Input::Playback(PlaybackEvent::Finished {
                generation: 1,
                at: t,
                played: prefix(0),
            }),
            t,
        );
        assert_eq!(finished, vec![Effect::VoicingEnded { generation: 1 }]);
        m.handle(say("Again."), t);
        assert_eq!(m.problem(), None);

        let mut late = machine_with_lane(t);
        late.handle(say("Anyone?"), t);
        let effects = late.handle(
            event(SpeechEvent::Error {
                code: SpeakErrorCode::UpstreamTimeout,
                utterance_id: Some("u1".into()),
            }),
            t,
        );
        assert_eq!(effects[0], Effect::SilenceNow { generation: 1 });
        assert_eq!(late.problem(), Some(PreviewProblem::TimedOut));
        assert_eq!(late.notice(), None);
    }
}
