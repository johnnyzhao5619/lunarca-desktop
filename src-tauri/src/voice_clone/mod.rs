//! 语音克隆一方应用的 Rust 编排（ADR-180、TDD-18 §6）。前端只发命令、订阅状态（ADR-003）。
//!
//! 本模块此刻承载与模式无关的那一层：
//! - [`admission`]：模式准入表（TDD-18 §6.3，Rust 单一所有者裁决）；
//! - [`speech_owner`]：克隆声与系统朗读的发声仲裁（§6.4 ⑤）；
//! - [`account_state`]：按账户隔离的本机状态（§6.1）；
//! - [`surface`]：设置向导与会议分身首页的两态判定（§6.7），随 `voice_clone://state` 下发；
//! - [`VoiceCloneRuntime`]：上面三者的唯一持有者，以及应用收尾钩子（停用、卸载、换账户、
//!   切换部署、进入严格本地、撤权共用一个入口，§6.1「收尾钩子」）。

pub mod account_state;
pub mod admission;
pub mod availability;
pub mod connect;
pub mod history;
pub mod mix_policy;
pub mod phrases;
pub mod preview_mode;
pub mod preview_runtime;
pub mod script;
pub mod speak_io;
pub mod speech_owner;
pub mod surface;
pub mod training;
pub mod twin_mode;
pub mod twin_runtime;

use std::sync::Mutex;

use admission::{Activity, Effect, Rejection, Request};
use speech_owner::{CloneStart, SpeechOwner, TtsStart, Voicing, VoicingBlocked};

/// 本应用的 id（单一事实源是 `luna_config::apps` 的清单）。
pub const APP_ID: &str = luna_config::apps::VOICE_CLONE_APP.id;

/// 会议分身浮窗的窗口标签（前端 `App.tsx` 按同一字面量路由；清单 `windows` 里同名）。
pub const TWIN_PANEL_LABEL: &str = "voice-clone-twin";

/// 为什么收尾（只影响日志与之后要不要重取权益，收尾动作本身一律相同）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeardownReason {
    /// 用户暂时停用本应用。
    Disabled,
    /// 用户卸载本应用。
    Uninstalled,
    /// 账户身份变了（登录 / 退出 / 换账户）或切换了部署。
    AccountChanged,
    /// 进入严格本地。
    StrictLocal,
    /// 使用资格失效（`capability_not_allowed` / `account_frozen`）：收尾后重取一次权益。
    EntitlementRevoked,
}

/// 收尾时被收回的东西（给调用方与测试看：哪些模式确实被结束了）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TeardownReport {
    /// 收尾前的会话代次；收尾后它及之前的一切回调都作废。
    pub retired_generation: u64,
    /// 收尾时试听是否开着。
    pub preview_was_open: bool,
    /// 收尾时本场是否进行中。
    pub twin_was_active: bool,
    /// 收尾时是否在训练录音。
    pub training_was_active: bool,
    /// 收尾时正在发声的克隆代次（已作废，须本机静音）。
    pub silenced_clone: Option<u64>,
}

/// 此刻在进行的、不归本应用管的活动（由调用方从麦克风仲裁与系统朗读控制器读出）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExternalActivity {
    /// 会议录音进行中。
    pub meeting_recording: bool,
    /// 语音输入进行中。
    pub voice_input: bool,
    /// 系统朗读在播（暂停不算）。
    pub system_tts_playing: bool,
}

#[derive(Debug, Default)]
struct Inner {
    /// 会话代次：收尾一次加一，旧代次的后台完成回调一律不得恢复旧态。
    generation: u64,
    preview_open: bool,
    /// 本场进行中（会议分身）。
    twin: bool,
    training: bool,
    speech: SpeechOwner,
    /// 上一次见到的账户键（`None` = 未登录）；变化即收尾。
    account_key: Option<String>,
    strict_local: bool,
    /// 上一次合成的可用性（`None` = 还没合成过）。
    verdict: Option<availability::VoiceCloneAvailability>,
}

/// 可用性的一次变化。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VerdictChange {
    /// 与上一次不同（含第一次合成）。
    pub changed: bool,
    /// 从可用变为不可用。
    pub lost: bool,
}

