//! 用户主动打开系统设置时保留可安全重开的功能入口（PRD-14-078）。

use super::*;
use crate::platform::permissions::PermissionKind;
use std::time::{SystemTime, UNIX_EPOCH};

const RECOVERY_FILE: &str = "permission-recovery.json";
const RECOVERY_MAX_AGE_SECONDS: u64 = 30 * 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TaskPermissionTarget {
    VoiceInput,
    Recording,
    SystemAudioRecording,
    ReplaceTranslation,
    ScreenshotTranslation,
}

impl TaskPermissionTarget {
    fn permission(self) -> PermissionKind {
        match self {
            Self::VoiceInput | Self::Recording => PermissionKind::Microphone,
            Self::ReplaceTranslation => PermissionKind::Accessibility,
            // macOS 同一设置页管理屏幕与系统音频。这里只打开面板。
            Self::SystemAudioRecording | Self::ScreenshotTranslation => {
                PermissionKind::ScreenRecording
            }
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Recovery {
    target: TaskPermissionTarget,
    at_seconds: u64,
}

impl Recovery {
    fn is_current(&self, now: u64) -> bool {
        now.checked_sub(self.at_seconds)
            .is_some_and(|age| age <= RECOVERY_MAX_AGE_SECONDS)
    }
}

fn recovery_path(app: &tauri::AppHandle) -> Option<PathBuf> {
    app.path()
        .app_config_dir()
        .ok()
        .map(|dir| dir.join(RECOVERY_FILE))
}

fn current_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn read_recovery(path: &Path) -> Option<Recovery> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// 记录功能入口并打开对应的系统设置。恢复记录不包含素材、选区或原始任务数据。
#[tauri::command]
#[specta::specta]
pub(crate) fn open_task_permission_settings(app: tauri::AppHandle, target: TaskPermissionTarget) {
    remember_task_permission_recovery(&app, target);
    if matches!(
        target,
        TaskPermissionTarget::ReplaceTranslation | TaskPermissionTarget::ScreenshotTranslation
    ) {
        if let Some(state) = app.try_state::<AppState>() {
            if let Ok(mut blur) = state.popup_blur().lock() {
                blur.hold_for_permission_settings();
            }
        }
    }
    super::shell::open_permission_settings(target.permission());
}

pub(super) fn remember_task_permission_recovery(
    app: &tauri::AppHandle,
    target: TaskPermissionTarget,
) {
    if let Some(path) = recovery_path(app) {
        if let Ok(bytes) = serde_json::to_vec(&Recovery {
            target,
            at_seconds: current_seconds(),
        }) {
            let _ = luna_vault::atomic::write_atomic(&path, &bytes);
        }
    }
}

/// 主窗口初始化时读取有效入口，功能本身等待用户主动打开。
#[tauri::command]
#[specta::specta]
pub(crate) fn pending_task_permission_recovery(
    app: tauri::AppHandle,
) -> Option<TaskPermissionTarget> {
    let path = recovery_path(&app)?;
    let record = read_recovery(&path)?;
    if record.is_current(current_seconds()) {
        Some(record.target)
    } else {
        let _ = std::fs::remove_file(path);
        None
    }
}

/// 只清除正在处理的入口，其他功能的新请求继续可恢复。
#[tauri::command]
#[specta::specta]
pub(crate) fn clear_task_permission_recovery(app: tauri::AppHandle, target: TaskPermissionTarget) {
    if let Some(path) = recovery_path(&app) {
        if read_recovery(&path).is_some_and(|record| record.target == target) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovery_expires_and_rejects_future_timestamps() {
        let recovery = Recovery {
            target: TaskPermissionTarget::Recording,
            at_seconds: 5,
        };
        assert!(recovery.is_current(5 + RECOVERY_MAX_AGE_SECONDS));
        assert!(!recovery.is_current(6 + RECOVERY_MAX_AGE_SECONDS));
        assert!(!recovery.is_current(4));
    }
}
