//! 应用自身的更新（PRD-09-051，TDD-13 §5；客户端分发 D2）。
//!
//! 安装包从官网下载、没有 Apple 公证，所以更新通道就是 `tauri-plugin-updater`：清单与更新包放在
//! `lunarca.app/releases/`，更新包用发布者自己的 minisign 私钥签名，客户端用编进 `tauri.conf.json`
//! 的公钥验签，验不过一律不装。应用自己下载的更新不带隔离属性，只有第一次安装需要在系统设置里放行。
//!
//! 联网纪律（TDD-12 §1）：检查更新是 opt-in 的下行联网。`update.check_on_launch` 缺省关——只在用户点
//! 「检查更新」时联网；首次启动发一条**本地**通知带到开关上（通知本身不联网），用户打开了
//! 才查。查到新版本只提醒，装不装由用户点。严格本地开着时一律不联网、也不问（与「应用」页的检查更新同一道闸，
//! [`super::apps::refuse_if_strict_local`]）。
//!
//! 与「应用」页的 `app_update`（Lunarca 下载的组件）是两回事：这里更新的是 Lunarca 本身。

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use specta::Type;
use tauri::Manager as _;
use tauri_plugin_updater::{Update, UpdaterExt as _};

use super::restart_guard::{self, CODE_BLOCKED_CAPTURE};
use super::settings::{set_setting_value, SettingValueDto};
use super::AppState;
use crate::notifications::{
    NotificationCenter, NotificationEvent, NotificationKind, NotificationTarget,
};
use crate::update_delta;

/// 启动后多久做那一次检查：让开冷启动最忙的那几秒，也不和首屏抢网络。
const STARTUP_CHECK_DELAY: Duration = Duration::from_secs(20);

/// 一个可装的新版本（发给界面）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AppReleaseDto {
    pub version: String,
    pub current_version: String,
    /// 界面语言那一段的发布说明，一条一项；发布者写的纯文本，界面按文本显示。
    pub notes: Vec<String>,
    /// 发布时间（毫秒）；清单没写就是 `None`。
    pub published_ms: Option<f64>,
}

/// 发布说明里三种语言各自的标题行；`scripts/release-manifest.mjs` 发版时按同一份核对。
const NOTE_HEADINGS: [&str; 3] = ["中文", "English", "Français"];

/// 问没问过「启动时检查更新」的内部键：空 = 还没问，非空 = 问过了。
const PROMPT_KEY: &str = "update.startup_check_prompt";

/// 查到但还没装的那一版：「下载并安装」装的就是它，不再查第二次（两次查的结果可能不同）。
#[derive(Default)]
pub(crate) struct PendingRelease(Mutex<Option<Update>>);

/// `text` 里给这种界面语言看的那几条：中文界面取中文段，其余取英文段；没分语言就整篇都要。
fn notes_in(text: &str, language: &str) -> Vec<String> {
    let wanted = if language.starts_with("zh") {
        "中文"
    } else {
        "English"
    };
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let start = lines
        .iter()
        .position(|line| *line == wanted)
        .map_or(0, |at| at + 1);
    lines[start..]
        .iter()
        .take_while(|line| !NOTE_HEADINGS.contains(line))
        .map(|line| line.strip_prefix("- ").unwrap_or(line).to_owned())
        .collect()
}

fn dto(update: &Update, state: &AppState) -> AppReleaseDto {
    let language = state
        .backend_copy_arc()
        .map(|copy| copy.language())
        .unwrap_or_default();
    AppReleaseDto {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        notes: notes_in(update.body.as_deref().unwrap_or_default(), &language),
        published_ms: update
            .date
            .map(|date| (date.unix_timestamp() * 1000) as f64),
    }
}

async fn fetch(app: &tauri::AppHandle) -> Result<Option<Update>, String> {
    let updater = app.updater().map_err(|_| "update_unavailable".to_owned())?;
    updater
        .check()
        .await
        .map_err(|_| "update_check_failed".to_owned())
}