/// 克隆声被仲裁者本机静音的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilenceCause {
    /// 「停止说话」快捷键。
    StopKey,
    /// 用户开始或继续系统朗读（取消原因 `tts_preempted`）。
    SystemTts,
    /// 训练录音开始或应用收尾。
    Retired,
}

/// 持有输出流、装上本机静音执行者的一方（试听与本场互斥，同一时刻只有一方）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloneOwner {
    /// 试听。
    Preview,
    /// 会议分身。
    Twin,
}

/// 本机静音某一代克隆声的执行者（由播放编排装上；没装 = 当前没有克隆声在播）。
pub type CloneSilencer = Box<dyn Fn(u64, SilenceCause) + Send + Sync>;

/// 收尾时还要收回的其他模式（训练控制器等），按原因各自决定保留什么。
type TeardownListener = Box<dyn Fn(TeardownReason) + Send + Sync>;

/// 语音克隆的运行时（Tauri 托管状态，单一所有者）。
#[derive(Default)]
pub struct VoiceCloneRuntime {
    inner: Mutex<Inner>,
    silencer: Mutex<Option<(CloneOwner, CloneSilencer)>>,
    listeners: Mutex<Vec<TeardownListener>>,
}

impl std::fmt::Debug for VoiceCloneRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoiceCloneRuntime")
            .field("inner", &self.inner)
            .finish_non_exhaustive()
    }
}

impl VoiceCloneRuntime {
    /// 新建（空闲）。
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// 当前会话代次。
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    /// 此刻在进行的全部活动（准入表的行）。
    #[must_use]
    pub fn activities(&self, external: ExternalActivity) -> Vec<Activity> {
        let inner = self.lock();
        let mut rows = Vec::new();
        if inner.training {
            rows.push(Activity::TrainingRecording);
        }
        if inner.preview_open {
            rows.push(Activity::PreviewOpen);
        }
        if inner.twin {
            rows.push(Activity::TwinSession);
        }
        if external.meeting_recording {
            rows.push(Activity::MeetingRecording);
        }
        if external.voice_input {
            rows.push(Activity::VoiceInput);
        }
        if external.system_tts_playing {
            rows.push(Activity::SystemTtsPlaying);
        }
        rows
    }

    /// 按准入表裁决一个新请求。
    ///
    /// # Errors
    /// 准入表拒绝。
    pub fn admit(
        &self,
        external: ExternalActivity,
        request: Request,
    ) -> Result<Vec<Effect>, Rejection> {
        admission::admit(&self.activities(external), request)
    }

    /// 此刻在不在可发声的模式里（「停止说话」快捷键只在这时注册，PRD-22-037）。
    #[must_use]
    pub fn can_voice(&self) -> bool {
        let inner = self.lock();
        inner.preview_open || inner.twin
    }

    /// 此刻谁在发声。
    #[must_use]
    pub fn voicing(&self) -> Voicing {
        self.lock().speech.voicing()
    }

    /// 「停止说话」：本机静音此刻正在发声的克隆声（系统朗读不归这里停）。返回被停的代次。
    pub fn stop_voicing(&self) -> Option<u64> {
        let generation = match self.lock().speech.voicing() {
            Voicing::Clone { generation } | Voicing::CloneAwaitingTtsStop { generation } => {
                generation
            }
            Voicing::Idle | Voicing::SystemTts => return None,
        };
        self.silence_clone(generation, SilenceCause::StopKey);
        self.clone_ended(generation);
        Some(generation)
    }

    /// 试听打开 / 离开。
    pub fn set_preview_open(&self, open: bool) {
        self.lock().preview_open = open;
    }

    /// 本场开始 / 结束。
    pub fn set_twin_active(&self, active: bool) {
        self.lock().twin = active;
    }

    /// 训练录音开始 / 结束。开始时返回须立即停掉的发声方；克隆声在这里当场本机静音——发声方
    /// 此刻已换成空闲，调用方事后再按发声方去停就找不到是哪一代了。系统朗读由调用方停。
    pub fn set_training(&self, training: bool) -> Voicing {
        let before = {
            let mut inner = self.lock();
            inner.training = training;
            inner.speech.set_training(training)
        };
        if let Voicing::Clone { generation } | Voicing::CloneAwaitingTtsStop { generation } = before
        {
            self.silence_clone(generation, SilenceCause::Retired);
        }
        before
    }

