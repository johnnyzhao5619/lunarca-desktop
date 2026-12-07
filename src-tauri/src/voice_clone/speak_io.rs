//! 克隆声发声的共用 IO（试听与会议分身共用，TDD-18 §6.3–§6.5）。
//!
//! 两种模式各有一条编排线程独占自己的状态机；它们共用这里的同一套 IO：发声仲裁（§6.4 ⑤）、
//! 输出流的打开与释放（指定设备不在即失败、不回落默认设备）、本机静音执行者的装卸、Speak 会话的
//! 建立（AI 主干：同一个 `CloudSpeakProvider` 上先登记再提交 `JobKind::Speak`）、「说过的话」、
//! 已播出前缀到会议录音本人轨的混入（§6.5）与语速设置。试听与本场互斥（准入表），同一时刻只有
//! 一方持有输出流。

use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use luna_audio::{PlaybackEvent, PlaybackHandle};
use luna_core::{
    AIProvider as _, Job, JobError, JobEvent, JobKind, JobOrigin, Priority, SpeakPurpose,
    SpeakSpeed, SpeechCommand, SpeechEvent, SpeechRegistration, StreamId, StreamRelease,
    StreamingSpeech as _,
};
use luna_jobqueue::JobSink as _;
use serde::Serialize;
use tauri::{AppHandle, Manager as _};

use super::history::{History, NewTake};
use super::speech_owner::{CloneStart, Voicing};
use super::{CloneOwner, SilenceCause, VoiceCloneRuntime};

/// 录音混入判定（要问 CoreAudio 输出设备的传输类型与数据源）的缓存时长。
const MIX_REFRESH: Duration = Duration::from_secs(1);

/// 录音混入判定的缓存：输入（本人轨处境、输出设备）不变且未过期就复用上一次的结论。
#[derive(Default)]
pub struct MixCache {
    last: Option<(
        Instant,
        Option<crate::recording::OwnTrackStatus>,
        String,
        Option<RecordingMixDto>,
    )>,
}

impl MixCache {
    /// 取判定；需要时调 `compute` 重算。
    pub fn get(
        &mut self,
        now: Instant,
        own_track: Option<crate::recording::OwnTrackStatus>,
        output_device: &str,
        compute: impl FnOnce() -> Option<RecordingMixDto>,
    ) -> Option<RecordingMixDto> {
        if let Some((at, status, device, mix)) = &self.last {
            if *status == own_track
                && device == output_device
                && now.saturating_duration_since(*at) < MIX_REFRESH
            {
                return *mix;
            }
        }
        let mix = compute();
        self.last = Some((now, own_track, output_device.to_owned(), mix));
        mix
    }
}

/// 等系统朗读在主线程确认停下的上限。
pub(super) const TTS_STOP_WAIT: Duration = Duration::from_secs(1);

/// 设置里的语速；没设或不合法（手改了配置）按默认。
pub fn speed_setting(settings: &luna_config::Settings) -> SpeakSpeed {
    settings
        .get_int(SPEED_KEY)
        .and_then(SpeakSpeed::from_percent)
        .unwrap_or_default()
}

/// 语速的设置键（「我的声音」页的语速直接写它）。
pub const SPEED_KEY: &str = "voice_clone.speed";

/// 录音进行中时克隆声与本人轨的关系（界面说明，TDD-18 §6.5）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMixDto {
    /// 判定为数字混入。
    Digital,
    /// 外放：由麦克风拾到的外放声记录。
    Acoustic,
}

/// 一个输出设备。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct OutputDeviceDto {
    /// 稳定 UID。
    pub uid: String,
    /// 显示名。
    pub name: String,
    /// 是否系统默认。
    pub is_default: bool,
}

