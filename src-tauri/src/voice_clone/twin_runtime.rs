//! 会议分身的编排（IO 一侧，TDD-18 §5.2–§5.5 / §6.8）。
//!
//! 一条编排线程独占 [`TwinMachine`]：IPC 命令、订阅事件、续租与回执的结果、Speak 会话事件、本机
//! 播放事件与时钟都经同一个通道进来，状态机裁决后按顺序执行 [`Effect`]。状态以低频快照
//! （`voice_clone://twin`）交给前端（ADR-003）。播放、仲裁、合成记录与本人轨混入与试听共用
//! [`super::speak_io`]。
//!
//! - **开场**：准入表（训练录音、语音对话中不能开场；试听开着即关它的会话）→ 取本账户的当前声音
//!   → `POST /twin/sessions`。已有本场回 409 与接管提示，用户确认后携旧场标识接管。租约期限按请求
//!   发出时的单调时钟加租期保守计算。
//! - **本场期间**：一个后台任务订阅设备事件流（断了按退避重连，重连先回快照）；一个后台任务按租期的
//!   三分之一续租；回执与退场经同一条顺序队列上报——回执在本场有效期间按幂等键重试，不阻塞本机停止；
//!   退场排在最后一条回执之后。Speak 会话随本场建立，断了按退避重建。
//! - **结束**：用户结束或被请求接管时先本机静音、报完回执再退场确认排空；服务端结束、续租被拒或收尾
//!   时直接作废，未报的回执不再补。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use luna_audio::PlaybackEvent;
use luna_cloud::error::CloudError;
use luna_cloud::twin::{TwinEndReasonDto, TwinEventDto, TwinOpening, TwinReceiptDto};
use luna_core::SpeakPurpose;
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use super::connect::ConnectCard;
use super::history::{NewTake, TakeSource};
use super::preview_mode::VoiceRef;
use super::speak_io::{
    output_devices, LaneSignal, OutputDeviceDto, RecordingMixDto, SpeakIo, SpeakLane,
};
use super::speech_owner::Voicing;
use super::twin_mode::{Effect, EndCause, Input, Receipt, TwinMachine, TwinMachineView};
use super::{CloneOwner, SilenceCause, VoiceCloneRuntime};

/// 有一句在说时的节拍（2 秒截止、回执时刻与快照按它推进）。
const TICK: Duration = Duration::from_millis(50);

/// 本场进行中、没有一句在说时的节拍（到期倒计时、租约期限与系统朗读状态）。
const ACTIVE_IDLE_TICK: Duration = Duration::from_millis(500);

/// 订阅流多久没有任何字节就当断了（服务端心跳不超过 15 秒一次）。
const STREAM_IDLE: Duration = Duration::from_secs(30);

/// 订阅与 Speak 会话重连的退避上限。
const RECONNECT_MAX: Duration = Duration::from_secs(10);

/// 回执重试的退避上限。
const RECEIPT_RETRY_MAX: Duration = Duration::from_secs(5);

/// IPC 命令等编排线程回话的上限。
const REPLY_WAIT: Duration = Duration::from_secs(3);

/// 编排线程下一次醒来的间隔：有一句在说 [`TICK`]；本场进行中 [`ACTIVE_IDLE_TICK`]；没有本场就
/// 只等消息（`None`）。
#[must_use]
pub fn tick_interval(active: bool, speaking: bool) -> Option<Duration> {
    if speaking {
        Some(TICK)
    } else if active {
        Some(ACTIVE_IDLE_TICK)
    } else {
        None
    }
}

/// 本场所处的阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TwinPhase {
    /// 没有本场。
    Idle,
    /// 正在开场（含接管时等旧设备排空）。
    Opening,
    /// 本场进行中。
    Active,
}

/// 开场没成的原因（界面按它选文案）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum TwinOpenProblem {
    /// 还没有声音（先录制）。
    NoVoice,
    /// 当前声音此刻不能说话（停用、待重新录制或还没就绪）。
    VoiceUnavailable,
    /// 本账户已有本场（另一台设备或本机上一次）：确认后可接管。
    SessionActive,
    /// 服务端此刻不提供会议分身。
    Unavailable,
    /// 准入表拒绝（训练录音或语音对话进行中）。
    Blocked,
    /// 其余失败（网络、服务端错误）。
    Failed,
}

/// 会议分身快照——命令返回值与 `voice_clone://twin` 事件负载（低频）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "voice_clone://twin")]
pub struct TwinSnapshot {
    /// 阶段。
    pub phase: TwinPhase,
    /// 本场的草稿、模式与提示。
    pub session: TwinMachineView,
    /// 开场没成的原因。
    pub problem: Option<TwinOpenProblem>,
    /// 输出设备设置（空串 = 跟随系统默认）。
    pub output_device: String,
    /// 可选的输出设备。
    pub output_devices: Vec<OutputDeviceDto>,
    /// 会议录音进行中时克隆声与本人轨的关系。
    pub recording_mix: Option<RecordingMixDto>,
    /// 浮窗此刻显示着（本场开始时出现，可收起、可再叫出）。
    pub panel: bool,
    /// 本账户在这台设备上第一次开场：提示一次可以先说一句披露（PRD-22-053）；填入当前稿或跳过后消失。
    pub disclosure_tip: Option<String>,
    /// 「连接你的助手」卡片（卡片可见或本场中才取；还没取到为 `None`）。
    pub connect: Option<ConnectCard>,
}

