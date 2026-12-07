//! 试听与「说过的话」（TDD-18 §6.3 / §6.4 / §6.5 / §6.7）的命令边界；编排在
//! `voice_clone::preview_runtime`。与录制（`ipc/voice_clone.rs`）按域分开（TDD-15 §2.4），共享的准入
//! 判定从那里取。

use super::*;

use crate::voice_clone::preview_runtime::{saved_file_name, PreviewController, PreviewSnapshot};
use crate::voice_clone::speak_io::history_dir;

fn preview_controller(
    app: &tauri::AppHandle,
) -> Result<tauri::State<'_, PreviewController>, String> {
    app.try_state::<PreviewController>()
        .ok_or_else(|| "voice clone preview is not assembled".to_owned())
}

/// 试听命令一律离开主线程、在阻塞线程上等编排线程回话（TDD-18 §6.3）。
///
/// 编排线程处理一条消息时会等主线程：全局快捷键（「停止说话」键）的注册与注销、系统朗读停下的
/// 确认都只在主线程上执行。同步命令本身跑在主线程上，再去等编排线程回话就是互等——界面冻住
/// 直到等待超时，系统朗读在播时「试听」必然失败。
async fn post_preview<F>(app: &tauri::AppHandle, f: F) -> Result<PreviewSnapshot, String>
where
    F: FnOnce(&PreviewController, &tauri::AppHandle) -> PreviewSnapshot + Send + 'static,
{
    preview_controller(app)?;
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let controller = app.state::<PreviewController>();
        f(&controller, &app)
    })
    .await
    .map_err(|e| e.to_string())
}

/// 打开试听（「我的声音」页、向导试听步或「说过的话」）：按当前声音建 Speak 会话；「停止说话」键随之
/// 注册。电平经这条二进制 Channel。
///
/// # Errors
/// 应用未生效、此刻不可用或本场进行中。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_preview_enter(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    levels: tauri::ipc::Channel<RawBytes>,
) -> Result<PreviewSnapshot, String> {
    require_available(&app, &state)?;
    // 本场进行中不能试听（准入表）：开着试听也只会让两边抢同一个输出设备。
    let runtime = app.state::<crate::voice_clone::VoiceCloneRuntime>();
    if runtime.admit(
        voice_clone_external_activity(&state),
        crate::voice_clone::admission::Request::PreviewSpeech,
    ) == Err(crate::voice_clone::admission::Rejection::TwinInProgress)
    {
        return Err(coded_error(
            &app,
            "VOICE_CLONE_TWIN_ACTIVE",
            "voice-clone-twin-active",
        ));
    }
    post_preview(&app, move |c, app| c.enter(app, Some(levels))).await
}

/// 离开试听：停下在说的一句、关会话、释放输出流。
///
/// # Errors
/// 编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_preview_leave(
    app: tauri::AppHandle,
) -> Result<PreviewSnapshot, String> {
    post_preview(&app, |c, app| c.leave(app)).await
}

/// 试听快照（刷新声线、设备列表、录音状态与保留条数）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_preview_state(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<PreviewSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    post_preview(&app, |c, app| c.refresh(app)).await
}

/// 试听一句：「说过的话」里有同一句（正文、声音、语速都相同且完整播完）就重播，不联网、不计量；
/// 否则合成。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_preview_say(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    text: String,
) -> Result<PreviewSnapshot, String> {
    require_available(&app, &state)?;
    post_preview(&app, move |c, app| c.say(app, text)).await
}

/// 停止（立即本机静音）。不做可用性校验：停止永远放行。
///
/// # Errors
/// 编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_preview_stop(
    app: tauri::AppHandle,
) -> Result<PreviewSnapshot, String> {
    post_preview(&app, |c, app| c.stop(app)).await
}

/// 重播「说过的话」里的一条（不联网、不计量）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_history_play(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<PreviewSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    post_preview(&app, move |c, app| c.play_history(app, id)).await
}

/// 删一条「说过的话」（连音频；不动库里已保存的音频文件）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_history_delete(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<PreviewSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    post_preview(&app, move |c, app| c.delete_history(app, id)).await
}

/// 把「说过的话」里的一条存为音频文件（24 kHz 单声道 WAV，库里语音克隆目录下，文件名只含时间）。
/// 录音进行中不提供（这句已在录音里，PRD-22-043）。
///
/// # Errors
/// 应用未生效、库未打开或写入失败。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_history_save(
    app: tauri::AppHandle,
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<PreviewSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    let can_save = preview_controller(&app)?.snapshot().can_save;
    let pcm = history_dir(&app)
        .map(crate::voice_clone::history::History::open)
        .and_then(|history| history.pcm(&id).ok());
    let Some(pcm) = pcm.filter(|_| can_save) else {
        return Ok(preview_controller(&app)?.snapshot());
    };
    let bytes = luna_audio::training::wav_bytes_at(&pcm, luna_audio::SPEAK_PCM_SAMPLE_RATE)
        .map_err(|e| e.to_string())?;
    let rel_dir = safe_vault_relative_dir(
        &state.settings_snapshot(),
        "vault.voice_clone_dir",
        "Voice Clone",
    );
    let stamp = chrono::Local::now().format("%Y-%m-%d %H%M%S").to_string();
    let saved = state.with_vault(window.label(), |vault| {
        let dir = vault.root().join(&rel_dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let name = saved_file_name(&stamp, |candidate| dir.join(candidate).exists());
        luna_vault::atomic::write_atomic(&dir.join(&name), &bytes).map_err(|e| e.to_string())?;
        Ok(format!("{rel_dir}/{name}"))
    })?;
    post_preview(&app, move |c, app| c.saved(app, Some(saved))).await
}

#[cfg(test)]
mod tests {
    /// 列出源码里声明成同步的试听命令（只看声明行，注释与文档里的字样不算）。
    fn sync_preview_commands(source: &str) -> (Vec<String>, usize) {
        let mut sync = Vec::new();
        let mut asynchronous = 0;
        for line in source.lines().map(str::trim_start) {
            if line.starts_with("//") {
                continue;
            }
            if line.starts_with("pub(crate) async fn voice_clone_") {
                asynchronous += 1;
            } else if let Some(rest) = line.strip_prefix("pub(crate) fn voice_clone_") {
                sync.push(rest.split('(').next().unwrap_or_default().to_owned());
            }
        }
        (sync, asynchronous)
    }

    /// 守护：试听命令不得是同步命令（同步命令跑在主线程上，等编排线程回话会与它等主线程互锁，
    /// 见 [`post_preview`]）。反向夹具证明判据不是空跑。
    #[test]
    fn preview_commands_never_run_on_the_main_thread() {
        let (sync, asynchronous) = sync_preview_commands(include_str!("voice_clone_preview.rs"));
        assert!(sync.is_empty(), "同步的试听命令：{sync:?}");
        assert_eq!(
            asynchronous, 8,
            "试听命令的个数变了，确认新命令也离开了主线程"
        );

        let fixture =
            "    // pub(crate) fn voice_clone_preview_doc(\npub(crate) fn voice_clone_preview_say(\n";
        let (sync, _) = sync_preview_commands(fixture);
        assert_eq!(sync, vec!["preview_say".to_owned()]);
    }
}