/// 录音进行中时克隆声与本人轨的关系（TDD-18 §6.5 的判定，读录音控制器的真实处境）。
/// 没有正在录的会议录音段（空闲、暂停、仅系统轨、字幕、跟读）时为 `None`。
fn recording_mix(
    own_track: Option<crate::recording::OwnTrackStatus>,
    output_device: &str,
) -> Option<RecordingMixDto> {
    let own_track = own_track?;
    #[cfg(target_os = "macos")]
    {
        use super::mix_policy::{classify, decide, EchoReference, OwnTrackMix, RecordingKind};
        let uid = (!output_device.is_empty()).then_some(output_device);
        let route = crate::platform::macos::audio_output::output_device_facts(uid)
            .map_or(super::mix_policy::OutputRoute::Undetermined, |facts| {
                classify(&facts)
            });
        let echo = if own_track.vpio {
            EchoReference::Vpio {
                // VPIO 的参考只覆盖系统默认输出：跟随系统默认才算。
                speak_on_default_output: output_device.is_empty(),
            }
        } else {
            EchoReference::None
        };
        decide(RecordingKind::Meeting, route, echo, own_track.muted).map(|mix| match mix {
            OwnTrackMix::Digital => RecordingMixDto::Digital,
            OwnTrackMix::Acoustic => RecordingMixDto::Acoustic,
        })
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (own_track, output_device);
        None
    }
}

/// 已播出前缀（24 kHz 逐块）→ 录音本人轨（16 kHz）的流式转换：每个代次一个有状态的重采样器，
/// 输出首尾相接地落在该代次首块的播放时刻之后。
///
/// > 假设：同一代次内设备连续播放、没有欠载空洞（播放层欠载时补静音、时间轴会被拉长，此处按
/// > 连续换算，偏差随欠载时长增加；克隆声的句子由环形缓冲与工作线程缓冲供给，正常不欠载）。
#[derive(Default)]
struct OwnTrackFeed {
    current: Option<OwnTrackStream>,
}

struct OwnTrackStream {
    generation: u64,
    resampler: luna_audio::SpeakResampler,
    origin: Instant,
    produced: u64,
}

impl OwnTrackFeed {
    /// 喂一块已播出前缀，交出可投递的（时刻，16 kHz 样本）段。
    fn push(
        &mut self,
        generation: u64,
        started_at: Instant,
        pcm: &[i16],
    ) -> Vec<(Instant, Vec<f32>)> {
        if self
            .current
            .as_ref()
            .is_none_or(|s| s.generation != generation)
        {
            let Ok(resampler) = luna_audio::SpeakResampler::new(luna_audio::TARGET_SAMPLE_RATE)
            else {
                self.current = None;
                return Vec::new();
            };
            self.current = Some(OwnTrackStream {
                generation,
                resampler,
                origin: started_at,
                produced: 0,
            });
        }
        let Some(stream) = self.current.as_mut() else {
            return Vec::new();
        };
        match stream.resampler.push(pcm) {
            Ok(out) => stream.take(out).into_iter().collect(),
            Err(_) => {
                self.current = None;
                Vec::new()
            }
        }
    }

    /// 这一代次播完或被停：冲出重采样残余。
    fn finish(&mut self, generation: u64) -> Vec<(Instant, Vec<f32>)> {
        let Some(mut stream) = self.current.take_if(|s| s.generation == generation) else {
            return Vec::new();
        };
        stream
            .resampler
            .finish()
            .ok()
            .and_then(|out| stream.take(out))
            .into_iter()
            .collect()
    }
}

impl OwnTrackStream {
    fn take(&mut self, out: Vec<f32>) -> Option<(Instant, Vec<f32>)> {
        if out.is_empty() {
            return None;
        }
        let at = self.origin
            + std::time::Duration::from_nanos(
                self.produced * 1_000_000_000 / u64::from(luna_audio::TARGET_SAMPLE_RATE),
            );
        self.produced += out.len() as u64;
        Some((at, out))
    }
}