impl TwinSnapshot {
    fn idle() -> Self {
        Self {
            phase: TwinPhase::Idle,
            session: TwinMachineView::default(),
            problem: None,
            output_device: String::new(),
            output_devices: Vec::new(),
            recording_mix: None,
            panel: false,
            disclosure_tip: None,
            connect: None,
        }
    }
}

/// 本账户在这台设备上第一次开场的提示已出过（按账户存的已读告知键）。
const DISCLOSURE_TIP_NOTICE: &str = "twin_disclosure_tip";

/// 预置披露句的后端文案键（常用句的第一条与第一次开场的提示同一句）。
pub const DISCLOSURE_PHRASE_KEY: &str = "voice-clone-disclosure-phrase";

/// 开场请求的结果。
enum Opened {
    Granted {
        voice: VoiceRef,
        grant: luna_cloud::twin::TwinGrantDto,
        sent_at: Instant,
    },
    Conflict {
        session_id: String,
    },
    Problem(TwinOpenProblem),
}

/// 交给编排线程的消息。
enum Msg {
    Input(Input),
    Open {
        takeover: bool,
    },
    OpenResult(Opened),
    Speak,
    /// 填入一句（常用句）：只在当前槽空时生效，不出声。
    Fill(String),
    /// 第一次开场的披露提示：`fill` = 填进当前稿（不出声，用户改后自己说出），否则跳过。
    Disclosure {
        fill: bool,
    },
    /// 「连接你的助手」卡片可见与否。
    ConnectWatch(bool),
    /// 取到了「已连接的应用」。
    Connected(luna_cloud::connected_apps::ConnectedAppsDto),
    Refresh,
    /// 叫出（`true`）或收起浮窗；没有本场时不出现。
    Panel(bool),
    /// 订阅流上的一个事件（`epoch` 不是当前本场的一律丢弃）。
    Net {
        epoch: u64,
        event: TwinEventDto,
    },
    /// 订阅流断了（后台任务随即重连）。
    StreamLost {
        epoch: u64,
    },
    Teardown,
    Sync(Sender<()>),
}

/// 回执队列上的一项：回执，或排在最后的退场。
enum Outbound {
    Receipt(Box<TwinReceiptDto>),
    End,
}

/// 本场的本机句柄。
struct SessionCtx {
    session_id: String,
    epoch: u64,
    voice: VoiceRef,
    /// 停掉订阅与续租任务。
    stop: tokio::sync::watch::Sender<bool>,
    /// 回执与退场的顺序队列。
    outbound: tokio::sync::mpsc::UnboundedSender<Outbound>,
    /// 置位 = 本场已作废，队列里没报出去的回执不再重试。
    abandon: Arc<AtomicBool>,
    /// 本机此刻是自动（续租据此带回出声方式）。
    auto: Arc<AtomicBool>,
    /// 退场已排进队列（报完回执再退场）。
    ending: bool,
    /// 单调时刻 → UTC 的锚（回执的设备播放边界换算成墙钟）。
    anchor: (Instant, chrono::DateTime<chrono::Utc>),
    /// Speak 会话下一次可以重建的时刻（退避）。
    lane_retry_at: Instant,
    lane_backoff: Duration,
}

impl SessionCtx {
    fn utc(&self, at: Instant) -> String {
        let (origin, utc) = self.anchor;
        let shifted = if at >= origin {
            chrono::Duration::from_std(at - origin).map(|d| utc + d)
        } else {
            chrono::Duration::from_std(origin - at).map(|d| utc - d)
        };
        shifted
            .unwrap_or(utc)
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    }

    fn receipt_dto(&self, receipt: Receipt) -> TwinReceiptDto {
        TwinReceiptDto {
            at: self.utc(receipt.at),
            session_id: receipt.session_id,
            epoch: receipt.epoch,
            kind: receipt.kind,
            utterance_no: receipt.utterance_no,
            draft_id: receipt.draft_id,
            origin: receipt.origin,
            text: receipt.text,
            cancel_reason: receipt.cancel_reason,
            skip_reason: receipt.skip_reason,
        }
    }
}

/// 会议分身控制器（Tauri 托管状态）。编排线程第一次用到时才起。
pub struct TwinController {
    tx: Mutex<Option<Sender<Msg>>>,
    snapshot: Arc<Mutex<TwinSnapshot>>,
}

impl Default for TwinController {
    fn default() -> Self {
        Self::new()
    }
}