/// **检查更新**：联网问一次有没有新版本；有就记下来等用户点「下载并安装」。
///
/// # Errors
/// 严格本地拦截（`strict_local_blocked`）、更新通道不可用（`update_unavailable`）、联网或清单
/// 不符预期（`update_check_failed`）。
#[tauri::command]
#[specta::specta]
pub(crate) async fn app_release_check(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Option<AppReleaseDto>, String> {
    super::apps::refuse_if_strict_local(&app, &state)?;
    let update = fetch(&app).await?;
    let view = update.as_ref().map(|update| dto(update, &state));
    if let Some(pending) = app.try_state::<PendingRelease>() {
        *pending
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = update;
    }
    Ok(view)
}

/// 已经查到、还没装的那一版（启动时查到的也算）。不联网：从「有新版本」的通知点进来，直接看到说明和安装按钮。
#[tauri::command]
#[specta::specta]
pub(crate) fn app_release_pending(
    pending: tauri::State<'_, PendingRelease>,
    state: tauri::State<'_, AppState>,
) -> Option<AppReleaseDto> {
    pending
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|update| dto(update, &state))
}

const CODE_INSTALL_FAILED: &str = "update_install_failed";

/// 装上下载好的更新，并把钥匙串主密钥交给新版（macOS，ADR-191）：装更新只经这里。
///
/// 交接没做成不算安装失败：旧条目还在，下次启动照旧弹一次授权框。Windows 的安装器在 `install` 里就结束了
/// 本进程，那边也不需要交接。
async fn install_update(update: &Update, bytes: Vec<u8>) -> Result<(), ()> {
    let handoff = match crate::secrets::installed() {
        Some(vault) => blocking(move || luna_config::Handoff::prepare(&vault)).await,
        None => None,
    };
    update.install(bytes).map_err(|_| ())?;
    if let Some(handoff) = handoff {
        match blocking(move || Some(handoff.deliver())).await {
            Some(Ok(())) => eprintln!("[update] keychain entry handed to the new version"),
            Some(Err(e)) => eprintln!("[update] keychain handoff skipped: {e}"),
            None => {}
        }
    }
    Ok(())
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Option<T> + Send + 'static,
) -> Option<T> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .ok()
        .flatten()
}

/// 下载 → 重启闸门（录音判据、全部编辑窗口保存）→ 安装 → 重启。只有失败才返回，返回值是稳定错误码。
///
/// 下载放在冻结输入之前：它可能要好几分钟，用户这段时间照常编辑，只有最后保存与安装的几秒才冻结。
async fn install_and_restart(app: &tauri::AppHandle, state: &AppState, update: &Update) -> String {
    if restart_guard::capture_blocks_restart(state) {
        return CODE_BLOCKED_CAPTURE.to_owned();
    }
    let Ok((update, bytes)) = update_delta::download(update, update_delta::installed_app()).await
    else {
        return CODE_INSTALL_FAILED.to_owned();
    };
    let clearance = match restart_guard::clear_for_restart(app, state).await {
        Ok(clearance) => clearance,
        Err(code) => return code.to_owned(),
    };
    if install_update(&update, bytes).await.is_err() {
        clearance.abandon(app);
        return CODE_INSTALL_FAILED.to_owned();
    }
    // 从异步线程调用：走 `ExitRequested` / `Exit`，随包推理引擎照常收尾。
    app.restart()
}

/// **下载并安装**刚查到的那一版，全部编辑窗口保存成功后才安装并重启。验签不过、下载失败都不装；
/// 保存不成功就留在当前应用，这一版继续留着，处理完可以再点一次。
///
/// # Errors
/// 严格本地拦截、没有待装的版本（`no_pending_update`，先检查更新）、重启闸门拦下
/// （`restart_*`，见 `restart_guard`）、下载或验签失败（`update_install_failed`）。
#[tauri::command]
#[specta::specta]
pub(crate) async fn app_release_install(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    super::apps::refuse_if_strict_local(&app, &state)?;
    // 取走即占位：并发的第二次点击拿到 `no_pending_update`，不会装两遍。
    let pending = app.try_state::<PendingRelease>();
    let update = pending
        .as_ref()
        .and_then(|pending| {
            pending
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
        })
        .ok_or_else(|| "no_pending_update".to_owned())?;
    let code = install_and_restart(&app, &state, &update).await;
    if let Some(pending) = pending {
        *pending.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(update);
    }
    Err(code)
}

/// 启动后的那一步（严格本地开着时什么都不做）：
/// - 没打开自动检查（缺省）且从没问过：发一条本地通知带到那个开关上，**不联网**；只发这一次；
/// - 打开了：查到新版本发一条通知，带到「关于」里看说明、点安装。
///
/// 只查一次、失败不重试不提示——这是用户答应过的顺手一查，随时可以手动检查。
pub(crate) fn spawn_startup_check(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_CHECK_DELAY).await;
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        if state.strict_local() {
            return;
        }
        let settings = state.settings_snapshot();
        if !settings.update_check_on_launch() {
            if settings.update_startup_check_prompt().is_empty() {
                publish(&app, Some("ask"), "general/update.check_on_launch");
                let _ = set_setting_value(
                    state.copy(),
                    &state.settings,
                    &state.settings_persistence,
                    PROMPT_KEY,
                    SettingValueDto::Str("notified".to_owned()),
                );
            }
            return;
        }
        let Ok(Some(update)) = fetch(&app).await else {
            return;
        };
        if let Some(pending) = app.try_state::<PendingRelease>() {
            *pending.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(update);
        }
        publish(&app, None, "general/about");
    });
}

