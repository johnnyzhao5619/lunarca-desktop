//! 创作者自己的 YouTube 频道（ADR-196、PRD-19 §3.8）：连接、看数据、断开，与复盘笔记。
//!
//! 授权、接口与数据期限都在 `luna_youtube`；这里只把它接到保险箱、「严格本地」、应用启用与系统
//! 浏览器上（ADR-003）。没有 Google 客户端标识的构建里 [`youtube_status`] 回 `None`，入口不出现。

use std::sync::Arc;
use std::time::Duration;

use luna_config::apps::CREATOR_APP;
use luna_youtube::{
    ClientIdentity, Endpoints, Host, YouTube, YouTubeConnect, YouTubeDisconnect, YouTubeRefresh,
    YouTubeStatus,
};

use super::*;

/// 保险箱里的逻辑条目名（TDD-12 §2）。
const TOKEN_ENTRY: &str = "youtube/refresh-token";
/// 卸载「创作」或重置应用时还连着：界面先断开，再来一次（PRD-19-048）。
const CODE_STILL_CONNECTED: &str = "YOUTUBE_STILL_CONNECTED";
const SWEEP_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// 托管的连接；`None` = 这个构建没有 Google 客户端标识。
struct Connection(Option<Arc<YouTube>>);

struct AppHost(tauri::AppHandle);

impl AppHost {
    fn vault() -> Result<Arc<luna_config::SecretVault>, String> {
        crate::secrets::installed().ok_or_else(|| "secret vault not attached".to_owned())
    }
}

impl Host for AppHost {
    fn strict_local(&self) -> bool {
        self.0
            .try_state::<AppState>()
            .is_none_or(|state| state.strict_local())
    }

    fn enabled(&self) -> bool {
        self.0.try_state::<AppState>().is_some_and(|state| {
            luna_config::apps::is_enabled(&state.settings_snapshot(), CREATOR_APP.id)
        })
    }

    fn has_token(&self) -> bool {
        Self::vault().is_ok_and(|vault| vault.contains(TOKEN_ENTRY).unwrap_or(false))
    }

    fn read_token(&self) -> Result<Option<String>, String> {
        Self::vault()?
            .get_or_lost(TOKEN_ENTRY)
            .map_err(|err| err.to_string())
    }

    fn write_token(&self, token: &str) -> Result<(), String> {
        Self::vault()?
            .set(TOKEN_ENTRY, token)
            .map_err(|err| err.to_string())
    }

    fn delete_token(&self) -> Result<(), String> {
        Self::vault()?
            .delete(TOKEN_ENTRY)
            .map_err(|err| err.to_string())
    }
}

/// 官方标识走真的 Google；开发构建可以用 `LUNARCA_YOUTUBE_FAKE` 指到本机的假服务器
/// （`cargo run -p luna-youtube --example fake_google`），只认回环地址。
fn identity() -> Option<(ClientIdentity, Endpoints)> {
    #[cfg(debug_assertions)]
    if let Some(base) = std::env::var("LUNARCA_YOUTUBE_FAKE")
        .ok()
        .filter(|base| base.starts_with("http://127.0.0.1:"))
    {
        let fake = ClientIdentity {
            id: "fake".to_owned(),
            secret: None,
        };
        return Some((fake, Endpoints::under(&base)));
    }
    ClientIdentity::official().map(|identity| (identity, Endpoints::google()))
}

/// 托管连接并开始按天清理到期数据。须在 `AppState` 托管之后调用。
pub(crate) fn install_youtube(app: &tauri::AppHandle) {
    let youtube = identity().and_then(|(client, endpoints)| {
        let dir = app.path().app_data_dir().ok()?;
        let host = Arc::new(AppHost(app.clone()));
        Some(Arc::new(YouTube::new(client, endpoints, &dir, host)))
    });
    app.manage(Connection(youtube.clone()));
    if let Some(youtube) = youtube {
        tauri::async_runtime::spawn(async move {
            loop {
                youtube.sweep();
                tokio::time::sleep(SWEEP_EVERY).await;
            }
        });
    }
}

fn connection(app: &tauri::AppHandle) -> Option<Arc<YouTube>> {
    app.try_state::<Connection>()?.0.clone()
}

/// 取连接；「创作」没启用或这个构建没有这项功能时拒绝。
fn require_youtube(app: &tauri::AppHandle) -> Result<Arc<YouTube>, String> {
    require_app(app, &app.state::<AppState>(), CREATOR_APP.id)?;
    connection(app).ok_or_else(|| coded_error(app, "APP_DISABLED", "app-disabled"))
}