impl TwinController {
    /// 新建（编排线程未起）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            snapshot: Arc::new(Mutex::new(TwinSnapshot::idle())),
        }
    }

    fn sender(&self, app: &AppHandle) -> Sender<Msg> {
        let mut slot = self
            .tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(tx) = slot.as_ref() {
            return tx.clone();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let orch = Orchestrator::new(app.clone(), tx.clone(), Arc::clone(&self.snapshot));
        let _ = std::thread::Builder::new()
            .name("luna-voice-clone-twin".into())
            .spawn(move || orch.run(&rx));
        *slot = Some(tx.clone());
        tx
    }

    /// 投一条消息并等编排线程处理完再取快照（只在主线程之外调用，理由同试听）。
    fn post(&self, app: &AppHandle, msg: Msg) -> TwinSnapshot {
        let tx = self.sender(app);
        let _ = tx.send(msg);
        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
        let _ = tx.send(Msg::Sync(reply_tx));
        let _ = reply_rx.recv_timeout(REPLY_WAIT);
        self.snapshot()
    }

    fn notify(&self, msg: Msg) {
        if let Some(tx) = self
            .tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _ = tx.send(msg);
        }
    }

    /// 当前快照。
    #[must_use]
    pub fn snapshot(&self) -> TwinSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// 刷新快照（设备列表、录音状态）。
    pub fn refresh(&self, app: &AppHandle) -> TwinSnapshot {
        self.post(app, Msg::Refresh)
    }

    /// 开场；`takeover` = 用户已确认接管上一次提示的本场。
    pub fn open(&self, app: &AppHandle, takeover: bool) -> TwinSnapshot {
        self.post(app, Msg::Open { takeover })
    }

    /// 喂一个用户命令（选稿、改稿、舍弃、停止、切自动、结束）。
    pub fn command(&self, app: &AppHandle, input: Input) -> TwinSnapshot {
        self.post(app, Msg::Input(input))
    }

    /// 说出当前稿。
    pub fn speak(&self, app: &AppHandle) -> TwinSnapshot {
        self.post(app, Msg::Speak)
    }

    /// 叫出或收起浮窗。
    pub fn set_panel(&self, app: &AppHandle, visible: bool) -> TwinSnapshot {
        self.post(app, Msg::Panel(visible))
    }

    /// 填入一句常用句（不出声）。
    pub fn fill(&self, app: &AppHandle, text: String) -> TwinSnapshot {
        self.post(app, Msg::Fill(text))
    }

    /// 第一次开场的披露提示：填进当前稿（不出声）或跳过。
    pub fn disclosure(&self, app: &AppHandle, fill: bool) -> TwinSnapshot {
        self.post(app, Msg::Disclosure { fill })
    }

    /// 「连接你的助手」卡片可见与否（可见时按周期取列表）。
    pub fn watch_connect(&self, app: &AppHandle, visible: bool) -> TwinSnapshot {
        self.post(app, Msg::ConnectWatch(visible))
    }

    /// 锁屏或休眠。
    pub fn on_locked(&self) {
        self.notify(Msg::Input(Input::Locked));
    }

    /// 应用收尾（停用、卸载、换账户、严格本地、撤权）。
    pub fn on_teardown(&self) {
        self.notify(Msg::Teardown);
    }
}

struct Orchestrator {
    tx: Sender<Msg>,
    snapshot: Arc<Mutex<TwinSnapshot>>,
    machine: TwinMachine,
    io: SpeakIo,
    phase: TwinPhase,
    problem: Option<TwinOpenProblem>,
    /// 上一次 409 提示的本场（用户确认后携它接管）。
    conflict: Option<String>,
    ctx: Option<SessionCtx>,
    lane: Option<SpeakLane>,
    queued: Vec<Input>,
    devices: Vec<OutputDeviceDto>,
    tts_playing: bool,
    panel: bool,
    disclosure_tip: Option<String>,
    connect: Option<ConnectCard>,
    connect_visible: bool,
    /// 卡片轮询任务此刻的周期与给它的控制通道（`None` = 没在轮询）。
    connect_poll: Option<(Duration, tokio::sync::watch::Sender<Option<Duration>>)>,
}

fn id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn cloud(app: &AppHandle) -> Option<Arc<luna_cloud::CloudClient>> {
    app.try_state::<luna_cloud::commands::CloudState>()
        .map(|cloud| Arc::clone(&cloud.0))
}

/// 等 `stop` 置位或通道关闭。
async fn stopped(stop: &mut tokio::sync::watch::Receiver<bool>) {
    while !*stop.borrow() {
        if stop.changed().await.is_err() {
            return;
        }
    }
}

impl Orchestrator {
    fn new(app: AppHandle, tx: Sender<Msg>, snapshot: Arc<Mutex<TwinSnapshot>>) -> Self {
        Self {
            io: SpeakIo::new(app, CloneOwner::Twin),
            tx,
            snapshot,
            machine: TwinMachine::new(),
            phase: TwinPhase::Idle,
            problem: None,
            conflict: None,
            ctx: None,
            lane: None,
            queued: Vec::new(),
            devices: Vec::new(),
            tts_playing: false,
            panel: false,
            disclosure_tip: None,
            connect: None,
            connect_visible: false,
            connect_poll: None,
        }
    }

    fn app(&self) -> &AppHandle {
        self.io.app()
    }

