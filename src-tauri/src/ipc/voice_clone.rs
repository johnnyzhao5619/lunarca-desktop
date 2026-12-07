//! 语音克隆命令域（IPC 层）：只做命令边界，编排与判定在 [`crate::voice_clone`]（ADR-003）。

use super::*;
use crate::voice_clone::VoiceCloneStateChanged;

/// 语音克隆此刻的状态：可用性与原因、向导还是首页（TDD-18 §6.7）。可用而本人声线还没取过时先取
/// 一次。应用未生效时拒绝（`APP_DISABLED`）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_state(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<VoiceCloneStateChanged, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    if require_available(&app, &state).is_ok() && crate::voice_clone::known_voices(&app).is_none() {
        crate::voice_clone::refresh_voices(&app).await;
    }
    Ok(crate::voice_clone::state_now(&app, &state))
}

/// 记下向导的一步做完或跳过（只有试听与连接两步可记，按账户存；之后不再出现）。
///
/// # Errors
/// 应用未生效，或写入本机状态失败（`VOICE_CLONE_LOCAL_STATE_FAILED`）。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_setup_complete(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    step: crate::voice_clone::surface::SetupStep,
) -> Result<VoiceCloneStateChanged, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    if let Some(dir) = account_dir(&app) {
        let mut local = crate::voice_clone::account_state::load(&dir);
        let before = local.setup;
        local.setup.complete(step);
        if local.setup != before {
            crate::voice_clone::account_state::save(&dir, &local).map_err(|_| {
                coded_error(
                    &app,
                    "VOICE_CLONE_LOCAL_STATE_FAILED",
                    "voice-clone-local-state-failed",
                )
            })?;
        }
    }
    let snapshot = crate::voice_clone::state_now(&app, &state);
    {
        use tauri_specta::Event as _;
        let _ = snapshot.clone().emit(&app);
    }
    Ok(snapshot)
}

// ---------------------------------------------------------------------------------------------
// 训练模式（TDD-18 §6.6）：命令边界；状态与判定在 `voice_clone::training`。
// ---------------------------------------------------------------------------------------------

use crate::voice_clone::training::{
    classify_submit_error, MicOccupant, SubmitOutcome, TrainingController, TrainingNotice,
    TrainingProvider, TrainingSnapshot,
};

fn training(
    app: &tauri::AppHandle,
) -> Result<tauri::State<'_, std::sync::Arc<TrainingController>>, String> {
    app.try_state::<std::sync::Arc<TrainingController>>()
        .ok_or_else(|| "voice clone training is not assembled".to_owned())
}

/// 训练快照（并广播 `voice_clone://training`，让同一空间的其他视图跟上）。
pub(crate) fn training_snapshot(app: &tauri::AppHandle) -> Result<TrainingSnapshot, String> {
    use tauri_specta::Event as _;
    let snapshot = training(app)?.snapshot(crate::voice_clone::training_provider(app));
    let _ = snapshot.clone().emit(app);
    Ok(snapshot)
}

/// 应用生效且此刻可用（不可用即不发任何请求、不开麦克风）。
pub(crate) fn require_available(app: &tauri::AppHandle, state: &AppState) -> Result<(), String> {
    require_app(app, state, crate::voice_clone::APP_ID)?;
    let verdict = crate::voice_clone::availability_now(app, state, crate::cloud::evaluate_for(app));
    if verdict.is_available() {
        Ok(())
    } else {
        Err(coded_error(
            app,
            "VOICE_CLONE_UNAVAILABLE",
            "voice-clone-unavailable",
        ))
    }
}

/// 此刻在进行的、不归本应用管的活动（准入表的行：会议录音、语音输入、系统朗读在播）。
pub(crate) fn voice_clone_external_activity(
    state: &AppState,
) -> crate::voice_clone::ExternalActivity {
    let holder = state.mic_handle().lock().ok().and_then(|mic| mic.holder());
    crate::voice_clone::ExternalActivity {
        meeting_recording: matches!(holder, Some(crate::arbiter::MicHolder::Recording)),
        voice_input: matches!(
            holder,
            Some(
                crate::arbiter::MicHolder::VoiceInput | crate::arbiter::MicHolder::PopupVoiceButton
            )
        ),
        system_tts_playing: state.tts.state().status == crate::tts::TtsStatus::Speaking,
    }
}