    /// 克隆声要开口。
    ///
    /// # Errors
    /// 训练录音进行中。
    pub fn begin_clone(&self, generation: u64) -> Result<CloneStart, VoicingBlocked> {
        self.lock().speech.begin_clone(generation)
    }

    /// 克隆声这一代结束。
    pub fn clone_ended(&self, generation: u64) {
        self.lock().speech.clone_ended(generation);
    }

    /// 装上本机静音克隆声的执行者（播放编排打开输出流时装）。
    pub fn set_clone_silencer(&self, owner: CloneOwner, silencer: CloneSilencer) {
        *self
            .silencer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some((owner, silencer));
    }

    /// 卸下执行者（释放输出流时）：只卸这一方自己装的。
    pub fn clear_clone_silencer(&self, owner: CloneOwner) {
        let mut slot = self
            .silencer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.as_ref().is_some_and(|(held, _)| *held == owner) {
            *slot = None;
        }
    }

    fn silence_clone(&self, generation: u64, cause: SilenceCause) {
        if let Some((_, silencer)) = self
            .silencer
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            silencer(generation, cause);
        }
    }

    /// 用户开始或继续系统朗读（系统朗读控制器在开播前调用）。克隆声在播时先在这里把它
    /// 本机静音（取消原因 `tts_preempted`），返回后朗读才开声。
    ///
    /// # Errors
    /// 训练录音进行中。
    pub fn begin_system_tts(&self) -> Result<TtsStart, VoicingBlocked> {
        let decision = self.lock().speech.begin_system_tts()?;
        if let TtsStart::StopCloneFirst { generation } = decision {
            self.silence_clone(generation, SilenceCause::SystemTts);
        }
        Ok(decision)
    }

    /// 主线程确认系统朗读已停或已暂停。返回此刻可以开声的克隆代次。
    pub fn system_tts_stopped(&self) -> Option<u64> {
        self.lock().speech.system_tts_stopped()
    }

    /// 收尾钩子：先作废代次并本机静音，再收回全部模式。停用、卸载、云栈重配与撤权共用。
    ///
    /// 只清本机运行态；库文件、账户声线与按账户保存的选择都不动（重新启用从空闲开始）。
    pub fn teardown(&self, reason: TeardownReason) -> TeardownReport {
        let report = self.retire(reason);
        if let Some(generation) = report.silenced_clone {
            self.silence_clone(generation, SilenceCause::Retired);
        }
        for listener in self
            .listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
        {
            listener(reason);
        }
        report
    }

    /// 登记一个收尾监听（启动装配时登记一次）。
    pub fn add_teardown_listener(&self, listener: TeardownListener) {
        self.listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(listener);
    }

    fn retire(&self, reason: TeardownReason) -> TeardownReport {
        let mut inner = self.lock();
        let silenced_clone = match inner.speech.voicing() {
            Voicing::Clone { generation } | Voicing::CloneAwaitingTtsStop { generation } => {
                Some(generation)
            }
            Voicing::Idle | Voicing::SystemTts => None,
        };
        let report = TeardownReport {
            retired_generation: inner.generation,
            preview_was_open: inner.preview_open,
            twin_was_active: inner.twin,
            training_was_active: inner.training,
            silenced_clone,
        };
        inner.generation += 1;
        inner.preview_open = false;
        inner.twin = false;
        inner.training = false;
        // 系统朗读不归本应用管：只把克隆声这一侧清掉，朗读照常。
        let tts_playing = inner.speech.voicing() == Voicing::SystemTts;
        inner.speech = SpeechOwner::default();
        if tts_playing {
            let _ = inner.speech.begin_system_tts();
        }
        eprintln!(
            "[语音克隆] 收尾 reason={reason:?} 代次 {} → {}",
            report.retired_generation, inner.generation
        );
        report
    }

    /// 记下最新可用性：报告它变了没有、是否从可用变为不可用（调用方据此广播与收尾）。
    pub fn note_verdict(&self, verdict: availability::VoiceCloneAvailability) -> VerdictChange {
        let mut inner = self.lock();
        let previous = inner.verdict;
        inner.verdict = Some(verdict);
        VerdictChange {
            changed: previous != Some(verdict),
            lost: previous.is_some_and(availability::VoiceCloneAvailability::is_available)
                && !verdict.is_available(),
        }
    }

    /// 云栈重配时调用：账户身份（含部署）变了或进入严格本地即收尾。返回是否收尾。
    pub fn on_cloud_reconfigured(
        &self,
        account_key: Option<String>,
        strict_local: bool,
    ) -> Option<TeardownReport> {
        let reason = {
            let mut inner = self.lock();
            let account_changed = inner.account_key != account_key;
            let entered_strict_local = strict_local && !inner.strict_local;
            inner.account_key = account_key;
            inner.strict_local = strict_local;
            if entered_strict_local {
                Some(TeardownReason::StrictLocal)
            } else if account_changed {
                Some(TeardownReason::AccountChanged)
            } else {
                None
            }
        };
        reason.map(|reason| self.teardown(reason))
    }
}