pub fn output_devices() -> Vec<OutputDeviceDto> {
    #[cfg(target_os = "macos")]
    {
        crate::platform::macos::audio_output::list_output_devices()
            .into_iter()
            .map(|d| OutputDeviceDto {
                uid: d.uid,
                name: d.name,
                is_default: d.is_default,
            })
            .collect()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// 这条会话实际用的语速：声线不认语速（`supports_speed = false`）就一律按默认——握手不带 `speed`，
/// 不管设置在几；认的才用设置值。
#[must_use]
pub fn effective_speed(setting: SpeakSpeed, supports_speed: bool) -> SpeakSpeed {
    if supports_speed {
        setting
    } else {
        SpeakSpeed::DEFAULT
    }
}

/// 当前账户的本机合成记录目录（`<应用数据目录>/accounts/<账户键>/voice-clone-history/`）；
/// 没登录为 `None`。
#[must_use]
pub fn history_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    let owner = crate::account_scope::current_in(app)?;
    let data = app.path().app_data_dir().ok()?;
    Some(super::history::dir_for(
        &data,
        &crate::account_scope::account_key(&owner),
    ))
}

/// 按账户存放的本机状态目录（录制的操作 ID、向导进度）；没登录为 `None`。
#[must_use]
pub fn account_dir(app: &AppHandle) -> Option<std::path::PathBuf> {
    let owner = crate::account_scope::current_in(app)?;
    let config = app.path().app_config_dir().ok()?;
    Some(crate::account_scope::marker_dir(&config, &owner))
}

/// 一条 Speak 会话的本机句柄。丢掉它 = 会话结束（关连接、Job 只交用量）。
pub struct SpeakLane {
    /// 会话代次。
    pub epoch: u64,
    command_tx: Sender<SpeechCommand>,
    _release: StreamRelease,
}

impl SpeakLane {
    /// 发一条命令（会话已结束则静默丢弃）。
    pub fn send(&self, command: SpeechCommand) {
        let _ = self.command_tx.send(command);
    }
}

/// Speak 会话 Job 一侧的回报。
pub enum LaneSignal {
    /// 会话池排队中（还没拿到额度）。
    Queued,
    /// 会话事件。
    Event(SpeechEvent),
    /// Job 终态：会话结束。`busy` = 会话池等不到额度而放弃。
    Closed {
        /// 会话池忙。
        busy: bool,
    },
}

/// 一条编排线程持有的克隆声 IO。
pub struct SpeakIo {
    app: AppHandle,
    owner: CloneOwner,
    playback: Arc<Mutex<Option<Arc<PlaybackHandle>>>>,
    /// 本账户的合成记录（第一次用到时按当前账户打开；账户变了重开）。
    history: Option<History>,
    /// 已播出前缀 → 录音本人轨（16 kHz）的流式转换。
    own_track: OwnTrackFeed,
    /// 录音混入判定的缓存。
    mix: MixCache,
    next_epoch: u64,
}

impl SpeakIo {
    /// 新建（输出流未开）。
    #[must_use]
    pub fn new(app: AppHandle, owner: CloneOwner) -> Self {
        Self {
            app,
            owner,
            playback: Arc::new(Mutex::new(None)),
            history: None,
            own_track: OwnTrackFeed::default(),
            mix: MixCache::default(),
            next_epoch: 1,
        }
    }

    /// 应用句柄。
    #[must_use]
    pub fn app(&self) -> &AppHandle {
        &self.app
    }

    /// 应用状态（装配完成前为 `None`）。
    #[must_use]
    pub fn state(&self) -> Option<tauri::State<'_, crate::ipc::AppState>> {
        self.app.try_state::<crate::ipc::AppState>()
    }

    fn runtime(&self) -> Option<tauri::State<'_, VoiceCloneRuntime>> {
        self.app.try_state::<VoiceCloneRuntime>()
    }

    /// 一段刚播出的克隆声：会议录音判定为数字混入时，转到 16 kHz 投进当前录音段的本人轨
    /// （TDD-18 §6.5）；外放、没在录或暂停时不投。
    pub fn route_rendered(&mut self, generation: u64, started_at: Instant, pcm: &[i16]) {
        let digital = self.recording_mix_now() == Some(RecordingMixDto::Digital);
        if !digital {
            self.own_track = OwnTrackFeed::default();
            return;
        }
        let segments = self.own_track.push(generation, started_at, pcm);
        self.deliver_to_own_track(segments);
    }

    /// 这一代播完或被停：冲出本人轨重采样的残余。
    pub fn finish_own_track(&mut self, generation: u64) {
        let tail = self.own_track.finish(generation);
        self.deliver_to_own_track(tail);
    }

    fn deliver_to_own_track(&self, segments: Vec<(Instant, Vec<f32>)>) {
        let Some(state) = self.state() else {
            return;
        };
        for (at, samples) in segments {
            state.recording().deliver_played_speech(at, &samples);
        }
    }

    /// 此刻的录音混入判定（缓存一秒，见 [`MixCache`]）；没在录会议录音为 `None`。
    pub fn recording_mix_now(&mut self) -> Option<RecordingMixDto> {
        let (own_track, output_device) = {
            let state = self.state()?;
            let output_device = state
                .settings_snapshot()
                .get_str("voice_clone.output_device")
                .unwrap_or_default();
            (state.recording().own_track_status(), output_device)
        };
        self.mix.get(Instant::now(), own_track, &output_device, || {
            recording_mix(own_track, &output_device)
        })
    }

    /// 发声仲裁（TDD-18 §6.4 ⑤）：训练录音中拒绝；系统朗读在播则先停它、等主线程确认已停才开声。
    #[must_use]
    pub fn arbitrate(&self, generation: u64) -> bool {
        let Some(runtime) = self.runtime() else {
            return true;
        };
        match runtime.begin_clone(generation) {
            Err(_) => false,
            Ok(CloneStart::Go) => true,
            Ok(CloneStart::StopSystemTtsFirst) => {
                if let Some(state) = self.state() {
                    state.tts_controller().stop(&self.app);
                }
                let deadline = Instant::now() + TTS_STOP_WAIT;
                while Instant::now() < deadline {
                    if runtime.voicing() == (Voicing::Clone { generation }) {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                runtime.clone_ended(generation);
                false
            }
        }
    }

    /// 告诉仲裁者这一代发声结束。
    pub fn voicing_ended(&self, generation: u64) {
        if let Some(runtime) = self.runtime() {
            runtime.clone_ended(generation);
        }
    }

    /// 此刻打开着的输出流。
    #[must_use]
    pub fn playback_handle(&self) -> Option<Arc<PlaybackHandle>> {
        self.playback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// 本机静音某一代（不等网络）。
    pub fn silence(&self, generation: u64) {
        if let Some(playback) = self.playback_handle() {
            playback.stop(generation);
        }
    }

    /// 输出流没有就打开（指定设备不在即失败，不回落默认设备），并装上本机静音的执行者。
    /// 播放事件交给 `forward`（返回 `false` = 编排线程已退出）；仲裁者本机静音了某一代时
    /// 调 `preempted`。
    pub fn ensure_playback(
        &mut self,
        forward: impl Fn(PlaybackEvent) -> bool + Send + 'static,
        preempted: impl Fn(u64, SilenceCause) + Send + Sync + 'static,
    ) -> bool {
        if self.playback_handle().is_some() {
            return true;
        }
        let Some(state) = self.state() else {
            return false;
        };
        let config = super::output_selection(&state);
        let (event_tx, event_rx) = std::sync::mpsc::channel::<PlaybackEvent>();
        let Ok(handle) = luna_audio::start_playback(&config, event_tx) else {
            return false;
        };
        let handle = Arc::new(handle);
        *self
            .playback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::clone(&handle));
        let _ = std::thread::Builder::new()
            .name("luna-voice-clone-playback-events".into())
            .spawn(move || {
                while let Ok(event) = event_rx.recv() {
                    if !forward(event) {
                        return;
                    }
                }
            });
        if let Some(runtime) = self.runtime() {
            let shared = Arc::clone(&self.playback);
            runtime.set_clone_silencer(
                self.owner,
                Box::new(move |generation, cause| {
                    if let Some(playback) = shared
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .as_ref()
                    {
                        playback.stop(generation);
                    }
                    preempted(generation, cause);
                }),
            );
        }
        true
    }

    /// 释放输出流并卸下本机静音的执行者（只卸自己装的）。
    pub fn release_playback(&mut self) {
        if let Some(runtime) = self.runtime() {
            runtime.clear_clone_silencer(self.owner);
        }
        *self
            .playback
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// 本账户的合成记录：账户变了（或第一次用）就按当前账户重开；没登录为 `None`。
    pub fn history(&mut self) -> Option<&mut History> {
        let dir = history_dir(&self.app)?;
        if self.history.as_ref().is_none_or(|h| h.dir() != dir) {
            let history = History::open(dir);
            history.sweep();
            self.history = Some(history);
        }
        self.history.as_mut()
    }

    /// 收尾时作废内存里这份记录（盘上的不动，换账户回来还在）。
    pub fn forget_history(&mut self) {
        self.history = None;
    }

    /// 保留最近多少条（`None` = 全部保留）。
    #[must_use]
    pub fn history_keep(&self) -> Option<u32> {
        self.state().and_then(|state| {
            super::history::keep_from_setting(
                state.settings_snapshot().get_int(super::history::KEEP_KEY),
            )
        })
    }

    /// 存一句进本机合成记录（失败只报错误种类，不记正文与音频）。
    pub fn store_take(&mut self, take: NewTake, pcm: &[i16]) {
        let keep = self.history_keep();
        let now = u32::try_from(chrono::Utc::now().timestamp()).unwrap_or(u32::MAX);
        if let Some(history) = self.history() {
            if let Err(err) = history.add(take, pcm, now, keep) {
                eprintln!("[语音克隆] 本机合成记录写入失败：{:?}", err.kind());
            }
        }
    }

    /// 这条声线此刻实际用的语速（设置值；声线不认语速时按默认）。
    #[must_use]
    pub fn speed_for(&self, voice: &super::preview_mode::VoiceRef) -> SpeakSpeed {
        let setting = self.state().map_or(SpeakSpeed::DEFAULT, |state| {
            speed_setting(&state.settings_snapshot())
        });
        effective_speed(setting, voice.supports_speed)
    }

    /// 建一条 Speak 会话：同一个 Provider 实例上先登记、再提交 Job。会话池排队、会话事件与 Job
    /// 终态都经 `signal` 回报（返回 `false` = 编排线程已退出）。Speak 没装配时为 `None`。
    pub fn open_lane(
        &mut self,
        voice_id: &str,
        purpose: SpeakPurpose,
        speed: SpeakSpeed,
        signal: impl Fn(u64, LaneSignal) -> bool + Clone + Send + 'static,
    ) -> Option<SpeakLane> {
        let state = self.state()?;
        let provider = state.speak_provider()?;
        let stream = StreamId::new();
        let SpeechRegistration {
            command_tx,
            event_rx,
            release,
        } = provider.register_speech(stream);
        let mut job = Job::new(
            JobKind::Speak {
                stream,
                voice: voice_id.to_owned(),
                purpose,
                speed,
            },
            JobOrigin::VoiceClone,
        );
        job.priority = Priority::Interactive;
        job.routing.preferred_provider = Some(provider.id());
        let mut handle = state.queue_handle().submit(job);
        let epoch = self.next_epoch;
        self.next_epoch += 1;

        let jobs = signal.clone();
        tauri::async_runtime::spawn(async move {
            let mut busy = false;
            while let Some(event) = handle.recv().await {
                match event {
                    JobEvent::AdmissionDelayed { .. } => {
                        let _ = jobs(epoch, LaneSignal::Queued);
                    }
                    JobEvent::Failed(JobError::LocalSessionBusy { .. }) => busy = true,
                    _ => {}
                }
            }
            let _ = jobs(epoch, LaneSignal::Closed { busy });
        });
        let _ = std::thread::Builder::new()
            .name("luna-voice-clone-speech-events".into())
            .spawn(move || {
                while let Ok(event) = event_rx.recv() {
                    if !signal(epoch, LaneSignal::Event(event)) {
                        return;
                    }
                }
            });
        Some(SpeakLane {
            epoch,
            command_tx,
            _release: release,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_setting_is_read_as_is_and_anything_off_the_grid_falls_back_to_normal() {
        let mut settings = luna_config::Settings::new();
        assert_eq!(speed_setting(&settings), SpeakSpeed::DEFAULT, "没设 = 1.0");
        settings.set(SPEED_KEY, 85_i64);
        assert_eq!(speed_setting(&settings).percent(), 85);
        for odd in [87_i64, 60, 130] {
            settings.set(SPEED_KEY, odd);
            assert_eq!(speed_setting(&settings), SpeakSpeed::DEFAULT, "{odd}");
        }
    }

    #[test]
    fn voices_without_speed_support_always_handshake_at_the_default_speed() {
        let slow = SpeakSpeed::from_percent(80).unwrap();
        let fixed = effective_speed(slow, false);
        assert_eq!(fixed, SpeakSpeed::DEFAULT);
        assert_eq!(fixed.query_value(), None, "握手不带 speed");
        assert_eq!(effective_speed(slow, true), slow);
    }

    #[test]
    fn the_recording_mix_verdict_is_cached_for_a_second() {
        let status = Some(crate::recording::OwnTrackStatus {
            muted: false,
            vpio: false,
        });
        let calls = std::cell::Cell::new(0);
        let compute = || {
            calls.set(calls.get() + 1);
            Some(RecordingMixDto::Digital)
        };
        let mut cache = MixCache::default();
        let t = Instant::now();
        assert_eq!(
            cache.get(t, status, "", compute),
            Some(RecordingMixDto::Digital)
        );
        cache.get(t + Duration::from_millis(900), status, "", compute);
        assert_eq!(calls.get(), 1, "一秒内复用");
        cache.get(t + Duration::from_millis(900), status, "uid-2", compute);
        assert_eq!(calls.get(), 2, "换了输出设备就重算");
        cache.get(t + Duration::from_millis(1_950), status, "uid-2", compute);
        assert_eq!(calls.get(), 3, "过期重算");
    }

    /// 已播出前缀逐块转到 16 kHz：首尾相接、落在首块时刻之后；换代次重置；收尾冲出残余，
    /// 总长恰好是源长度 × 16/24。
    #[test]
    fn played_prefix_chunks_stream_into_the_own_track_contiguously() {
        let mut feed = OwnTrackFeed::default();
        let origin = Instant::now();
        let mut total = 0usize;
        let mut segments = feed.push(1, origin, &vec![1_000i16; 2_400]);
        segments.extend(feed.push(
            1,
            origin + std::time::Duration::from_millis(100),
            &vec![1_000i16; 2_400],
        ));
        segments.extend(feed.finish(1));
        let mut expected_at = origin;
        for (at, samples) in &segments {
            assert_eq!(*at, expected_at, "首尾相接");
            expected_at +=
                std::time::Duration::from_nanos(samples.len() as u64 * 1_000_000_000 / 16_000);
            total += samples.len();
        }
        assert_eq!(total, 3_200);
        assert!(feed.finish(1).is_empty(), "已收尾");

        // 换代次：重新以新代次首块为原点。
        let later = origin + std::time::Duration::from_secs(3);
        let _ = feed.push(2, later, &vec![0i16; 2_400]);
        let tail = feed.finish(2);
        assert!(tail.iter().all(|(at, _)| *at >= later));
    }

    #[test]
    fn without_a_live_meeting_recording_part_there_is_no_mix_decision() {
        assert_eq!(recording_mix(None, ""), None);
    }
}