/// 按账户存放的本机状态目录（未登录 = `None`）。
fn account_dir(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    let owner = crate::account_scope::current_in(app)?;
    let config = app.path().app_config_dir().ok()?;
    Some(crate::account_scope::marker_dir(&config, &owner))
}

fn occupant(holder: crate::arbiter::MicHolder) -> MicOccupant {
    use crate::arbiter::MicHolder as H;
    match holder {
        H::VoiceInput | H::PopupVoiceButton => MicOccupant::VoiceInput,
        H::Recording | H::SoundCheck | H::VoiceCloneTraining => MicOccupant::Recording,
        H::AppRestart => MicOccupant::AppRestart,
    }
}

/// 训练页快照（应用未生效时拒绝）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_state(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    training_snapshot(&app)
}

/// 开始录朗读稿的一段：麦克风授权 → 准入表 → 麦克风仲裁 → 停掉在发的克隆声与系统朗读 → 原始采集。
/// 不能开始时在快照的 `notice` 里说明原因（拒权给系统设置去处，占用给出持有者）。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_record_start(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    script_index: u32,
    levels: tauri::ipc::Channel<RawBytes>,
) -> Result<TrainingSnapshot, String> {
    require_available(&app, &state)?;
    let controller = training(&app)?;
    let runtime = app.state::<crate::voice_clone::VoiceCloneRuntime>();
    if super::shell::check_permission(crate::platform::permissions::PermissionKind::Microphone)
        .status
        == crate::platform::permissions::PermissionStatus::Denied
    {
        controller.set_notice(Some(TrainingNotice::MicPermissionDenied));
        return training_snapshot(&app);
    }
    let holder = state.mic_handle().lock().ok().and_then(|mic| mic.holder());
    let external = voice_clone_external_activity(&state);
    match runtime.admit(
        external,
        crate::voice_clone::admission::Request::TrainingRecording,
    ) {
        Err(crate::voice_clone::admission::Rejection::MicrophoneBusy) => {
            if let Some(holder) = holder {
                controller.set_notice(Some(TrainingNotice::MicBusy {
                    holder: occupant(holder),
                }));
                return training_snapshot(&app);
            }
        }
        Err(_) => {
            controller.set_notice(Some(TrainingNotice::Blocked));
            return training_snapshot(&app);
        }
        Ok(_) => {}
    }
    if let Err(busy) = state
        .mic_handle()
        .lock()
        .map_err(|_| None)
        .and_then(|mut mic| {
            mic.try_acquire(crate::arbiter::MicHolder::VoiceCloneTraining)
                .map_err(Some)
        })
    {
        controller.set_notice(busy.map(|busy| TrainingNotice::MicBusy {
            holder: occupant(busy.held_by),
        }));
        return training_snapshot(&app);
    }
    // 训练期间任何克隆声与系统朗读都不出声，避免录进样本（PRD-22-003 的例外）。
    // 克隆声由 `set_training` 当场本机静音（它把发声方换成空闲之前先记下了是哪一代）。
    if runtime.set_training(true) == crate::voice_clone::speech_owner::Voicing::SystemTts {
        state.tts.stop(&app);
    }
    if state.tts.state().status != crate::tts::TtsStatus::Idle {
        state.tts.stop(&app);
    }
    let device = state
        .settings_snapshot()
        .get_str("recording.input_device")
        .filter(|name| !name.is_empty());
    let started = controller.start_recording(
        usize::try_from(script_index).unwrap_or(usize::MAX),
        device.as_deref(),
        move |bytes| {
            let _ = levels.send(crate::voice_input::voice_level_payload(bytes));
        },
    );
    if !started {
        if let Ok(mut mic) = state.mic_handle().lock() {
            mic.release(crate::arbiter::MicHolder::VoiceCloneTraining);
        }
        runtime.set_training(false);
        controller.set_notice(Some(TrainingNotice::MicUnavailable));
    }
    training_snapshot(&app)
}

/// 停止这一段并分析（时长、有效语音、质量提示）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_record_stop(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    training(&app)?.stop_recording(true);
    app.state::<crate::voice_clone::VoiceCloneRuntime>()
        .set_training(false);
    training_snapshot(&app)
}