/// `context` = `ask`（要不要自动检查）；`None` = 有新版本。
fn publish(app: &tauri::AppHandle, context: Option<&str>, target: &str) {
    if let Some(center) = app.try_state::<NotificationCenter>() {
        let event = NotificationEvent::info_at(
            NotificationKind::AppRelease,
            NotificationTarget::Settings(target.into()),
        );
        center.publish(
            match context {
                Some(context) => event.in_context(context),
                None => event,
            },
            app,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTES: &str = "中文\n\n- 新增空间\n- 修好了同步卡顿\n\nEnglish\n\n- New: Spaces\n- Fixed sync stalls\n\nFrançais\n\n- Nouveau : espaces\n";

    /// 一份说明写三种语言，界面只该看到自己那一种；没有法语界面，别的语言一律给英文。
    #[test]
    fn notes_show_only_the_interface_language() {
        assert_eq!(notes_in(NOTES, "zh-CN"), ["新增空间", "修好了同步卡顿"]);
        for language in ["en-US", "fr-FR", ""] {
            assert_eq!(
                notes_in(NOTES, language),
                ["New: Spaces", "Fixed sync stalls"],
                "{language}"
            );
        }
    }

    /// 没分语言的说明照样看得到，不能因为缺标题就变成空白。
    #[test]
    fn notes_without_language_headings_are_shown_whole() {
        assert_eq!(
            notes_in("修好了同步卡顿\n\n- 新增 Google 登录\n", "zh-CN"),
            ["修好了同步卡顿", "新增 Google 登录"]
        );
        assert!(notes_in(" \n", "zh-CN").is_empty());
    }

    /// 装更新只经 `install_update`：绕开它装上的新版拿不到主密钥，重启就弹密码框。
    #[test]
    fn every_update_is_installed_in_one_place() {
        let source = include_str!("app_release.rs")
            .split("mod tests {")
            .next()
            .unwrap();
        assert_eq!(source.matches("update.install(").count(), 1);
        assert_eq!(source.matches("install_update(").count(), 2);
        assert!(!source.contains("download_and_install"));
    }

    /// 检查更新是 opt-in 联网：缺省必须关，而且还没问过。
    #[test]
    fn a_fresh_install_does_not_check_until_the_user_turns_it_on() {
        let settings = luna_config::Settings::default();
        assert!(!settings.update_check_on_launch());
        assert!(settings.update_startup_check_prompt().is_empty());
        assert!(luna_config::registry::spec(PROMPT_KEY).is_some());
    }

    /// 权限弹窗、设置页与隐私说明讲的要是同一件事（v1.1.0 发布判据）：默认本机，打开「录音也用云端转写」才外发。
    #[test]
    fn capture_usage_strings_cover_local_default_and_chosen_server() {
        let plist = include_str!("../../Info.plist");
        let settings = include_str!("../../../apps/desktop/src/i18n/locales/zh-CN/settings.json");
        let setting_name = "录音也用云端转写";
        assert!(settings.contains(&format!("\"remote_asr_enabled\": \"{setting_name}\"")));
        for key in [
            "NSMicrophoneUsageDescription",
            "NSAudioCaptureUsageDescription",
        ] {
            let value = plist
                .split(&format!("<key>{key}</key>"))
                .nth(1)
                .and_then(|rest| rest.split("</string>").next())
                .expect(key);
            assert!(value.contains("默认在本机转写"), "{key}");
            assert!(value.contains(setting_name), "{key}");
            assert!(value.contains("发送到你选择的服务端"), "{key}");
            for stale in ["全程本地", "不上传"] {
                assert!(!value.contains(stale), "{key} 不能写 {stale}");
            }
        }
    }

    #[test]
    fn updater_endpoint_is_the_official_release_manifest() {
        let conf = include_str!("../../tauri.conf.json");
        assert!(
            conf.contains("https://lunarca.app/releases/latest.json"),
            "更新清单地址必须是官网发布目录（客户端分发 D4）"
        );
    }
}