/// 卸载「创作」、重置应用之前：还连着就拒绝，让界面先走一遍断开。
pub(super) fn refuse_while_youtube_connected(app: &tauri::AppHandle) -> Result<(), String> {
    match connection(app) {
        Some(youtube) if youtube.status().connected => Err(CODE_STILL_CONNECTED.to_owned()),
        _ => Ok(()),
    }
}

/// 此刻的连接与上次读到的数字；`None` = 这个构建没有这项功能。不联网。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub(crate) fn youtube_status(app: tauri::AppHandle) -> Option<YouTubeStatus> {
    connection(&app).map(|youtube| youtube.status())
}

/// 在系统浏览器里授权并连接，等到有结果为止（用户同意、拒绝、取消，或满 10 分钟）。
///
/// # Errors
/// 「创作」没启用时返回稳定错误码；授权与联网的结果都在返回值里。
#[tauri::command]
#[specta::specta]
pub(crate) async fn youtube_connect(app: tauri::AppHandle) -> Result<YouTubeConnect, String> {
    let youtube = require_youtube(&app)?;
    let copy = backend_copy_arc(&app);
    let page = backend_text_with(
        copy.as_deref(),
        "creator-youtube-return",
        "可以回到 Lunarca 了",
    );
    Ok(youtube
        .connect(
            &page,
            |url| open_link_with_system(url).is_ok(),
            || crate::show_main_window(&app),
        )
        .await)
}

/// 等待授权时「重新打开浏览器」。
///
/// # Errors
/// 「创作」没启用，或系统打不开浏览器。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub(crate) fn youtube_reopen_browser(app: tauri::AppHandle) -> Result<(), String> {
    match require_youtube(&app)?.reopen_url() {
        Some(url) => open_link_with_system(url),
        None => Ok(()),
    }
}

/// 不连了：停止等待，或不选频道；已经给了的授权一并撤销。
#[tauri::command]
#[specta::specta]
pub(crate) async fn youtube_cancel_connect(app: tauri::AppHandle) {
    if let Some(youtube) = connection(&app) {
        youtube.cancel_connect().await;
    }
}

/// 账号下有几个频道时，连接选中的这一个。
///
/// # Errors
/// 「创作」没启用时返回稳定错误码。
#[tauri::command]
#[specta::specta]
pub(crate) async fn youtube_choose_channel(
    app: tauri::AppHandle,
    id: String,
) -> Result<YouTubeConnect, String> {
    Ok(require_youtube(&app)?.choose_channel(&id).await)
}

/// 取一次最新的数字；没取到时带回上次的与原因。
///
/// # Errors
/// 「创作」没启用时返回稳定错误码。
#[tauri::command]
#[specta::specta]
pub(crate) async fn youtube_refresh(app: tauri::AppHandle) -> Result<YouTubeRefresh, String> {
    Ok(require_youtube(&app)?.refresh().await)
}

/// 断开：先撤销授权，再删本机的授权与数字。`local_only` = 撤销送不到、用户选了「现在就删」。
/// 「创作」停用着也能断开（卸载要先走这一步）。
#[tauri::command]
#[specta::specta]
pub(crate) async fn youtube_disconnect(
    app: tauri::AppHandle,
    local_only: bool,
) -> YouTubeDisconnect {
    match connection(&app) {
        Some(youtube) => youtube.disconnect(local_only).await,
        None => YouTubeDisconnect::Done,
    }
}

/// 在项目里写一篇复盘笔记（PRD-19-027）：`<项目>-复盘.md`，写好视频链接与三个小标题，返回它的
/// 库相对路径。已有这篇时只把还没写进去的链接加在末尾。数字与标题不写进去（ADR-196 ⑤）。
///
/// # Errors
/// 「创作」没启用、库未打开或写盘失败时返回错误。
#[tauri::command]
#[specta::specta]
#[allow(clippy::needless_pass_by_value)]
pub(crate) fn youtube_review_note(
    app: tauri::AppHandle,
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    home: String,
    video_id: String,
) -> Result<String, String> {
    require_app(&app, &state, CREATOR_APP.id)?;
    let i18n = backend_copy_arc(&app);
    let copy = i18n.as_deref();
    let suffix = backend_text_with(copy, "creator-review-suffix", "复盘");
    let note_rel = project_note_rel(&home, &suffix);
    let link = format!("https://www.youtube.com/watch?v={video_id}");
    let headings = [
        backend_text_with(copy, "creator-review-goal", "原来想做到什么"),
        backend_text_with(copy, "creator-review-result", "结果怎样"),
        backend_text_with(copy, "creator-review-next", "下次怎么改"),
    ];
    let written = state.with_vault(window.label(), |vault| {
        write_review(vault, &note_rel, &link, &headings)
    })?;
    if let Some((content, created)) = written {
        broadcast_note_write(&app, window.label(), &note_rel, content);
        if created {
            emit_vault_changed_in_scope(
                &app,
                &note_rel,
                false,
                VaultChangeScope::for_window(window.label()),
            );
        }
    }
    Ok(note_rel)
}