/// 丢弃一段。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_discard(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    script_index: u32,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    training(&app)?.discard(usize::try_from(script_index).unwrap_or(usize::MAX));
    training_snapshot(&app)
}

/// 削波段坚持保留 / 改回建议重录。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_keep_clipped(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    script_index: u32,
    keep: bool,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    training(&app)?.keep_clipped(usize::try_from(script_index).unwrap_or(usize::MAX), keep);
    training_snapshot(&app)
}

/// 试听一段：在所选输出设备上播放这段内存样本（不联网、不落盘）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_preview(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    script_index: u32,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    let controller = training(&app)?;
    controller.stop_preview();
    let index = usize::try_from(script_index).unwrap_or(usize::MAX);
    let Some(samples) = controller.take_samples(index) else {
        return training_snapshot(&app);
    };
    let Ok(at_24k) = luna_audio::training::resample_mono(
        &samples,
        luna_audio::training::TRAINING_SAMPLE_RATE,
        luna_audio::SPEAK_PCM_SAMPLE_RATE,
    ) else {
        return training_snapshot(&app);
    };
    let pcm: Vec<u8> = luna_audio::training::to_s16(&at_24k)
        .iter()
        .flat_map(|s| s.to_le_bytes())
        .collect();
    let output = crate::voice_clone::output_selection(&state);
    let (tx, rx) = std::sync::mpsc::channel();
    let Ok(handle) = luna_audio::start_playback(&output, tx) else {
        controller.set_notice(Some(TrainingNotice::MicUnavailable));
        return training_snapshot(&app);
    };
    handle.send(luna_audio::PlaybackCommand::Begin { generation: 1 });
    handle.send(luna_audio::PlaybackCommand::Pcm {
        generation: 1,
        bytes: pcm,
    });
    handle.send(luna_audio::PlaybackCommand::End { generation: 1 });
    let serial = controller.start_preview(index, handle);
    let app_done = app.clone();
    std::thread::spawn(move || {
        while let Ok(event) = rx.recv() {
            if matches!(
                event,
                luna_audio::PlaybackEvent::Finished { .. }
                    | luna_audio::PlaybackEvent::Stopped { .. }
                    | luna_audio::PlaybackEvent::DeviceLost
            ) {
                break;
            }
        }
        if let Ok(controller) = training(&app_done) {
            controller.end_preview(serial);
        }
        let _ = training_snapshot(&app_done);
    });
    training_snapshot(&app)
}

/// 停止试听。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_preview_stop(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    training(&app)?.stop_preview();
    training_snapshot(&app)
}

