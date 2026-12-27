//! 首次启动与启动快照命令域（PRD-14，IPC 层，从 `ipc/mod.rs` 纵切）。
//!
//! 首次启动只问一件事：笔记库放哪。绑定走 `create_vault_root`，这里只记「问过了」；模型、权限与
//! 快捷键都在用到它们的那一处再说。
//!
//! 跨模块可见性：命令与本域 DTO `pub(crate)`；共享 helper 经 `use super::*` 从 `mod.rs` 取。

use super::*;
use crate::startup::{StartupMilestone, StartupTimeline};

/// 收场首次启动（进工作区）。
///
/// 收场前被暂扣的启动通知（本机没装 LLM 之类的「需你决定」类）在此刻补发——选库那一屏
/// 上弹出来只会抢戏（ADR-114 ③）。
#[tauri::command]
#[specta::specta]
pub(crate) fn onboarding_complete(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    set_setting_value(
        state.copy(),
        &state.settings,
        &state.settings_persistence,
        "onboarding.completed",
        SettingValueDto::Bool(true),
    )?;
    let _ = SettingsChanged {
        key: "onboarding.completed".to_owned(),
    }
    .emit(&app);
    if let Some(center) = app.try_state::<NotificationCenter>() {
        center.flush_deferred(&app);
    }
    Ok(())
}

/// 启动快照（PRD-14-066）：主窗首帧需要的几份事实**一次**取回——此前外观、首启门控、
/// 状态栏各自读一遍全量设置，同一份数据在启动期跨进程走了好几趟。
#[derive(Debug, Clone, Serialize, Type)]
pub struct AppBootstrapDto {
    /// 首次启动那一屏答过没有（`onboarding.completed`）。
    pub onboarded: bool,
    pub vault: super::vaults::VaultStatusDto,
    pub settings: Vec<SettingSpecDto>,
}

/// 读取启动快照。
#[tauri::command]
#[specta::specta]
pub(crate) fn app_bootstrap(state: tauri::State<'_, AppState>) -> Result<AppBootstrapDto, String> {
    let settings = state
        .settings
        .lock()
        .map(|settings| settings_spec_dtos(&settings))
        .map_err(|_| "Settings 锁中毒".to_string())??;
    Ok(AppBootstrapDto {
        onboarded: state
            .settings_snapshot()
            .get_bool("onboarding.completed")
            .unwrap_or(false),
        vault: super::vaults::vault_status_of(&state),
        settings,
    })
}

/// 前端打一枚启动里程碑（只允许「首帧」「工作区就绪」，其余由 Rust 自己打）。
///
/// 「首帧」的第一次到达同时是**主窗显示的时刻**（PRD-14-066）：主窗隐藏创建，前端画出
/// 第一面（选库那一屏或工作区）之后才亮，用户看不到空白 WebView。
#[tauri::command]
#[specta::specta]
pub(crate) fn startup_mark(
    app: tauri::AppHandle,
    milestone: StartupMilestone,
) -> Result<(), String> {
    if !milestone.frontend_allowed() {
        return Err(format!("STARTUP_MILESTONE_NOT_FRONTEND: {milestone:?}"));
    }
    if let Some(timeline) = app.try_state::<StartupTimeline>() {
        if timeline.mark(milestone) {
            match milestone {
                StartupMilestone::FirstFrame if timeline.claim_initial_show() => {
                    crate::show_main_window(&app);
                }
                // 启动装载的那个库在这里说：再早前端还没开始听。
                StartupMilestone::WorkspaceReady => {
                    super::vaults::announce_deletion_is_undoable(&app);
                }
                _ => {}
            }
        }
    }
    Ok(())
}