    fn runtime(&self) -> Option<tauri::State<'_, VoiceCloneRuntime>> {
        self.app().try_state::<VoiceCloneRuntime>()
    }

    fn run(mut self, rx: &Receiver<Msg>) {
        loop {
            let wait = tick_interval(self.ctx.is_some(), self.machine.speaking());
            match wait {
                Some(wait) => match rx.recv_timeout(wait) {
                    Ok(msg) => self.on_message(msg),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(msg) => self.on_message(msg),
                    Err(_) => return,
                },
            }
            if self.ctx.is_some() {
                self.watch_system_tts();
                self.ensure_lane();
                self.feed(Input::Tick);
            }
            self.poll_connect();
            self.publish();
        }
    }

    /// 按卡片可见与本场开没开调整「已连接的应用」的轮询（TDD-18 §6.8）。
    fn poll_connect(&mut self) {
        let period = super::connect::poll_period(self.ctx.is_some(), self.connect_visible);
        match (&self.connect_poll, period) {
            (Some((current, _)), Some(next)) if *current == next => {}
            (Some((_, control)), Some(next)) => {
                let _ = control.send(Some(next));
                self.connect_poll = Some((next, control.clone()));
            }
            (Some((_, control)), None) => {
                let _ = control.send(None);
                self.connect_poll = None;
            }
            (None, Some(next)) => {
                let (control, rx) = tokio::sync::watch::channel(Some(next));
                tauri::async_runtime::spawn(poll_connected_apps(
                    self.app().clone(),
                    self.tx.clone(),
                    rx,
                ));
                self.connect_poll = Some((next, control));
            }
            (None, None) => {}
        }
    }

    /// 本账户在这台设备上第一次开场：给出披露句（只提示一次）。
    fn first_session_tip(&self) -> Option<String> {
        let dir = super::speak_io::account_dir(self.app())?;
        claim_disclosure_tip(&dir).then(|| disclosure_phrase(self.app()))
    }

    fn on_message(&mut self, msg: Msg) {
        match msg {
            Msg::Input(Input::Playback(PlaybackEvent::Rendered {
                generation,
                started_at,
                pcm,
            })) => self.io.route_rendered(generation, started_at, &pcm),
            Msg::Input(input) => {
                match &input {
                    Input::Playback(
                        PlaybackEvent::Finished { generation, .. }
                        | PlaybackEvent::Stopped { generation, .. },
                    ) => self.io.finish_own_track(*generation),
                    // 会话结束：丢掉本机句柄，下一拍按退避重建。
                    Input::LaneClosed { epoch } => {
                        if self.lane.as_ref().is_some_and(|lane| lane.epoch == *epoch) {
                            self.lane = None;
                        }
                    }
                    Input::Lane {
                        event: luna_core::SpeechEvent::State(luna_core::SpeakSessionState::Ready),
                        ..
                    } => {
                        if let Some(ctx) = self.ctx.as_mut() {
                            ctx.lane_backoff = Duration::from_secs(1);
                        }
                    }
                    _ => {}
                }
                self.feed(input);
            }
            Msg::Open { takeover } => self.open(takeover),
            Msg::OpenResult(result) => self.on_opened(result),
            Msg::Speak => self.feed(Input::Speak {
                action_id: id(),
                utterance_id: id(),
            }),
            Msg::Fill(text) => self.feed(Input::Fill { text }),
            Msg::Disclosure { fill } => {
                if let Some(text) = self.disclosure_tip.take() {
                    if fill && self.machine.slot_free() {
                        self.feed(Input::Fill { text });
                    }
                }
            }
            Msg::ConnectWatch(visible) => self.connect_visible = visible,
            Msg::Connected(apps) => {
                self.connect = Some(super::connect::card(&apps, chrono::Utc::now()));
            }
            Msg::Refresh => self.devices = output_devices(),
            Msg::Panel(visible) => {
                if self.ctx.is_none() {
                    return;
                }
                if visible {
                    self.panel = crate::show_voice_clone_twin_panel(self.app());
                } else {
                    crate::hide_voice_clone_twin_panel(self.app());
                    self.panel = false;
                }
            }
            Msg::Net { epoch, event } => {
                if self.ctx.as_ref().is_some_and(|ctx| ctx.epoch == epoch) {
                    self.on_net(event);
                }
            }
            Msg::StreamLost { epoch } => {
                if self.ctx.as_ref().is_some_and(|ctx| ctx.epoch == epoch) {
                    self.feed(Input::Disconnected);
                }
            }
            Msg::Teardown => {
                self.feed(Input::Teardown);
                self.phase = TwinPhase::Idle;
                self.problem = None;
                self.conflict = None;
                self.disclosure_tip = None;
                self.connect = None;
                self.io.forget_history();
            }
            Msg::Sync(reply) => {
                self.publish();
                let _ = reply.send(());
            }
        }
    }

    fn on_net(&mut self, event: TwinEventDto) {
        let input = match event {
            TwinEventDto::Snapshot(snapshot) => {
                let ours = self
                    .ctx
                    .as_ref()
                    .is_some_and(|ctx| ctx.session_id == snapshot.session_id);
                if ours {
                    Input::Snapshot {
                        epoch: snapshot.epoch,
                        drafts: snapshot.drafts,
                    }
                } else {
                    Input::Ended(EndCause::Ended)
                }
            }
            TwinEventDto::Draft(draft) => Input::Draft(draft),
            TwinEventDto::Heartbeat { .. } => return,
            TwinEventDto::Revoked => Input::Revoked,
            TwinEventDto::Ended(TwinEndReasonDto::TakenOver) => Input::Ended(EndCause::TakenOver),
            TwinEventDto::Ended(_) => Input::Ended(EndCause::Ended),
            // 落后过多：后台任务随即重连取快照；期间按断网处理（停下、退回半自动）。
            TwinEventDto::Resync => Input::Disconnected,
        };
        self.feed(input);
    }

    /// 喂一个输入并执行指令；执行中回送的输入排在本批之后。每批之后补足自动出队要用的标识、
    /// 收拾已结束的本场。
    fn feed(&mut self, input: Input) {
        self.queued.push(input);
        while !self.queued.is_empty() {
            let input = self.queued.remove(0);
            let effects = self.machine.handle(input, Instant::now());
            self.execute(effects);
            if self.queued.is_empty() && self.machine.wants_ids() {
                self.queued.push(Input::Ids {
                    action_id: id(),
                    utterance_id: id(),
                });
            }
        }
        if self.ctx.is_some() && !self.machine.active() {
            self.close_session();
        }
    }

    fn execute(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Arbitrate { generation } => {
                    if !self.io.arbitrate(generation) {
                        self.queued.push(Input::VoicingBlocked { generation });
                        return;
                    }
                }
                Effect::SilenceNow { generation } => self.io.silence(generation),
                Effect::Playback(command) => {
                    if !self.ensure_playback() {
                        self.queued.push(Input::PlaybackUnavailable);
                        return;
                    }
                    if let Some(playback) = self.io.playback_handle() {
                        playback.send(command);
                    }
                }
                Effect::Send(command) => {
                    if let Some(lane) = self.lane.as_ref() {
                        lane.send(command);
                    }
                }
                Effect::VoicingEnded { generation } => self.io.voicing_ended(generation),
                Effect::Receipt(receipt) => {
                    if let Some(ctx) = self.ctx.as_ref() {
                        let dto = ctx.receipt_dto(receipt);
                        let _ = ctx.outbound.send(Outbound::Receipt(Box::new(dto)));
                    }
                }
                Effect::Synthesized(take) => {
                    let take_record = NewTake {
                        source: TakeSource::Assistant,
                        voice_id: take.voice.id,
                        voice_label: take.voice.label,
                        speed: take.speed,
                        text: take.text,
                        complete: take.complete,
                    };
                    self.io.store_take(take_record, &take.pcm);
                }
                Effect::FetchWatermark { session_id, epoch } => {
                    self.fetch_watermark(session_id, epoch)
                }
                Effect::EndSession { epoch, .. } => {
                    // 排在已入队的回执之后：先报完，再退场确认排空。
                    if let Some(ctx) = self.ctx.as_mut().filter(|ctx| ctx.epoch == epoch) {
                        ctx.ending = ctx.outbound.send(Outbound::End).is_ok();
                    }
                }
                Effect::CloseLane => self.lane = None,
                Effect::Revoke => {
                    if let Some(runtime) = self.runtime() {
                        runtime.teardown(super::TeardownReason::EntitlementRevoked);
                    }
                    crate::cloud::spawn_capabilities_refresh(self.app());
                }
                // 本场的声线在开场时定下；声线没了，Speak 会话报错、本场照常可结束。
                Effect::RefreshVoices => {}
            }
        }
    }

    /// 开场：准入表 → 当前声线 → 开场请求（后台）。
    fn open(&mut self, takeover: bool) {
        if self.ctx.is_some() || self.phase == TwinPhase::Opening {
            return;
        }
        self.problem = None;
        let Some(runtime) = self.runtime() else {
            return;
        };
        let external = self
            .io
            .state()
            .map(|state| crate::ipc::voice_clone_external_activity(&state))
            .unwrap_or_default();
        let admitted = runtime.admit(external, super::admission::Request::TwinSession);
        match admitted {
            Err(_) => {
                self.problem = Some(TwinOpenProblem::Blocked);
                return;
            }
            Ok(effects) => {
                if effects.contains(&super::admission::Effect::ClosePreviewSession) {
                    if let Some(preview) = self
                        .app()
                        .try_state::<super::preview_runtime::PreviewController>()
                    {
                        preview.leave(self.app());
                    }
                }
            }
        }
        let takeover = if takeover { self.conflict.take() } else { None };
        self.phase = TwinPhase::Opening;
        self.devices = output_devices();
        let app = self.app().clone();
        let tx = self.tx.clone();
        tauri::async_runtime::spawn(async move {
            let result = request_open(&app, takeover.as_deref()).await;
            let _ = tx.send(Msg::OpenResult(result));
        });
    }

    fn on_opened(&mut self, result: Opened) {
        if self.phase != TwinPhase::Opening {
            return;
        }
        match result {
            Opened::Problem(problem) => {
                self.phase = TwinPhase::Idle;
                self.problem = Some(problem);
            }
            Opened::Conflict { session_id } => {
                self.phase = TwinPhase::Idle;
                self.conflict = Some(session_id);
                self.problem = Some(TwinOpenProblem::SessionActive);
            }
            Opened::Granted {
                voice,
                grant,
                sent_at,
            } => self.start_session(voice, &grant, sent_at),
        }
    }

    fn start_session(
        &mut self,
        voice: VoiceRef,
        grant: &luna_cloud::twin::TwinGrantDto,
        sent_at: Instant,
    ) {
        let (stop, stop_rx) = tokio::sync::watch::channel(false);
        let (outbound, outbound_rx) = tokio::sync::mpsc::unbounded_channel();
        let abandon = Arc::new(AtomicBool::new(false));
        let auto = Arc::new(AtomicBool::new(false));
        let now = Instant::now();
        self.ctx = Some(SessionCtx {
            session_id: grant.session_id.clone(),
            epoch: grant.epoch,
            voice,
            stop,
            outbound,
            abandon: Arc::clone(&abandon),
            auto: Arc::clone(&auto),
            ending: false,
            anchor: (now, chrono::Utc::now()),
            lane_retry_at: now,
            lane_backoff: Duration::from_secs(1),
        });
        self.phase = TwinPhase::Active;
        self.conflict = None;
        self.disclosure_tip = self.first_session_tip();
        if let Some(runtime) = self.runtime() {
            runtime.set_twin_active(true);
        }
        crate::reregister_global_shortcuts(self.app());
        // 浮窗随本场出现：会中前台是会议软件，切回主窗再点会错过时机（PRD-22-032）。
        self.panel = crate::show_voice_clone_twin_panel(self.app());
        self.feed(Input::Opened {
            session_id: grant.session_id.clone(),
            epoch: grant.epoch,
            lease_until: sent_at + Duration::from_millis(grant.lease_ms),
        });
        self.ensure_lane();
        let app = self.app().clone();
        let (session_id, epoch) = (grant.session_id.clone(), grant.epoch);
        tauri::async_runtime::spawn(subscribe(
            app.clone(),
            self.tx.clone(),
            session_id.clone(),
            epoch,
            stop_rx.clone(),
        ));
        tauri::async_runtime::spawn(renew(
            app.clone(),
            self.tx.clone(),
            (session_id.clone(), epoch),
            grant.lease_ms,
            auto,
            stop_rx,
        ));
        tauri::async_runtime::spawn(report(app, session_id, epoch, outbound_rx, abandon));
    }

    /// 本场已在状态机里结束：停后台任务、关会话与输出流、撤掉「本场进行中」。
    fn close_session(&mut self) {
        let Some(ctx) = self.ctx.take() else {
            return;
        };
        let _ = ctx.stop.send(true);
        // 没排退场的（服务端结束、续租被拒、收尾）：未报的回执不再补。退场排进去了的，回执队列
        // 报完再退场、自行收尾。
        if !ctx.ending {
            ctx.abandon.store(true, Ordering::Relaxed);
        }
        drop(ctx);
        self.lane = None;
        self.phase = TwinPhase::Idle;
        self.disclosure_tip = None;
        crate::hide_voice_clone_twin_panel(self.app());
        self.panel = false;
        self.io.release_playback();
        if let Some(runtime) = self.runtime() {
            runtime.set_twin_active(false);
        }
        crate::reregister_global_shortcuts(self.app());
    }

    /// 本场的 Speak 会话：没有就建（断了按退避重建）。
    fn ensure_lane(&mut self) {
        let now = Instant::now();
        let Some(ctx) = self.ctx.as_mut() else {
            return;
        };
        if self.lane.is_some() || now < ctx.lane_retry_at {
            return;
        }
        ctx.lane_retry_at = now + ctx.lane_backoff;
        ctx.lane_backoff = (ctx.lane_backoff * 2).min(RECONNECT_MAX);
        let voice = ctx.voice.clone();
        let speed = self.io.speed_for(&voice);
        let tx = self.tx.clone();
        let signal = move |epoch, signal| {
            let input = match signal {
                // 会话池排队不另提示：本场里说出时会话状态照常显示。
                LaneSignal::Queued => return true,
                LaneSignal::Event(event) => Input::Lane { epoch, event },
                LaneSignal::Closed { .. } => Input::LaneClosed { epoch },
            };
            tx.send(Msg::Input(input)).is_ok()
        };
        let Some(lane) = self
            .io
            .open_lane(&voice.id, SpeakPurpose::Twin, speed, signal)
        else {
            return;
        };
        let epoch = lane.epoch;
        self.lane = Some(lane);
        self.queued.push(Input::LaneOpened {
            voice,
            speed,
            epoch,
        });
        let pending = std::mem::take(&mut self.queued);
        for input in pending {
            self.feed(input);
        }
    }

    /// 输出流没有就打开；仲裁者本机静音了某一代时回送 [`Input::Preempted`]。
    fn ensure_playback(&mut self) -> bool {
        let forward = self.tx.clone();
        let preempt = self.tx.clone();
        self.io.ensure_playback(
            move |event| {
                if matches!(event, PlaybackEvent::Level(_)) {
                    return true;
                }
                forward.send(Msg::Input(Input::Playback(event))).is_ok()
            },
            move |generation, cause| {
                let _ = preempt.send(Msg::Input(Input::Preempted {
                    generation,
                    by_tts: cause == SilenceCause::SystemTts,
                }));
            },
        )
    }

    /// 系统朗读在播时自动队列暂停出队（暂停不算在播）：每拍读一次仲裁者的发声方。
    fn watch_system_tts(&mut self) {
        let playing = self
            .runtime()
            .is_some_and(|runtime| runtime.voicing() == Voicing::SystemTts);
        if playing != self.tts_playing {
            self.tts_playing = playing;
            self.feed(Input::SystemTts { playing });
        }
    }

    fn fetch_watermark(&self, session_id: String, epoch: u64) {
        let app = self.app().clone();
        let tx = self.tx.clone();
        tauri::async_runtime::spawn(async move {
            let result = match cloud(&app) {
                Some(cloud) => cloud.twin_watermark(&session_id, epoch).await.ok(),
                None => None,
            };
            let input = match result {
                Some(watermark) => Input::Watermark { epoch, watermark },
                None => Input::WatermarkFailed { epoch },
            };
            let _ = tx.send(Msg::Input(input));
        });
    }

    fn publish(&mut self) {
        if let Some(ctx) = self.ctx.as_ref() {
            ctx.auto.store(
                self.machine.mode() == super::twin_mode::TwinMode::Auto,
                Ordering::SeqCst,
            );
        }
        let Some(state) = self.io.state() else {
            return;
        };
        let output_device = state
            .settings_snapshot()
            .get_str("voice_clone.output_device")
            .unwrap_or_default();
        let recording_mix = if self.ctx.is_some() {
            self.io.recording_mix_now()
        } else {
            None
        };
        let snapshot = TwinSnapshot {
            phase: self.phase,
            session: self.machine.view(Instant::now()),
            problem: self.problem.clone(),
            output_device,
            output_devices: self.devices.clone(),
            recording_mix,
            panel: self.panel,
            disclosure_tip: self.disclosure_tip.clone(),
            connect: self.connect.clone(),
        };
        let mut current = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *current != snapshot {
            *current = snapshot.clone();
            drop(current);
            use tauri_specta::Event as _;
            let _ = snapshot.emit(self.app());
        }
    }
}