/// 提交本批样本。`provider` 是用户在确认框里看到并同意的接收方；与权益里此刻的录制去向不符即不上传，
/// 重取权益后让用户按新接收方重新确认（TDD-18 §6.6）。已有声线时带 `replaces`（重新录制）。操作 ID
/// 在这里生成并按账户记下。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_training_submit(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    label: String,
    provider: TrainingProvider,
) -> Result<TrainingSnapshot, String> {
    require_available(&app, &state)?;
    let controller = training(&app)?.inner().clone();
    if crate::voice_clone::training_provider(&app) != Some(provider) {
        controller.set_notice(Some(TrainingNotice::SubmitRejected {
            code: TRAINING_PROVIDER_CHANGED.to_owned(),
        }));
        crate::cloud::spawn_capabilities_refresh(&app);
        return training_snapshot(&app);
    }
    let Some(crate::voice_clone::training::Submission {
        provider,
        samples,
        ticket,
        abort,
    }) = controller.build_submission(provider)
    else {
        return training_snapshot(&app);
    };
    // 操作 ID 记在发出时的账户名下；结果回来时账户可能已经换了，忘掉它也只在这个账户名下忘。
    let dir = account_dir(&app);
    let local = dir
        .as_deref()
        .map(crate::voice_clone::account_state::load)
        .unwrap_or_default();
    if local.pending_operations.contains_key(provider.as_str()) {
        // 上一次的结果还未知（可能是重启之前提交的）：只能先按操作 ID 查询，不用新操作 ID 重提
        // （TDD-18 §6.6）。
        controller.finish_submission(ticket, SubmitOutcome::Unknown);
        return training_snapshot(&app);
    }
    let operation_id = uuid::Uuid::now_v7().to_string();
    if let Some(dir) = dir.as_deref() {
        let mut local = local;
        local
            .pending_operations
            .insert(provider.as_str().to_owned(), operation_id.clone());
        let _ = crate::voice_clone::account_state::save(dir, &local);
    }
    let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() else {
        controller.finish_submission(ticket, SubmitOutcome::Unknown);
        return training_snapshot(&app);
    };
    let label = submission_label(&label, provider);
    let replaces = crate::voice_clone::known_voices(&app)
        .and_then(|voices| crate::voice_clone::surface::replaces_for_submission(&voices));
    let upload = cloud.0.create_voice(
        &operation_id,
        provider.as_str(),
        &label,
        replaces.as_deref(),
        &samples,
    );
    // 上传途中收尾（严格本地、停用、卸载、换账户、撤权）即放弃：结果未知，操作 ID 留在发出时的账户
    // 名下，之后按它查询。
    let result = tokio::select! {
        result = upload => Some(result),
        _ = abort => None,
    };
    let Some(result) = result else {
        return training_snapshot(&app);
    };
    let outcome = match result {
        Ok(op) => SubmitOutcome::Accepted(op),
        Err(error) => classify_submit_error(&error),
    };
    let settled = match &outcome {
        SubmitOutcome::Accepted(op) => is_settled(op.state),
        SubmitOutcome::Rejected(_) => true,
        SubmitOutcome::Unknown => false,
    };
    // 录制去向变了或暂停了：重取权益，界面按新接收方重新确认。
    if matches!(&outcome, SubmitOutcome::Rejected(code) if TRAINING_DESTINATION_CODES.contains(&code.as_str()))
    {
        crate::cloud::spawn_capabilities_refresh(&app);
    }
    if settled {
        if let Some(dir) = dir.as_deref() {
            forget_operation_in(dir, provider);
        }
    }
    if controller.finish_submission(ticket, outcome) {
        revoke(&app);
    }
    refresh_voices(&app).await;
    ensure_polling(&app);
    training_snapshot(&app)
}

/// 重新进入或结果未知时：按操作 ID 查询，并刷新本人声线（不恢复样本）。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_training_refresh(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TrainingSnapshot, String> {
    require_available(&app, &state)?;
    refresh_now(&app).await?;
    ensure_polling(&app);
    training_snapshot(&app)
}

/// 按操作 ID 查询进行中的提交，再刷新本人声线（刷新命令与自动刷新共用）。
async fn refresh_now(app: &tauri::AppHandle) -> Result<(), String> {
    let controller = training(app)?.inner().clone();
    let ticket = controller.ticket();
    let pending: Vec<(String, String)> = account_dir(app)
        .map(|dir| crate::voice_clone::account_state::load(&dir).pending_operations)
        .unwrap_or_default()
        .into_iter()
        .collect();
    if let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() {
        for (provider, operation_id) in pending {
            match cloud.0.voice_operation(&operation_id).await {
                Ok(op) => {
                    let settled = is_settled(op.state);
                    controller.apply_operation(Some(op));
                    if settled {
                        if let Some(provider) = TrainingProvider::parse(&provider) {
                            forget_operation(app, provider);
                        }
                    }
                }
                Err(error) if luna_cloud::voice::is_not_found(&error) => {
                    // 服务端不认这个操作 ID（400 `invalid_input`）：没建成，忘掉它，结果未知解除，允许重试。
                    if let Some(provider) = TrainingProvider::parse(&provider) {
                        forget_operation(app, provider);
                    }
                    controller.operation_not_found(ticket);
                }
                Err(error) => {
                    if let SubmitOutcome::Rejected(code) = classify_submit_error(&error) {
                        if controller.finish_submission(ticket, SubmitOutcome::Rejected(code)) {
                            revoke(app);
                        }
                    }
                }
            }
        }
    }
    refresh_voices(app).await;
    Ok(())
}

/// 训练页开了 / 关了（前端挂载与卸载时各发一次）：开着且有待定状态（处理中、结果待确认、待验证、
/// 删除中）时由 Rust 退避自动刷新，关了即停。
///
/// # Errors
/// 训练控制器没装配。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_watch(app: tauri::AppHandle, open: bool) -> Result<(), String> {
    if let Some(gen) = training(&app)?.set_watching(open) {
        spawn_polling(&app, gen);
    }
    Ok(())
}