/// 写好复盘笔记，返回写下的正文与「是不是新建的」；已经写过这条视频就什么都不写。
fn write_review(
    vault: &luna_vault::Vault,
    note_rel: &str,
    link: &str,
    headings: &[String; 3],
) -> Result<Option<(String, bool)>, String> {
    let existing = match vault.read(note_rel) {
        Ok(doc) => Some(doc.content),
        Err(luna_vault::VaultError::NotFound(_)) => None,
        Err(err) => return Err(vault_err(err)),
    };
    let Some(content) = review_note(existing.as_deref(), link, headings) else {
        return Ok(None);
    };
    vault.write(note_rel, &content).map_err(vault_err)?;
    Ok(Some((content, existing.is_none())))
}

/// 复盘笔记该写成什么样；已经写过这条视频就是 `None`。
fn review_note(existing: Option<&str>, link: &str, headings: &[String; 3]) -> Option<String> {
    let Some(existing) = existing.filter(|text| !text.trim().is_empty()) else {
        let sections: String = headings.iter().map(|h| format!("\n## {h}\n")).collect();
        return Some(format!("{link}\n{sections}"));
    };
    if existing.lines().any(|line| line.trim() == link) {
        return None;
    }
    Some(format!("{}\n\n{link}\n", existing.trim_end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINK: &str = "https://www.youtube.com/watch?v=abc";

    fn headings() -> [String; 3] {
        ["原来想做到什么", "结果怎样", "下次怎么改"].map(str::to_owned)
    }

    #[test]
    fn a_new_review_has_the_link_and_three_headings() {
        let note = review_note(None, LINK, &headings()).unwrap();
        assert_eq!(
            note,
            format!("{LINK}\n\n## 原来想做到什么\n\n## 结果怎样\n\n## 下次怎么改\n")
        );
    }

    #[test]
    fn an_existing_review_only_gains_a_link_it_does_not_have() {
        let mine = format!("{LINK}\n\n## 结果怎样\n\n比上一期好。\n");
        assert_eq!(review_note(Some(&mine), LINK, &headings()), None);
        let another = "https://www.youtube.com/watch?v=abcd";
        assert_eq!(
            review_note(Some(&mine), another, &headings()).unwrap(),
            format!("{}\n\n{another}\n", mine.trim_end())
        );
    }

    /// 已有那篇读不出来（还在 iCloud、编码不对）不等于没有：报错，一个字节都不动。
    #[test]
    fn a_review_that_cannot_be_read_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let vault = luna_vault::Vault::open(dir.path()).unwrap();
        let rel = "八秒周报/八秒周报-复盘.md";
        let (_, created) = write_review(&vault, rel, LINK, &headings())
            .unwrap()
            .unwrap();
        assert!(created);
        assert_eq!(write_review(&vault, rel, LINK, &headings()).unwrap(), None);

        let file = dir.path().join(rel);
        std::fs::write(&file, b"\xff\xfemine").unwrap();
        assert!(write_review(&vault, rel, LINK, &headings()).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"\xff\xfemine");
    }

    /// 卸载与重置都要先过断开那一关，且在动任何东西之前（PRD-19-048、TDD-12 §2.3）。重置的这一关排在
    /// 重启闸门之后：录音中等原因重置不了时，不能先把频道断开了。
    #[test]
    fn uninstall_and_reset_check_the_connection_first() {
        let guard = "refuse_while_youtube_connected(";
        let body = |source: &'static str, from: &str, to: &str| {
            let start = source.find(from).expect("start");
            let rest = &source[start..];
            rest[..rest.find(to).expect("end")].to_owned()
        };
        let uninstall = include_str!("apps.rs");
        assert!(body(uninstall, "\nfn uninstall(", "write_bit(").contains(guard));
        let reset = include_str!("footprint.rs");
        assert!(body(reset, "clear_for_restart(&app", "reset_device_state(").contains(guard));
    }
}