/// 这个账户在这台设备上还没提示过披露：记下已提示并回 `true`；提示过或记不下回 `false`（宁可少提示
/// 一次，不在每次开场重复打扰）。
fn claim_disclosure_tip(account_dir: &std::path::Path) -> bool {
    let mut local = super::account_state::load(account_dir);
    if local
        .acknowledged_notices
        .get(DISCLOSURE_TIP_NOTICE)
        .copied()
        .unwrap_or(false)
    {
        return false;
    }
    local
        .acknowledged_notices
        .insert(DISCLOSURE_TIP_NOTICE.to_owned(), true);
    super::account_state::save(account_dir, &local).is_ok()
}

/// 预置披露句（随界面语言；常用句初始化与第一次开场的提示共用）。
pub fn disclosure_phrase(app: &AppHandle) -> String {
    crate::ipc::backend_text(
        app,
        DISCLOSURE_PHRASE_KEY,
        "Quick note: some of what you hear from me today is read out in a synthesized copy of my own voice.",
    )
}

/// 「已连接的应用」轮询：先取一次，再按控制通道给的周期取；周期变成 `None` 或编排线程退出即停。
/// 取失败不报（卡片保留上一次的结果，下一轮再取）。
async fn poll_connected_apps(
    app: AppHandle,
    tx: Sender<Msg>,
    mut control: tokio::sync::watch::Receiver<Option<Duration>>,
) {
    loop {
        let Some(period) = *control.borrow_and_update() else {
            return;
        };
        if let Some(cloud) = cloud(&app) {
            if let Ok(apps) = cloud.connected_apps().await {
                if tx.send(Msg::Connected(apps)).is_err() {
                    return;
                }
            }
        }
        tokio::select! {
            () = tokio::time::sleep(period) => {}
            changed = control.changed() => {
                if changed.is_err() {
                    return;
                }
            }
        }
    }
}

