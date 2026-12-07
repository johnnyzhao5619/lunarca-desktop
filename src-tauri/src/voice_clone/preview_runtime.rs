//! 试听与「说过的话」的编排（IO 一侧，TDD-18 §6.3 / §6.4 / §6.5 / §6.7）。
//!
//! 一条编排线程独占 [`PreviewMachine`]：IPC 命令、Speak 会话事件、本机播放事件与时钟都经同一个通道
//! 进来，状态机裁决后按顺序执行 [`Effect`]——仲裁、本机静音、播放命令、发给会话的段与取消。
//! 单一所有者，所以没有锁序问题；状态以低频快照（`voice_clone://preview`）交给前端，电平走二进制
//! Channel，PCM 不经前端（ADR-003、ADR-011）。
//!
//! - **Speak 会话**走 AI 主干：同一个 `CloudSpeakProvider` 实例上先 `register_speech` 再提交
//!   `JobKind::Speak { purpose: preview }`（会话池的 Speak 子上限、排队与忙碌由 JobQueue 管）。试听打开
//!   且有能说话的声线（[`super::surface::speaking_voice`]）时建一条；离开、声线变了或空闲 10 分钟即关。
//! - **输出流**随会话建立、会话结束且没有一句在播时释放；重播历史时没有会话也为这一次打开。
//! - **「说过的话」**（[`super::history`]）：合成的一句播完存整句、中途停下存已播部分（标为不完整）；
//!   试听先按（正文、声线、语速）找最近一条完整的记录，命中即重播、不联网、不计量。记录随账户切换，
//!   收尾不删；可逐条删除。持有输出流期间把「本机静音某一代」装成发声仲裁者的执行者（系统朗读
//!   抢占、「停止说话」键）。

use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use luna_audio::PlaybackEvent;
use luna_core::{SpeakPurpose, SpeakSpeed};
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use super::history::{HistoryEntry, NewTake, TakeKey, TakeSource};
use super::preview_mode::{
    Effect, Input, LaneSpec, LaneState, PreviewMachine, PreviewProblem, SpeakNotice, VoiceRef,
};
use super::speak_io::{
    output_devices, speed_setting, LaneSignal, OutputDeviceDto, RecordingMixDto, SpeakIo, SpeakLane,
};
use super::{CloneOwner, VoiceCloneRuntime};

/// 有一句在说时编排线程的节拍。
const TICK: Duration = Duration::from_millis(50);

/// 试听开着但没有一句在说时的节拍：只为空闲关会话与录音状态的刷新，不需要 50 ms。
const OPEN_IDLE_TICK: Duration = Duration::from_millis(500);

/// 编排线程下一次醒来的间隔：有一句在说用 [`TICK`]；试听开着用 [`OPEN_IDLE_TICK`]；关着且没有在说的
/// 就不定时醒（`None`），只等消息——离开、停用或卸载之后不再耗电。
#[must_use]
pub fn tick_interval(open: bool, active: bool) -> Option<Duration> {
    if active {
        Some(TICK)
    } else if open {
        Some(OPEN_IDLE_TICK)
    } else {
        None
    }
}

/// IPC 命令等编排线程回话的上限。
const REPLY_WAIT: Duration = Duration::from_secs(3);

/// 语速：当前值与范围（百分比，100 = 1.0 倍；范围同设置注册表 `voice_clone.speed`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct SpeedDto {
    /// 当前语速。
    pub percent: u8,
    /// 下界。
    pub min: u8,
    /// 上界。
    pub max: u8,
    /// 步长。
    pub step: u8,
}

impl SpeedDto {
    fn of(speed: SpeakSpeed) -> Self {
        Self {
            percent: speed.percent(),
            min: SpeakSpeed::MIN_PERCENT,
            max: SpeakSpeed::MAX_PERCENT,
            step: SpeakSpeed::STEP_PERCENT,
        }
    }
}