/// 按 TDD-18 §6.2 合成此刻的可用性（单一合成点：IPC 查询与云栈重配都走这里）。
#[must_use]
pub fn availability_now(
    app: &tauri::AppHandle,
    state: &crate::ipc::AppState,
    availability: crate::cloud::CloudAvailability,
) -> availability::VoiceCloneAvailability {
    use tauri::Manager as _;
    let cloud = app.try_state::<luna_cloud::commands::CloudState>();
    let facts = availability::AvailabilityFacts {
        app_enabled: luna_config::apps::is_enabled(&state.settings_snapshot(), APP_ID),
        strict_local: availability == crate::cloud::CloudAvailability::BlockedByStrictLocal,
        signed_in: availability.allowed(),
        official_cloud: state.cloud_server().official,
        deployment_declares_speak: state.server_declares("speak"),
        speak_entitled: cloud
            .as_ref()
            .is_some_and(|cloud| cloud.0.speak_entitlement().is_some()),
        account_erasing: luna_cloud::erasure::frozen_means_erasing(),
    };
    availability::VoiceCloneAvailability::from_facts(facts)
}

/// 云栈重配时按 TDD-18 §6.2 合成可用性，注册或解除 [`luna_provider::speak_cloud::CloudSpeakProvider`]
/// （`Capability::Speak` 唯一的宣告者）。从可用变为不可用即收尾：撤权、降档、部署关掉 Speak 都走这里。
/// 可用性变了就广播 `voice_clone://state`；可用而本人声线还没取过时去取一次（两态要它）。
pub fn refresh_speak_provider(
    app: &tauri::AppHandle,
    state: &crate::ipc::AppState,
    availability: crate::cloud::CloudAvailability,
    bearer: std::sync::Arc<dyn luna_provider::asr_remote::BearerSource>,
) -> availability::VoiceCloneAvailability {
    use tauri::Manager as _;
    use tauri_specta::Event as _;
    let verdict = availability_now(app, state, availability);
    state.assemble_speak_provider(verdict.is_available(), &state.cloud_server().origin, bearer);
    if let Some(runtime) = app.try_state::<VoiceCloneRuntime>() {
        let change = runtime.note_verdict(verdict);
        if change.lost {
            runtime.teardown(TeardownReason::EntitlementRevoked);
        }
        if change.changed {
            let _ = state_now(app, state).emit(app);
        }
    }
    if verdict.is_available() && known_voices(app).is_none() {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            refresh_voices(&app).await;
        });
    }
    verdict
}

/// 应用装上、启用、停用或卸载之后重算一次（这几步不经云栈重配）。
pub fn refresh_after_app_change(app: &tauri::AppHandle, state: &crate::ipc::AppState) {
    let bearer: std::sync::Arc<dyn luna_provider::asr_remote::BearerSource> =
        std::sync::Arc::new(crate::cloud_bearer::CloudBearer::new(app.clone()));
    refresh_speak_provider(app, state, crate::cloud::evaluate_for(app), bearer);
}

/// 语音克隆的状态快照——`voice_clone_state` 的返回值与 `voice_clone://state` 事件负载（低频）。
/// 两态由 Rust 判定（TDD-18 §6.7），前端只按它选向导或首页。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, specta::Type, tauri_specta::Event)]
#[tauri_specta(event_name = "voice_clone://state")]
pub struct VoiceCloneStateChanged {
    /// 可用性与不可用的原因。
    pub availability: availability::VoiceCloneAvailability,
    /// 向导还是首页（不可用或本人声线还没取到时为 `None`）。
    pub surface: Option<surface::Surface>,
    /// 向导步骤（首页为 `None`）。
    pub setup_step: Option<surface::SetupStep>,
    /// 回到录制的原因。
    pub setup_reason: Option<surface::SetupReason>,
    /// 当前声线。
    pub voice: Option<training::VoiceRow>,
    /// 替换中的声线（重新录制在途；旧声音照常试听与使用）。
    pub replacement: Option<training::VoiceRow>,
    /// 新录制的去向（暂停录制为 `None`）。
    pub training_provider: Option<training::TrainingProvider>,
}