/// 取本账户的当前声线（刷新一次本人声线），发开场请求。
async fn request_open(app: &AppHandle, takeover: Option<&str>) -> Opened {
    let Some(cloud) = cloud(app) else {
        return Opened::Problem(TwinOpenProblem::Failed);
    };
    super::refresh_voices(app).await;
    let Some(voices) = super::known_voices(app) else {
        return Opened::Problem(TwinOpenProblem::Failed);
    };
    let Some(voice) = super::surface::speaking_voice(&voices) else {
        return Opened::Problem(if super::surface::current_voice(&voices).is_some() {
            TwinOpenProblem::VoiceUnavailable
        } else {
            TwinOpenProblem::NoVoice
        });
    };
    let sent_at = Instant::now();
    match cloud.twin_open(&voice.id, takeover).await {
        Ok(TwinOpening::Granted(grant)) => Opened::Granted {
            voice: VoiceRef::of(voice),
            grant,
            sent_at,
        },
        Ok(TwinOpening::Active { session_id, .. }) => Opened::Conflict { session_id },
        Err(CloudError::Server { error_code, .. }) => Opened::Problem(match error_code.as_str() {
            luna_cloud::twin::codes::UNAVAILABLE => TwinOpenProblem::Unavailable,
            luna_cloud::twin::codes::VOICE_UNAVAILABLE => TwinOpenProblem::VoiceUnavailable,
            _ => TwinOpenProblem::Failed,
        }),
        Err(_) => Opened::Problem(TwinOpenProblem::Failed),
    }
}

