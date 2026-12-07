//! 会议分身（TDD-18 §6.8）的命令边界；编排在 `voice_clone::twin_runtime`。与录制、试听按域
//! 分开（TDD-15 §2.4），共享的可用性判定从 `ipc/voice_clone.rs` 取。
//!
//! 命令一律离开主线程、在阻塞线程上等编排线程回话（理由同试听：编排线程处理消息时会等主线程）。
//! 「停止」「结束」「舍弃」不做可用性校验：收手永远放行。

use super::*;

use crate::voice_clone::twin_mode::Input as TwinInput;
use crate::voice_clone::twin_runtime::{TwinController, TwinSnapshot};

async fn post_twin<F>(app: &tauri::AppHandle, f: F) -> Result<TwinSnapshot, String>
where
    F: FnOnce(&TwinController, &tauri::AppHandle) -> TwinSnapshot + Send + 'static,
{
    if app.try_state::<TwinController>().is_none() {
        return Err("voice clone twin is not assembled".to_owned());
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let controller = app.state::<TwinController>();
        f(&controller, &app)
    })
    .await
    .map_err(|e| e.to_string())
}

async fn twin_command(app: &tauri::AppHandle, input: TwinInput) -> Result<TwinSnapshot, String> {
    post_twin(app, move |c, app| c.command(app, input)).await
}

/// 会议分身快照（刷新设备列表与录音状态）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_state(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TwinSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    post_twin(&app, |c, app| c.refresh(app)).await
}

/// 开场（一律半自动）。`takeover` = 用户已确认接管上一次提示的本场。没开成时原因在快照的
/// `problem` 里。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_open(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    takeover: bool,
) -> Result<TwinSnapshot, String> {
    require_available(&app, &state)?;
    post_twin(&app, move |c, app| c.open(app, takeover)).await
}

/// 结束本场：停播、清空草稿，报完回执后退场。
///
/// # Errors
/// 编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_end(app: tauri::AppHandle) -> Result<TwinSnapshot, String> {
    twin_command(&app, TwinInput::End).await
}

/// 从新稿里选一条做当前稿（`None` = 最早到的那条）。当前稿还在时不换。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_select(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    draft_id: Option<String>,
) -> Result<TwinSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    twin_command(&app, TwinInput::Select { draft_id }).await
}

/// 改当前稿的正文（说出发送的是编辑后的最终文字）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_edit(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    text: String,
) -> Result<TwinSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    twin_command(&app, TwinInput::Edit { text }).await
}

/// 说出当前稿（手动说出会停掉在播的系统朗读）。
///
/// # Errors
/// 应用未生效或此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_speak(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<TwinSnapshot, String> {
    require_available(&app, &state)?;
    post_twin(&app, |c, app| c.speak(app)).await
}

/// 舍弃当前稿。
///
/// # Errors
/// 编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_discard(
    app: tauri::AppHandle,
) -> Result<TwinSnapshot, String> {
    twin_command(&app, TwinInput::Discard).await
}

/// 停止当前一句，排队的退回新稿（模式不变）。
///
/// # Errors
/// 编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_stop(app: tauri::AppHandle) -> Result<TwinSnapshot, String> {
    twin_command(&app, TwinInput::Stop).await
}

/// 切自动（取到水位才算开启）/ 切回半自动（同时停下当前一句）。
///
/// # Errors
/// 应用未生效；切自动时此刻不可用。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_set_auto(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    auto: bool,
) -> Result<TwinSnapshot, String> {
    if auto {
        require_available(&app, &state)?;
    } else {
        require_app(&app, &state, crate::voice_clone::APP_ID)?;
    }
    twin_command(&app, TwinInput::SetAuto(auto)).await
}

/// 叫出或收起会议分身浮窗（只在本场进行中有效）。
///
/// # Errors
/// 编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_panel(
    app: tauri::AppHandle,
    visible: bool,
) -> Result<TwinSnapshot, String> {
    post_twin(&app, move |c, app| c.set_panel(app, visible)).await
}

/// 第一次开场的披露提示（PRD-22-053）：`fill` = 把披露句填进当前稿（当前槽空着时；不出声，用户可改后
/// 点「说出」），否则跳过；之后都不再出现。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_disclosure(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    fill: bool,
) -> Result<TwinSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    post_twin(&app, move |c, app| c.disclosure(app, fill)).await
}

/// 卡片上能一键安装的客户端（安装链接是自定义协议，只由 Rust 按卡片上的接法打开）。
#[derive(Clone, Copy, Debug, serde::Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallClient {
    Cursor,
    Vscode,
}

/// 用卡片上的安装链接打开 Cursor 或 VS Code（不带密钥，走浏览器授权）。链接只取 Rust 生成的那一份：
/// 外开命令只放行 http(s)，前端不能借它打开任意自定义协议。
///
/// # Errors
/// 应用未生效；卡片还没取到；系统打不开链接。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_open_install_link(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    client: InstallClient,
) -> Result<(), String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    let card = app
        .try_state::<TwinController>()
        .and_then(|controller| controller.snapshot().connect)
        .ok_or_else(|| "connect card is not loaded".to_owned())?;
    let link = match client {
        InstallClient::Cursor => card.hookup.cursor_link,
        InstallClient::Vscode => card.hookup.vscode_link,
    };
    super::shell::open_link_with_system(&link)
}

/// 「连接你的助手」卡片可见与否：可见时每 30 秒取一次已连接的助手（本场中每分钟一次）。
///
/// # Errors
/// 应用未生效。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_twin_connect_watch(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    visible: bool,
) -> Result<TwinSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    post_twin(&app, move |c, app| c.watch_connect(app, visible)).await
}