/// 试听快照——命令返回值与 `voice_clone://preview` 事件负载（低频）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "voice_clone://preview")]
pub struct PreviewSnapshot {
    /// 试听是否打开（收尾后为否，界面据此重新进入）。
    pub open: bool,
    /// 试听用的声音（没有能说话的声音为 `None`）。
    pub voice: Option<VoiceRef>,
    /// 会话状态（没有会话为 `None`）。
    pub lane: Option<LaneState>,
    /// 正在播一句。
    pub speaking: bool,
    /// 正在播的是「说过的话」里的一句（不是刚合成的）。
    pub playing_local: bool,
    /// 最近一句没能出声的原因。
    pub problem: Option<PreviewProblem>,
    /// 示例句（随应用发布；用户可改，不保存）。
    pub sample: String,
    /// 语速（改了之后下一句用新语速：会话在说之前重新握手）。
    pub speed: SpeedDto,
    /// 记录可保存为音频文件（不在录音中：录音里已经有这句）。
    pub can_save: bool,
    /// 「说过的话」（最新的在前）。
    pub history: Vec<HistoryEntry>,
    /// 保留最近多少条（`0` = 全部保留）。
    pub history_keep: u32,
    /// 保留条数的上限。
    pub history_keep_max: u32,
    /// 会议录音进行中。
    pub recording: bool,
    /// 录音进行中时的混入判定。
    pub recording_mix: Option<RecordingMixDto>,
    /// 提示。
    pub notice: Option<SpeakNotice>,
    /// 输出设备设置（空串 = 跟随系统默认）。
    pub output_device: String,
    /// 可选的输出设备。
    pub output_devices: Vec<OutputDeviceDto>,
    /// 最近一次保存的库内相对路径。
    pub saved_path: Option<String>,
}

impl PreviewSnapshot {
    fn closed() -> Self {
        Self {
            open: false,
            voice: None,
            lane: None,
            speaking: false,
            playing_local: false,
            problem: None,
            sample: super::script::PREVIEW_SAMPLE.to_owned(),
            speed: SpeedDto::of(SpeakSpeed::DEFAULT),
            can_save: false,
            history: Vec::new(),
            history_keep: 0,
            history_keep_max: super::history::KEEP_MAX,
            recording: false,
            recording_mix: None,
            notice: None,
            output_device: String::new(),
            output_devices: Vec::new(),
            saved_path: None,
        }
    }
}

/// 交给编排线程的消息。
enum Msg {
    Input(Input),
    Enter(Option<tauri::ipc::Channel<crate::voice_input::RawBytes>>),
    Leave,
    Say(String),
    PlayHistory(String),
    DeleteHistory(String),
    VoicesLoaded(Vec<luna_cloud::voice::VoiceDto>),
    Refresh,
    Saved(Option<String>),
    Teardown,
    /// 回话：前面的消息都处理完了。
    Sync(Sender<()>),
}

/// 试听控制器（Tauri 托管状态）。编排线程第一次用到时才起。
pub struct PreviewController {
    tx: Mutex<Option<Sender<Msg>>>,
    snapshot: Arc<Mutex<PreviewSnapshot>>,
}

impl Default for PreviewController {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewController {
    /// 新建（编排线程未起）。
    #[must_use]
    pub fn new() -> Self {
        Self {
            tx: Mutex::new(None),
            snapshot: Arc::new(Mutex::new(PreviewSnapshot::closed())),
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
            .name("luna-voice-clone-preview".into())
            .spawn(move || orch.run(&rx));
        *slot = Some(tx.clone());
        tx
    }

    fn send_if_running(&self, msg: Msg) {
        if let Some(tx) = self
            .tx
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            let _ = tx.send(msg);
        }
    }

    /// 投一条消息并等编排线程处理完再取快照。
    ///
    /// 只能在主线程之外调用（命令都经 `ipc::voice_clone_preview` 离开主线程）：编排线程处理消息时会
    /// 等主线程。万一在主线程上被调用，只投不等——宁可返回旧快照（新状态随事件到达），也不让两边
    /// 互等。
    fn post(&self, app: &AppHandle, msg: Msg) -> PreviewSnapshot {
        let tx = self.sender(app);
        let _ = tx.send(msg);
        if !on_main_thread() {
            let (reply_tx, reply_rx) = std::sync::mpsc::channel();
            let _ = tx.send(Msg::Sync(reply_tx));
            let _ = reply_rx.recv_timeout(REPLY_WAIT);
        }
        self.snapshot()
    }

    /// 当前快照。
    #[must_use]
    pub fn snapshot(&self) -> PreviewSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// 打开试听（「我的声音」页、向导试听步或「说过的话」；电平经这条二进制 Channel 推送）。
    pub fn enter(
        &self,
        app: &AppHandle,
        levels: Option<tauri::ipc::Channel<crate::voice_input::RawBytes>>,
    ) -> PreviewSnapshot {
        self.post(app, Msg::Enter(levels))
    }