/// 订阅设备事件流：断了按退避重连（重连先回快照）；本场不在了（4xx）即报结束。
async fn subscribe(
    app: AppHandle,
    tx: Sender<Msg>,
    session_id: String,
    epoch: u64,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let Some(cloud) = cloud(&app) else {
            return;
        };
        let opened = tokio::select! {
            opened = cloud.twin_events(&session_id, epoch) => opened,
            () = stopped(&mut stop) => return,
        };
        match opened {
            Ok(mut stream) => {
                backoff = Duration::from_secs(1);
                loop {
                    let next = tokio::select! {
                        next = stream.next_event(STREAM_IDLE) => next,
                        () = stopped(&mut stop) => return,
                    };
                    let Ok(Some(event)) = next else {
                        break;
                    };
                    let resync = event == TwinEventDto::Resync;
                    let ended = matches!(event, TwinEventDto::Ended(_));
                    if tx.send(Msg::Net { epoch, event }).is_err() || ended {
                        return;
                    }
                    if resync {
                        break;
                    }
                }
            }
            Err(CloudError::Server { status, .. }) if (400..500).contains(&status) => {
                let _ = tx.send(Msg::Net {
                    epoch,
                    event: TwinEventDto::Ended(TwinEndReasonDto::Other),
                });
                return;
            }
            Err(_) => {}
        }
        if tx.send(Msg::StreamLost { epoch }).is_err() {
            return;
        }
        tokio::select! {
            () = tokio::time::sleep(backoff) => {}
            () = stopped(&mut stop) => return,
        }
        backoff = (backoff * 2).min(RECONNECT_MAX);
    }
}