/// 本人声线（上一次取到的；没取过或收尾后为 `None`）。零网络。
#[must_use]
pub fn known_voices(app: &tauri::AppHandle) -> Option<Vec<luna_cloud::voice::VoiceDto>> {
    use tauri::Manager as _;
    app.try_state::<std::sync::Arc<training::TrainingController>>()?
        .known_voices()
}

/// 权益里的录制去向。
#[must_use]
pub fn training_provider(app: &tauri::AppHandle) -> Option<training::TrainingProvider> {
    use tauri::Manager as _;
    let cloud = app.try_state::<luna_cloud::commands::CloudState>()?;
    let speak = cloud.0.speak_entitlement()?;
    training::TrainingProvider::parse(speak.training_provider()?)
}

/// 此刻的状态快照（单一合成点：命令、可用性变化、声线刷新与向导进度都走这里）。
#[must_use]
pub fn state_now(app: &tauri::AppHandle, state: &crate::ipc::AppState) -> VoiceCloneStateChanged {
    let availability = availability_now(app, state, crate::cloud::evaluate_for(app));
    let voices = availability
        .is_available()
        .then(|| known_voices(app))
        .flatten();
    let Some(voices) = voices else {
        return VoiceCloneStateChanged {
            availability,
            surface: None,
            setup_step: None,
            setup_reason: None,
            voice: None,
            replacement: None,
            training_provider: None,
        };
    };
    let progress = speak_io::account_dir(app)
        .map(|dir| account_state::load(&dir).setup)
        .unwrap_or_default();
    let decision = surface::decide(&voices, progress);
    VoiceCloneStateChanged {
        availability,
        surface: Some(decision.surface),
        setup_step: decision.setup_step,
        setup_reason: decision.setup_reason,
        voice: surface::current_voice(&voices).map(training::VoiceRow::of),
        replacement: surface::replacement_voice(&voices).map(training::VoiceRow::of),
        training_provider: training_provider(app),
    }
}

/// 广播状态快照。
pub fn emit_state(app: &tauri::AppHandle) {
    use tauri::Manager as _;
    use tauri_specta::Event as _;
    if let Some(state) = app.try_state::<crate::ipc::AppState>() {
        let _ = state_now(app, &state).emit(app);
    }
}

/// 取一次本人声线：记进训练控制器（唯一的一份），再通知试听与两态。取不到时保留上一次的。
pub async fn refresh_voices(app: &tauri::AppHandle) {
    use tauri::Manager as _;
    let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() else {
        return;
    };
    let Ok(voices) = cloud.0.voices(true).await else {
        return;
    };
    if let Some(training) = app.try_state::<std::sync::Arc<training::TrainingController>>() {
        training.set_voices(voices.clone());
    }
    if let Some(preview) = app.try_state::<preview_runtime::PreviewController>() {
        preview.voices_changed(voices);
    }
    emit_state(app);
}

/// 输出设备设置：空串 = 跟随系统默认；否则按 UID 解析，不在即按名字找不到（不回落默认）。
pub(crate) fn output_selection(state: &crate::ipc::AppState) -> luna_audio::PlaybackConfig {
    let uid = state
        .settings_snapshot()
        .get_str("voice_clone.output_device")
        .filter(|uid| !uid.is_empty());
    #[cfg(target_os = "macos")]
    let resolved = crate::platform::macos::audio_output::resolve_output(uid.as_deref());
    #[cfg(not(target_os = "macos"))]
    let resolved: Option<()> = None;
    #[cfg(target_os = "macos")]
    if let Some(resolved) = resolved {
        return luna_audio::PlaybackConfig {
            device: match uid {
                None => luna_audio::OutputDeviceSelection::SystemDefault,
                Some(_) => luna_audio::OutputDeviceSelection::Named(resolved.name),
            },
            latency: resolved.latency.compensation(),
        };
    }
    #[cfg(not(target_os = "macos"))]
    let _ = resolved;
    luna_audio::PlaybackConfig {
        device: match uid {
            None => luna_audio::OutputDeviceSelection::SystemDefault,
            // 指定的设备不在：给一个必然找不到的名字，播放层如实报设备不可用。
            Some(uid) => luna_audio::OutputDeviceSelection::Named(uid),
        },
        latency: std::time::Duration::ZERO,
    }
}