    /// 离开：关会话、释放输出流。
    pub fn leave(&self, app: &AppHandle) -> PreviewSnapshot {
        self.post(app, Msg::Leave)
    }

    /// 试听一句：「说过的话」里有同一句就重播，没有才合成。
    pub fn say(&self, app: &AppHandle, text: String) -> PreviewSnapshot {
        self.post(app, Msg::Say(text))
    }

    /// 停止。
    pub fn stop(&self, app: &AppHandle) -> PreviewSnapshot {
        self.post(app, Msg::Input(Input::Stop))
    }

    /// 重播「说过的话」里的一条（不联网、不计量）。
    pub fn play_history(&self, app: &AppHandle, id: String) -> PreviewSnapshot {
        self.post(app, Msg::PlayHistory(id))
    }

    /// 删一条「说过的话」（连音频）。
    pub fn delete_history(&self, app: &AppHandle, id: String) -> PreviewSnapshot {
        self.post(app, Msg::DeleteHistory(id))
    }

    /// 刷新快照（声线、设备列表、录音状态、保留条数）。
    pub fn refresh(&self, app: &AppHandle) -> PreviewSnapshot {
        self.post(app, Msg::Refresh)
    }

    /// 保存完成（库内相对路径；`None` = 失败）。
    pub fn saved(&self, app: &AppHandle, path: Option<String>) -> PreviewSnapshot {
        self.post(app, Msg::Saved(path))
    }

    /// 本人声线列表变了（训练、删除、刷新之后）：会话跟着当前声线走。
    pub fn voices_changed(&self, voices: Vec<luna_cloud::voice::VoiceDto>) {
        self.send_if_running(Msg::VoicesLoaded(voices));
    }

    /// 锁屏或休眠：停下正在播的一句。
    pub fn on_locked(&self) {
        self.send_if_running(Msg::Input(Input::Locked));
    }

    /// 应用收尾（停用、卸载、换账户、严格本地、撤权）。
    pub fn on_teardown(&self) {
        self.send_if_running(Msg::Teardown);
    }
}

struct Orchestrator {
    app: AppHandle,
    tx: Sender<Msg>,
    snapshot: Arc<Mutex<PreviewSnapshot>>,
    machine: PreviewMachine,
    /// 播放、仲裁、「说过的话」与本人轨混入（与会议分身共用）。
    io: SpeakIo,
    open: bool,
    lane: Option<SpeakLane>,
    voices: Vec<luna_cloud::voice::VoiceDto>,
    levels: Option<tauri::ipc::Channel<crate::voice_input::RawBytes>>,
    saved_path: Option<String>,
    /// 状态机之外产生的输入（执行指令时回送的），处理完本批再喂。
    queued: Vec<Input>,
    /// 输出设备列表：进入与刷新时枚举一次，不每拍问 CoreAudio。
    devices: Vec<OutputDeviceDto>,
}

impl Orchestrator {
    fn new(app: AppHandle, tx: Sender<Msg>, snapshot: Arc<Mutex<PreviewSnapshot>>) -> Self {
        Self {
            io: SpeakIo::new(app.clone(), CloneOwner::Preview),
            app,
            tx,
            snapshot,
            machine: PreviewMachine::new(),
            open: false,
            lane: None,
            voices: Vec::new(),
            levels: None,
            saved_path: None,
            queued: Vec::new(),
            devices: Vec::new(),
        }
    }

    fn run(mut self, rx: &Receiver<Msg>) {
        loop {
            let active = self.machine.speaking() || self.io.playback_handle().is_some();
            match tick_interval(self.open, active) {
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
            self.feed(Input::Tick);
            self.release_playback_if_idle();
            self.publish();
        }
    }

    fn state(&self) -> Option<tauri::State<'_, crate::ipc::AppState>> {
        self.io.state()
    }