/// 按租期的三分之一续租，带上本机此刻的出声方式（取水位中仍报半自动，开启由取水位记下）；被拒
/// （代次过期、本场不在）即报结束；网络失败一秒后再试（期限到由状态机静音退回半自动）。
async fn renew(
    app: AppHandle,
    tx: Sender<Msg>,
    (session_id, epoch): (String, u64),
    lease_ms: u64,
    auto: Arc<AtomicBool>,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut wait = Duration::from_millis(lease_ms / 3);
    loop {
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            () = stopped(&mut stop) => return,
        }
        let Some(cloud) = cloud(&app) else {
            return;
        };
        let sent_at = Instant::now();
        let mode = if auto.load(Ordering::SeqCst) {
            luna_cloud::twin::TwinMode::Auto
        } else {
            luna_cloud::twin::TwinMode::SemiAuto
        };
        let input = match cloud.twin_renew(&session_id, epoch, mode).await {
            Ok(lease_ms) => {
                wait = Duration::from_millis(lease_ms / 3);
                Input::Renewed {
                    epoch,
                    lease_until: sent_at + Duration::from_millis(lease_ms),
                }
            }
            Err(CloudError::Server { status, .. }) if (400..500).contains(&status) => {
                let _ = tx.send(Msg::Input(Input::RenewRejected { epoch }));
                return;
            }
            Err(_) => {
                wait = Duration::from_secs(1);
                continue;
            }
        };
        if tx.send(Msg::Input(input)).is_err() {
            return;
        }
    }
}

/// 回执与退场的顺序队列：回执在本场有效期间按幂等键重试（4xx 不重试）；退场排在最后。
async fn report(
    app: AppHandle,
    session_id: String,
    epoch: u64,
    mut rx: tokio::sync::mpsc::UnboundedReceiver<Outbound>,
    abandon: Arc<AtomicBool>,
) {
    while let Some(item) = rx.recv().await {
        let Some(cloud) = cloud(&app) else {
            return;
        };
        match item {
            Outbound::Receipt(receipt) => {
                let mut delay = Duration::from_millis(500);
                loop {
                    if abandon.load(Ordering::Relaxed) {
                        break;
                    }
                    match cloud.twin_receipt(&receipt).await {
                        Ok(_) => break,
                        Err(CloudError::Server { status, error_code }) if status < 500 => {
                            eprintln!("[会议分身] 回执被拒 status={status} code={error_code}");
                            break;
                        }
                        Err(_) => {
                            tokio::time::sleep(delay).await;
                            delay = (delay * 2).min(RECEIPT_RETRY_MAX);
                        }
                    }
                }
            }
            Outbound::End => {
                if let Err(err) = cloud.twin_end(&session_id, epoch).await {
                    eprintln!("[会议分身] 退场确认失败：{err}");
                }
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_orchestrator_only_ticks_while_a_session_is_open() {
        assert_eq!(tick_interval(false, false), None);
        assert_eq!(tick_interval(true, false), Some(ACTIVE_IDLE_TICK));
        assert_eq!(tick_interval(true, true), Some(TICK));
    }

    /// PRD-22-053：每个账户在这台设备上第一次开场提示一次，之后不再出现；账户之间互不影响。
    #[test]
    fn the_disclosure_tip_is_claimed_once_per_account_on_this_device() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("accounts").join("a");
        let b = root.path().join("accounts").join("b");
        assert!(claim_disclosure_tip(&a));
        assert!(!claim_disclosure_tip(&a), "第二次开场不再提示");
        assert!(claim_disclosure_tip(&b), "另一个账户照常提示一次");
        let blocked = root.path().join("file");
        std::fs::write(&blocked, b"").unwrap();
        assert!(
            !claim_disclosure_tip(&blocked.join("acct")),
            "记不下就不提示"
        );
    }

    #[test]
    fn receipt_times_map_device_instants_onto_utc_millis() {
        let origin = Instant::now();
        let utc = chrono::DateTime::parse_from_rfc3339("2026-12-03T08:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let (stop, _) = tokio::sync::watch::channel(false);
        let (outbound, _) = tokio::sync::mpsc::unbounded_channel();
        let ctx = SessionCtx {
            session_id: "s1".into(),
            epoch: 1,
            voice: VoiceRef {
                id: "v".into(),
                label: "v".into(),
                supports_speed: true,
            },
            stop,
            outbound,
            abandon: Arc::new(AtomicBool::new(false)),
            auto: Arc::new(AtomicBool::new(false)),
            ending: false,
            anchor: (origin, utc),
            lane_retry_at: origin,
            lane_backoff: Duration::from_secs(1),
        };
        assert_eq!(
            ctx.utc(origin + Duration::from_millis(1_234)),
            "2026-12-03T08:00:01.234Z"
        );
        if let Some(before) = origin.checked_sub(Duration::from_millis(5)) {
            assert_eq!(ctx.utc(before), "2026-12-03T07:59:59.995Z");
        }
    }
}