/// 有待定状态且页开着时开始自动刷新（已在跑就什么都不做）。
fn ensure_polling(app: &tauri::AppHandle) {
    if let Some(gen) = training(app).ok().and_then(|c| c.begin_poll()) {
        spawn_polling(app, gen);
    }
}

/// 自动刷新：15 秒起退避、封顶 60 秒；每轮醒来先问控制器还要不要接着刷（关页、收尾、状态有了定论
/// 即停），此刻不可用（停用、严格本地、撤权）也停。
fn spawn_polling(app: &tauri::AppHandle, gen: u64) {
    let Ok(controller) = training(app).map(|c| c.inner().clone()) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut round = 0u32;
        loop {
            tokio::time::sleep(crate::voice_clone::training::poll_delay(round)).await;
            if !controller.poll_continues(gen) {
                break;
            }
            let available = require_available(&app, &app.state::<AppState>()).is_ok();
            if !available || refresh_now(&app).await.is_err() {
                controller.end_poll(gen);
                break;
            }
            let _ = training_snapshot(&app);
            round = round.saturating_add(1);
        }
    });
}

/// 移除一条失败的声线（训练页只许移除失败的；其余去账户页删除）。失败的声线不占名额，这里走与
/// 账户页「供应商删除」同一个服务端删除，服务端登记随之清掉；之后刷新列表。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_training_remove_failed(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    voice_id: String,
) -> Result<TrainingSnapshot, String> {
    require_available(&app, &state)?;
    let controller = training(&app)?.inner().clone();
    if !controller.is_failed_voice(&voice_id) {
        return training_snapshot(&app);
    }
    let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() else {
        return training_snapshot(&app);
    };
    if let Some(code) = removal_failure(cloud.0.delete_voice(&voice_id).await) {
        controller.set_notice(Some(TrainingNotice::RemoveFailed { voice_id, code }));
    }
    refresh_voices(&app).await;
    ensure_polling(&app);
    training_snapshot(&app)
}

/// 「我的声音」页的删除（PRD-22-008）：请服务端删除当前声音，再刷新本人声音与两态（删除后回到向导）。
/// 与账户页的删除同一个服务端删除；删除不可恢复，确认在前端。
///
/// # Errors
/// 应用未生效；服务端拒绝时回它的错误码（创建结果还在核对为 `voice_unavailable`），其余失败为 `failed`。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_voice_delete(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    voice_id: String,
) -> Result<VoiceCloneStateChanged, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() else {
        return Err("failed".to_owned());
    };
    let outcome = cloud.0.delete_voice(&voice_id).await;
    refresh_voices(&app).await;
    match outcome {
        Ok(_) => {}
        Err(err) if luna_cloud::voice::is_not_found(&err) => {}
        Err(luna_cloud::CloudError::Server { error_code, .. }) => return Err(error_code),
        Err(_) => return Err("failed".to_owned()),
    }
    Ok(crate::voice_clone::state_now(&app, &state))
}

/// 训练页有没有未提交的段（PRD-22-018）：从活动栏、命令面板或深链切出语音克隆空间之前，工作区据此
/// 决定要不要先确认。只读、不发请求；应用未生效或训练控制器没装配时恒为否（没有可丢的样本）。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_unsubmitted(app: tauri::AppHandle) -> bool {
    training(&app).is_ok_and(|controller| controller.has_unsubmitted())
}

/// 确认离开训练页：清空本批样本、停掉录音与试听、释放麦克风。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_training_clear(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TrainingSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    training(&app)?.clear();
    app.state::<crate::voice_clone::VoiceCloneRuntime>()
        .set_training(false);
    training_snapshot(&app)
}

/// 服务端说录制去向与确认的接收方不符（重取权益、按新接收方重新确认）。
const TRAINING_PROVIDER_CHANGED: &str = "training_provider_changed";

/// 录制去向相关的拒绝码：收到即重取权益。
const TRAINING_DESTINATION_CODES: [&str; 2] = ["training_closed", TRAINING_PROVIDER_CHANGED];

/// 这次操作已有定论（可用 / 失败 / 被停用 / 已撤销），不再需要按操作 ID 查询。
fn is_settled(status: luna_cloud::voice::VoiceState) -> bool {
    use luna_cloud::voice::VoiceState as S;
    matches!(status, S::Ready | S::Failed | S::Disabled | S::Revoked)
}