/// 应用入口收回时的分派：只有本应用有运行态要收尾（其他一方应用的窗口收回由
/// `ipc::apps` 照旧处理）。
pub fn on_app_retracted(app: &tauri::AppHandle, id: &str, reason: TeardownReason) {
    use tauri::Manager as _;
    if id != APP_ID {
        return;
    }
    if let Some(runtime) = app.try_state::<VoiceCloneRuntime>() {
        runtime.teardown(reason);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teardown_retires_the_generation_and_returns_to_idle_but_keeps_system_tts() {
        let runtime = VoiceCloneRuntime::new();
        runtime.set_preview_open(true);
        assert_eq!(runtime.begin_clone(7), Ok(CloneStart::Go));
        let report = runtime.teardown(TeardownReason::Disabled);
        assert_eq!(
            report,
            TeardownReport {
                retired_generation: 0,
                preview_was_open: true,
                twin_was_active: false,
                training_was_active: false,
                silenced_clone: Some(7),
            }
        );
        assert_eq!(runtime.generation(), 1);
        assert!(runtime.activities(ExternalActivity::default()).is_empty());

        // 朗读在播时收尾：朗读照常，下一次克隆发声仍要先停它。
        assert_eq!(runtime.begin_system_tts(), Ok(TtsStart::Go));
        runtime.teardown(TeardownReason::Uninstalled);
        assert_eq!(runtime.begin_clone(9), Ok(CloneStart::StopSystemTtsFirst));
    }

    #[test]
    fn cloud_reconfiguration_tears_down_only_on_identity_change_or_strict_local() {
        let runtime = VoiceCloneRuntime::new();
        assert!(
            runtime
                .on_cloud_reconfigured(Some("acct-a".into()), false)
                .is_some(),
            "首次见到账户（未登录 → 登录）即视为身份变化"
        );
        assert!(
            runtime
                .on_cloud_reconfigured(Some("acct-a".into()), false)
                .is_none(),
            "同一账户的重配（刷新目录、换钥）不收尾"
        );
        assert!(runtime
            .on_cloud_reconfigured(Some("acct-b".into()), false)
            .is_some());
        assert!(runtime
            .on_cloud_reconfigured(Some("acct-b".into()), true)
            .is_some());
        assert!(
            runtime
                .on_cloud_reconfigured(Some("acct-b".into()), true)
                .is_none(),
            "已在严格本地，不重复收尾"
        );
        assert!(
            runtime.on_cloud_reconfigured(None, true).is_some(),
            "退出登录"
        );
    }

    #[test]
    fn system_tts_and_teardown_silence_the_clone_through_the_installed_silencer() {
        let runtime = VoiceCloneRuntime::new();
        let silenced = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&silenced);
        runtime.set_clone_silencer(
            CloneOwner::Preview,
            Box::new(move |generation, cause| {
                sink.lock().unwrap().push((generation, cause));
            }),
        );
        assert_eq!(runtime.begin_clone(2), Ok(CloneStart::Go));
        assert_eq!(
            runtime.begin_system_tts(),
            Ok(TtsStart::StopCloneFirst { generation: 2 })
        );
        assert_eq!(runtime.system_tts_stopped(), None);
        assert_eq!(runtime.begin_clone(3), Ok(CloneStart::Go));
        runtime.teardown(TeardownReason::EntitlementRevoked);
        assert_eq!(
            *silenced.lock().unwrap(),
            vec![(2, SilenceCause::SystemTts), (3, SilenceCause::Retired)]
        );
    }

    #[test]
    fn the_stop_key_silences_only_the_clone_and_only_while_a_voicing_mode_is_open() {
        let runtime = VoiceCloneRuntime::new();
        assert!(!runtime.can_voice());
        runtime.set_preview_open(true);
        assert!(runtime.can_voice());
        let silenced = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&silenced);
        runtime.set_clone_silencer(
            CloneOwner::Preview,
            Box::new(move |g, _| sink.lock().unwrap().push(g)),
        );
        assert_eq!(runtime.stop_voicing(), None, "没人在说");
        assert_eq!(runtime.begin_clone(4), Ok(CloneStart::Go));
        assert_eq!(runtime.stop_voicing(), Some(4));
        assert_eq!(*silenced.lock().unwrap(), vec![4]);
        assert_eq!(runtime.begin_system_tts(), Ok(TtsStart::Go));
        assert_eq!(runtime.stop_voicing(), None, "系统朗读不归这把键停");
    }

    #[test]
    fn losing_availability_is_reported_once_and_every_change_is_announced() {
        use availability::VoiceCloneAvailability as V;
        let runtime = VoiceCloneRuntime::new();
        let first = runtime.note_verdict(V::NoEntitlement);
        assert!(
            first.changed && !first.lost,
            "从来没可用过，不算失去；第一次合成要广播"
        );
        assert!(runtime.note_verdict(V::Available).changed);
        let revoked = runtime.note_verdict(V::NoEntitlement);
        assert!(revoked.changed && revoked.lost, "撤权：可用 → 不可用");
        let same = runtime.note_verdict(V::NoEntitlement);
        assert!(!same.changed && !same.lost);
    }

    /// 开始训练录音时正在说的克隆声当场静音（之前先把发声方换成空闲、再按发声方去停，停了个寂寞）。
    #[test]
    fn starting_training_silences_the_clone_that_is_speaking() {
        let runtime = VoiceCloneRuntime::new();
        let silenced = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&silenced);
        runtime.set_clone_silencer(
            CloneOwner::Preview,
            Box::new(move |g, _| sink.lock().unwrap().push(g)),
        );
        assert_eq!(runtime.begin_clone(7), Ok(CloneStart::Go));
        assert_eq!(runtime.set_training(true), Voicing::Clone { generation: 7 });
        assert_eq!(*silenced.lock().unwrap(), vec![7]);
        assert_eq!(runtime.voicing(), Voicing::Idle);
    }

    #[test]
    fn training_blocks_tts_and_test_speech_through_the_runtime() {
        let runtime = VoiceCloneRuntime::new();
        runtime.set_preview_open(true);
        assert_eq!(runtime.set_training(true), Voicing::Idle);
        assert_eq!(
            runtime.admit(ExternalActivity::default(), Request::PreviewSpeech),
            Err(Rejection::TrainingInProgress)
        );
        assert_eq!(
            runtime.admit(ExternalActivity::default(), Request::SystemTts),
            Err(Rejection::TrainingInProgress)
        );
        assert_eq!(
            runtime.begin_system_tts(),
            Err(VoicingBlocked::TrainingInProgress)
        );
        runtime.set_training(false);
        assert_eq!(
            runtime.admit(
                ExternalActivity {
                    system_tts_playing: true,
                    ..ExternalActivity::default()
                },
                Request::PreviewSpeech
            ),
            Ok(vec![Effect::StopSystemTts])
        );
    }

    /// 试听释放输出流时不会卸掉本场装的执行者；本场进行中「停止说话」键照样注册。
    #[test]
    fn each_owner_only_clears_its_own_silencer_and_the_twin_can_voice() {
        let runtime = VoiceCloneRuntime::new();
        runtime.set_twin_active(true);
        assert!(runtime.can_voice());
        assert_eq!(
            runtime.activities(ExternalActivity::default()),
            vec![Activity::TwinSession]
        );
        let silenced = std::sync::Arc::new(Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&silenced);
        runtime.set_clone_silencer(
            CloneOwner::Twin,
            Box::new(move |g, cause| sink.lock().unwrap().push((g, cause))),
        );
        runtime.clear_clone_silencer(CloneOwner::Preview);
        assert_eq!(runtime.begin_clone(5), Ok(CloneStart::Go));
        assert_eq!(runtime.stop_voicing(), Some(5));
        assert_eq!(*silenced.lock().unwrap(), vec![(5, SilenceCause::StopKey)]);
        assert!(runtime.teardown(TeardownReason::Disabled).twin_was_active);
        assert!(!runtime.can_voice());
    }
}