    fn on_message(&mut self, msg: Msg) {
        match msg {
            Msg::Input(Input::Playback(PlaybackEvent::Rendered {
                generation,
                started_at,
                pcm,
            })) => self.io.route_rendered(generation, started_at, &pcm),
            Msg::Input(input) => {
                if let Input::Playback(
                    PlaybackEvent::Finished { generation, .. }
                    | PlaybackEvent::Stopped { generation, .. },
                ) = &input
                {
                    self.io.finish_own_track(*generation);
                }
                self.feed(input);
            }
            Msg::Enter(levels) => {
                self.levels = levels;
                self.open = true;
                self.devices = output_devices();
                self.set_open(true);
                if let Some(voices) = super::known_voices(&self.app) {
                    self.voices = voices;
                }
                self.load_voices();
                self.ensure_lane();
            }
            Msg::Leave => self.leave(),
            Msg::Say(text) => {
                if let Some(pcm) = self.stored(&text) {
                    self.feed(Input::PlayLocal { pcm });
                } else {
                    // 会话可能因空闲十分钟或重连失败关掉了：先冷启动重建（TDD-18 §6.3）。
                    self.ensure_lane();
                    let id = || uuid::Uuid::now_v7().to_string();
                    self.feed(Input::Say {
                        text,
                        action_id: id(),
                        utterance_id: id(),
                    });
                }
            }
            Msg::PlayHistory(id) => {
                let found = self.io.history().and_then(|history| history.pcm(&id).ok());
                if let Some(pcm) = found {
                    self.feed(Input::PlayLocal { pcm });
                }
            }
            Msg::DeleteHistory(id) => {
                if let Some(history) = self.io.history() {
                    if let Err(err) = history.delete(&id) {
                        eprintln!("[语音克隆] 说过的话删除失败：{:?}", err.kind());
                    }
                }
            }
            Msg::VoicesLoaded(voices) => {
                self.voices = voices;
                self.ensure_lane();
            }
            Msg::Refresh => {
                self.devices = output_devices();
                self.load_voices();
                // 保留条数可能刚改小：即刻滚动删除。
                let keep = self.io.history_keep();
                if let Some(history) = self.io.history() {
                    if let Err(err) = history.prune(keep) {
                        eprintln!("[语音克隆] 说过的话清理失败：{:?}", err.kind());
                    }
                }
                self.ensure_lane();
            }
            Msg::Saved(path) => self.saved_path = path,
            Msg::Teardown => {
                self.feed(Input::Teardown);
                self.lane = None;
                self.voices.clear();
                // 记录留在盘上（换账户回来还在）；内存里的这份随账户作废。
                self.io.forget_history();
                self.open = false;
                self.io.release_playback();
                crate::reregister_global_shortcuts(&self.app);
            }
            Msg::Sync(reply) => {
                self.publish();
                let _ = reply.send(());
            }
        }
    }

    fn set_open(&self, open: bool) {
        if let Some(runtime) = self.app.try_state::<VoiceCloneRuntime>() {
            runtime.set_preview_open(open);
        }
        crate::reregister_global_shortcuts(&self.app);
    }

    fn leave(&mut self) {
        self.feed(Input::Stop);
        self.feed(Input::Teardown);
        self.lane = None;
        self.open = false;
        self.saved_path = None;
        self.io.release_playback();
        self.set_open(false);
    }

    /// 喂一个输入并执行指令；执行中回送的输入排在本批之后。
    fn feed(&mut self, input: Input) {
        self.queued.push(input);
        while !self.queued.is_empty() {
            let input = self.queued.remove(0);
            let effects = self.machine.handle(input, Instant::now());
            self.execute(effects);
        }
    }