fn forget_operation(app: &tauri::AppHandle, provider: TrainingProvider) {
    if let Some(dir) = account_dir(app) {
        forget_operation_in(&dir, provider);
    }
}

fn forget_operation_in(dir: &std::path::Path, provider: TrainingProvider) {
    let mut local = crate::voice_clone::account_state::load(dir);
    if local.pending_operations.remove(provider.as_str()).is_some() {
        let _ = crate::voice_clone::account_state::save(dir, &local);
    }
}

/// 声线名称：去掉首尾空白，空则用供应商名；超过上限按字符截断（输入框已限住，这里兜底，服务端
/// 超出回 400）。
fn submission_label(label: &str, provider: TrainingProvider) -> String {
    let label = label.trim();
    if label.is_empty() {
        provider.as_str().to_owned()
    } else {
        label
            .chars()
            .take(crate::voice_clone::training::LABEL_MAX_CHARS)
            .collect()
    }
}

/// 撤权：收尾当前模式（训练样本保留供处理后重试），再重取一次权益。
fn revoke(app: &tauri::AppHandle) {
    if let Some(runtime) = app.try_state::<crate::voice_clone::VoiceCloneRuntime>() {
        runtime.teardown(crate::voice_clone::TeardownReason::EntitlementRevoked);
    }
    crate::cloud::spawn_capabilities_refresh(app);
}

/// 移除请求的结果 → 没移除时的稳定码（`Some(None)` = 没有码：网络问题，或服务端受理了却原样仍是
/// 失败的）；移除了或这条本来就不在（400 `invalid_input`）为 `None`。
fn removal_failure(
    result: Result<luna_cloud::voice::VoiceDto, luna_cloud::CloudError>,
) -> Option<Option<String>> {
    match result {
        Ok(voice) => (!crate::voice_clone::training::removal_took_effect(&voice)).then_some(None),
        Err(err) if luna_cloud::voice::is_not_found(&err) => None,
        Err(err) => {
            eprintln!("[语音克隆] 移除失败的声线没成功：{err}");
            Some(match err {
                luna_cloud::CloudError::Server { error_code, .. } => Some(error_code),
                _ => None,
            })
        }
    }
}

async fn refresh_voices(app: &tauri::AppHandle) {
    crate::voice_clone::refresh_voices(app).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_removal_is_only_reported_when_the_record_is_still_there() {
        use luna_cloud::voice::{VoiceDto, VoiceState};
        let entry = |state| VoiceDto {
            id: "bad1".into(),
            provider: "elevenlabs".into(),
            label: "Me".into(),
            state,
            failure_code: None,
            replaces: None,
            supports_speed: true,
            needs_rerecord: false,
            created_at: None,
        };
        let server = |status, code: &str| luna_cloud::CloudError::Server {
            status,
            error_code: code.into(),
        };
        assert_eq!(removal_failure(Ok(entry(VoiceState::Revoked))), None);
        assert_eq!(removal_failure(Ok(entry(VoiceState::Deleting))), None);
        assert_eq!(
            removal_failure(Ok(entry(VoiceState::Failed))),
            Some(None),
            "受理了却原样仍是失败的：也是没移除"
        );
        assert_eq!(
            removal_failure(Err(server(400, "invalid_input"))),
            None,
            "本来就不在：当作已移除"
        );
        assert_eq!(
            removal_failure(Err(server(409, "voice_unavailable"))),
            Some(Some("voice_unavailable".into()))
        );
        assert_eq!(
            removal_failure(Err(luna_cloud::CloudError::NotLoggedIn)),
            Some(None)
        );
    }

    #[test]
    fn the_voice_label_is_trimmed_defaulted_and_capped_by_characters() {
        assert_eq!(
            submission_label("  ", TrainingProvider::Cartesia),
            "cartesia"
        );
        assert_eq!(submission_label(" Me ", TrainingProvider::Cartesia), "Me");
        let long = "声".repeat(70);
        let capped = submission_label(&long, TrainingProvider::Cartesia);
        assert_eq!(
            capped.chars().count(),
            crate::voice_clone::training::LABEL_MAX_CHARS
        );
    }
}