    fn execute(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            match effect {
                Effect::Arbitrate { generation } => {
                    if !self.io.arbitrate(generation) {
                        self.queued.push(Input::VoicingBlocked { generation });
                        return; // 同一批里其后的指令（开播、发正文）一律不做。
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
                Effect::CloseLane => self.lane = None,
                Effect::Revoke => {
                    if let Some(runtime) = self.app.try_state::<VoiceCloneRuntime>() {
                        runtime.teardown(super::TeardownReason::EntitlementRevoked);
                    }
                    crate::cloud::spawn_capabilities_refresh(&self.app);
                }
                Effect::RefreshVoices => self.load_voices(),
                Effect::Synthesized {
                    voice,
                    speed,
                    text,
                    pcm,
                    complete,
                } => {
                    let take = NewTake {
                        source: TakeSource::Preview,
                        voice_id: voice.id,
                        voice_label: voice.label,
                        speed,
                        text,
                        complete,
                    };
                    self.io.store_take(take, &pcm);
                }
            }
        }
    }

    /// 此刻能说话的声音。
    fn voice(&self) -> Option<VoiceRef> {
        super::surface::speaking_voice(&self.voices).map(VoiceRef::of)
    }

    /// 这句话在「说过的话」里有没有（同一声线、同一语速、完整播完的）：有就取出音频。
    fn stored(&mut self, text: &str) -> Option<Vec<i16>> {
        let voice = self.voice()?;
        let speed = self.io.speed_for(&voice);
        let history = self.io.history()?;
        let key = TakeKey {
            text,
            voice_id: &voice.id,
            speed,
        };
        let id = history.find(&key)?.id.clone();
        history.pcm(&id).ok()
    }

    /// 会话结束、且没有一句在播时释放输出流（TDD-02 §3.8）。
    fn release_playback_if_idle(&mut self) {
        if self.lane.is_none() && !self.machine.speaking() && self.io.playback_handle().is_some() {
            self.io.release_playback();
        }
    }

    /// 输出流没有就打开：电平经二进制 Channel 推给界面，其余播放事件回到编排线程；仲裁者本机静音了
    /// 某一代（系统朗读抢占、「停止说话」键）时回送 [`Input::Preempted`]。
    fn ensure_playback(&mut self) -> bool {
        let forward = self.tx.clone();
        let levels = self.levels.clone();
        let preempt = self.tx.clone();
        self.io.ensure_playback(
            move |event| {
                if let PlaybackEvent::Level(frame) = event {
                    if let Some(channel) = levels.as_ref() {
                        let _ = channel.send(crate::voice_input::voice_level_payload(
                            luna_audio::encode_levels(&[frame]),
                        ));
                    }
                    return true;
                }
                forward.send(Msg::Input(Input::Playback(event))).is_ok()
            },
            move |generation, _| {
                let _ = preempt.send(Msg::Input(Input::Preempted { generation }));
            },
        )
    }

    /// 取一次本人声线（结果经 [`PreviewController::voices_changed`] 回到编排线程）。
    fn load_voices(&self) {
        let app = self.app.clone();
        tauri::async_runtime::spawn(async move {
            super::refresh_voices(&app).await;
        });
    }

    /// 让会话与当前声音一致：声音或语速变了就关旧建新；试听没开、没有能说话的声音或不可用就关。
    fn ensure_lane(&mut self) {
        let available = self.open
            && self.state().is_some_and(|state| {
                super::availability_now(&self.app, &state, crate::cloud::evaluate_for(&self.app))
                    .is_available()
            });
        let wanted = if available { self.voice() } else { None };
        let speed = wanted
            .as_ref()
            .map_or(SpeakSpeed::DEFAULT, |voice| self.io.speed_for(voice));
        let matches = match (&wanted, self.machine.lane()) {
            // 语速是握手参数：设置改了，这条会话就不再是想要的那条（不认语速的声音不受影响）。
            (Some(voice), Some(spec)) => {
                &spec.voice == voice && spec.speed == speed && self.lane.is_some()
            }
            (None, None) => true,
            _ => false,
        };
        if matches {
            return;
        }
        if let Some(old) = self.lane.take() {
            self.queued.push(Input::LaneClosed {
                epoch: old.epoch,
                busy: false,
            });
        }
        if let Some(voice) = wanted {
            self.open_lane(voice, speed);
        }
        let pending = std::mem::take(&mut self.queued);
        for input in pending {
            self.feed(input);
        }
    }

    /// 建一条 Speak 会话：同一个 Provider 实例上先登记、再提交 Job。
    fn open_lane(&mut self, voice: VoiceRef, speed: SpeakSpeed) {
        let tx = self.tx.clone();
        let signal = move |epoch, signal| {
            let input = match signal {
                LaneSignal::Queued => Input::LaneQueued { epoch },
                LaneSignal::Event(event) => Input::Lane { epoch, event },
                LaneSignal::Closed { busy } => Input::LaneClosed { epoch, busy },
            };
            tx.send(Msg::Input(input)).is_ok()
        };
        let Some(lane) = self
            .io
            .open_lane(&voice.id, SpeakPurpose::Preview, speed, signal)
        else {
            return;
        };
        let epoch = lane.epoch;
        self.lane = Some(lane);
        self.queued.push(Input::LaneOpened(LaneSpec {
            voice,
            speed,
            epoch,
        }));
    }

    fn publish(&mut self) {
        let Some(state) = self.state() else {
            return;
        };
        let recording_state = state.recording().state();
        let recording = matches!(
            recording_state.status,
            crate::recording::RecordingStatus::Recording
                | crate::recording::RecordingStatus::Paused
        ) && recording_state.purpose == crate::recording::SessionPurpose::Record;
        let settings = state.settings_snapshot();
        let output_device = settings
            .get_str("voice_clone.output_device")
            .unwrap_or_default();
        let speed = SpeedDto::of(speed_setting(&settings));
        let history_keep =
            super::history::keep_from_setting(settings.get_int(super::history::KEEP_KEY))
                .unwrap_or(0);
        let recording_mix = if recording {
            self.io.recording_mix_now()
        } else {
            None
        };
        let open = self.open;
        let history = if open {
            self.io
                .history()
                .map(|history| history.entries().iter().rev().cloned().collect())
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let snapshot = PreviewSnapshot {
            open,
            voice: self.voice(),
            lane: self.machine.lane_state(),
            speaking: self.machine.speaking(),
            playing_local: self.machine.playing_local(),
            problem: self.machine.problem(),
            sample: super::script::PREVIEW_SAMPLE.to_owned(),
            speed,
            can_save: !recording,
            history,
            history_keep,
            history_keep_max: super::history::KEEP_MAX,
            recording,
            recording_mix,
            notice: self.machine.notice(),
            output_device,
            output_devices: self.devices.clone(),
            saved_path: self.saved_path.clone(),
        };
        let mut current = self
            .snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *current != snapshot {
            *current = snapshot.clone();
            drop(current);
            use tauri_specta::Event as _;
            let _ = snapshot.emit(&self.app);
        }
    }
}

/// 当前线程是不是主线程（全局快捷键与系统朗读的确认都在这里执行）。
fn on_main_thread() -> bool {
    #[cfg(target_os = "macos")]
    {
        objc2::MainThreadMarker::new().is_some()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// 保存用的文件名：只含时间，碰撞时加序号（PRD-22-043）。
#[must_use]
pub fn saved_file_name(stamp: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = format!("{stamp}.wav");
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{stamp}-{n}.wav"))
        .find(|name| !taken(name))
        .unwrap_or(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_range_is_the_registry_range() {
        let spec =
            luna_config::registry::spec(super::super::speak_io::SPEED_KEY).expect("注册表里有语速");
        let luna_config::registry::SettingControl::Number { min, max, step, .. } = spec.control
        else {
            panic!("语速是整数滑块");
        };
        let dto = SpeedDto::of(SpeakSpeed::DEFAULT);
        assert_eq!(
            (min, max, step),
            (i64::from(dto.min), i64::from(dto.max), i64::from(dto.step))
        );
        assert!(matches!(
            spec.default,
            luna_config::registry::SettingDefault::Int(100)
        ));
    }

    #[test]
    fn the_history_limit_is_the_registry_range_and_defaults_to_keeping_everything() {
        let spec = luna_config::registry::spec(super::super::history::KEEP_KEY)
            .expect("注册表里有保留条数");
        let luna_config::registry::SettingControl::Number { min, max, .. } = spec.control else {
            panic!("保留条数是整数");
        };
        assert_eq!((min, max), (0, i64::from(super::super::history::KEEP_MAX)));
        assert!(matches!(
            spec.default,
            luna_config::registry::SettingDefault::Int(0)
        ));
    }

    /// 关着、也没有一句在说：编排线程不定时醒（只等消息）；开着空闲时放慢；在说时 50 ms。
    #[test]
    fn the_orchestrator_sleeps_until_a_message_once_closed_and_idle() {
        assert_eq!(tick_interval(false, false), None);
        assert_eq!(tick_interval(true, false), Some(OPEN_IDLE_TICK));
        assert_eq!(tick_interval(true, true), Some(TICK));
        assert_eq!(
            tick_interval(false, true),
            Some(TICK),
            "离开后还在收尾的一句照样按拍刷新"
        );
    }

    #[test]
    fn saved_names_are_time_only_and_never_collide() {
        assert_eq!(
            saved_file_name("2026-11-30 210503", |_| false),
            "2026-11-30 210503.wav"
        );
        let taken = ["2026-11-30 210503.wav", "2026-11-30 210503-2.wav"];
        assert_eq!(
            saved_file_name("2026-11-30 210503", |n| taken.contains(&n)),
            "2026-11-30 210503-3.wav"
        );
    }
}
