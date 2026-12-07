//! 在应用里批准浏览器授权（TDD-19 §6，PRD-23-004）的宿主侧：`lunarca://oauth/approve` 送达、暂存、
//! 交给界面；用户同意或拒绝后用系统默认浏览器打开服务端交回的完成页（浏览器据此跳回客户端）。
//!
//! 核对服务器、取同意内容与提交决定在 [`luna_cloud::oauth_approval`]；这里只管三件它够不着的事：
//! 冷启动时链接比界面先到，所以**先存后通知**（界面挂载时取一次、收到事件再取一次）；完成页
//! 用系统浏览器打开（[`super::shell::open_link_with_system`]）；浏览器没打开时把完成地址留在进程
//! 内存里供「再试一次」。完成地址带一次性票据：不进日志、不进 `Debug`、不进事件载荷、不落盘。

use super::*;
use luna_access_schema::oauth::ApproveLink;
use luna_cloud::oauth_approval::OAuthApprovalDto;

/// 有一条批准链接送达（载荷为空：内容只经 [`oauth_approval_pending`] 取）。
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[tauri_specta(event_name = "oauth-approval://received")]
pub struct OAuthApprovalReceived {}

/// 已决定、系统浏览器却没打开的那一次。
struct Unopened {
    complete_url: String,
    client_name: String,
    approved: bool,
}

/// 完成地址带一次性票据，不进 `Debug`。
impl std::fmt::Debug for Unopened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Unopened")
            .field("approved", &self.approved)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Slot {
    link: ApproveLink,
    /// 取到同意内容后记下的客户端名字（完成提示用）。
    client_name: Option<String>,
    unopened: Option<Unopened>,
}

/// 待处理的那一条批准请求（单槽，后到覆盖先到：用户最后点的那一下才是他要处理的）。界面关掉
/// 或浏览器已打开完成页时清掉。
#[derive(Debug, Default)]
pub(crate) struct PendingApproval(Mutex<Option<Slot>>);

impl PendingApproval {
    fn receive(&self, link: ApproveLink) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(Slot {
                link,
                client_name: None,
                unopened: None,
            });
        }
    }

    fn link(&self) -> Option<ApproveLink> {
        self.0
            .lock()
            .ok()
            .and_then(|slot| slot.as_ref().map(|s| s.link.clone()))
    }

    /// 浏览器没打开的那一次的提示（不含完成地址）。
    fn unopened_state(&self) -> Option<OAuthApprovalDto> {
        let slot = self.0.lock().ok()?;
        let unopened = slot.as_ref()?.unopened.as_ref()?;
        Some(OAuthApprovalDto::BrowserFailed {
            client_name: unopened.client_name.clone(),
            approved: unopened.approved,
        })
    }

    /// 取到的同意内容的客户端名字记到同一条请求上（期间换了一条就不记）。
    fn remember_client(&self, link: &ApproveLink, name: &str) {
        if let Ok(mut slot) = self.0.lock() {
            if let Some(slot) = slot.as_mut().filter(|s| s.link == *link) {
                slot.client_name = Some(name.to_owned());
            }
        }
    }

    fn client_name(&self, link: &ApproveLink) -> String {
        self.0
            .lock()
            .ok()
            .and_then(|slot| {
                slot.as_ref()
                    .filter(|s| s.link == *link)
                    .and_then(|s| s.client_name.clone())
            })
            .unwrap_or_default()
    }

    /// 已决定：浏览器打开了就清掉这一条；没打开就把完成地址留在这一条上。
    fn settle(&self, link: &ApproveLink, unopened: Option<Unopened>) {
        if let Ok(mut slot) = self.0.lock() {
            if slot.as_ref().is_some_and(|s| s.link == *link) {
                match unopened {
                    Some(unopened) => {
                        if let Some(s) = slot.as_mut() {
                            s.unopened = Some(unopened);
                        }
                    }
                    None => *slot = None,
                }
            }
        }
    }

    fn take_unopened(&self) -> Option<(ApproveLink, Unopened)> {
        let mut slot = self.0.lock().ok()?;
        let s = slot.as_mut()?;
        let unopened = s.unopened.take()?;
        Some((s.link.clone(), unopened))
    }

    fn clear(&self) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = None;
        }
    }
}

/// 批准链接送达（入口按 host 分派过来，[`super::account::handle_incoming_deep_link`]）：只存不发
/// 网络、亮主窗、通知界面来取。
pub(crate) fn receive_approve_link(app: &tauri::AppHandle, link: ApproveLink) {
    if let Some(state) = app.try_state::<AppState>() {
        state.pending_approval.receive(link);
    }
    crate::show_main_window(app);
    let _ = OAuthApprovalReceived {}.emit(app);
}

fn cloud(app: &tauri::AppHandle) -> Option<Arc<luna_cloud::CloudClient>> {
    app.try_state::<luna_cloud::commands::CloudState>()
        .map(|cloud| Arc::clone(&cloud.0))
}

/// 取此刻待处理的那一条（没有为 `null`）：核对服务器并经账户会话取同意内容。不清除——界面关掉时
/// 调 [`oauth_approval_dismiss`]。
#[tauri::command]
#[specta::specta]
pub(crate) async fn oauth_approval_pending(app: tauri::AppHandle) -> Option<OAuthApprovalDto> {
    let state = app.try_state::<AppState>()?;
    if let Some(unopened) = state.pending_approval.unopened_state() {
        return Some(unopened);
    }
    let link = state.pending_approval.link()?;
    let cloud = cloud(&app)?;
    let dto = cloud.authorization_request(&link).await;
    if let OAuthApprovalDto::Ready { request, .. } = &dto {
        state
            .pending_approval
            .remember_client(&link, &request.client_name);
    }
    Some(dto)
}

/// 同意或拒绝界面上那一条（`request` 是同意内容里的请求 ID）。期间送达了另一条时不提交，直接给出
/// 新那一条的内容——用户没看过的请求不能被这一下同意。成功后用系统浏览器打开完成页。
#[tauri::command]
#[specta::specta]
pub(crate) async fn oauth_approval_decide(
    app: tauri::AppHandle,
    request: String,
    approve: bool,
) -> Option<OAuthApprovalDto> {
    let state = app.try_state::<AppState>()?;
    let link = state.pending_approval.link()?;
    if link.request.to_string() != request {
        return oauth_approval_pending(app.clone()).await;
    }
    let cloud = cloud(&app)?;
    let decided = match cloud.decide_authorization(&link, approve).await {
        Ok(decided) => decided,
        Err(dto) => return Some(dto),
    };
    let client_name = state.pending_approval.client_name(&link);
    Some(open_completion(
        &state.pending_approval,
        &link,
        Unopened {
            complete_url: decided.complete_url,
            client_name,
            approved: approve,
        },
    ))
}

/// 浏览器没打开时再试一次。
#[tauri::command]
#[specta::specta]
pub(crate) fn oauth_approval_reopen(state: tauri::State<'_, AppState>) -> Option<OAuthApprovalDto> {
    let (link, unopened) = state.pending_approval.take_unopened()?;
    Some(open_completion(&state.pending_approval, &link, unopened))
}

/// 界面关掉了（决定过或没决定）：清掉这一条。没决定的请求在浏览器里照样等到过期。
#[tauri::command]
#[specta::specta]
pub(crate) fn oauth_approval_dismiss(state: tauri::State<'_, AppState>) {
    state.pending_approval.clear();
}

fn open_completion(
    pending: &PendingApproval,
    link: &ApproveLink,
    unopened: Unopened,
) -> OAuthApprovalDto {
    let client_name = unopened.client_name.clone();
    let approved = unopened.approved;
    match super::shell::open_link_with_system(&unopened.complete_url) {
        Ok(()) => {
            pending.settle(link, None);
            OAuthApprovalDto::Completed {
                client_name,
                approved,
            }
        }
        Err(err) => {
            // 错误串只有退出码或系统错误，不含地址。
            eprintln!("[oauth] 打开授权完成页失败：{err}");
            pending.settle(link, Some(unopened));
            OAuthApprovalDto::BrowserFailed {
                client_name,
                approved,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(n: u128) -> ApproveLink {
        ApproveLink {
            server: "https://api.lunarca.app".into(),
            request: uuid::Uuid::from_u128(n),
        }
    }

    fn unopened() -> Unopened {
        Unopened {
            complete_url: "https://api.lunarca.app/v1/oauth/authorize/complete?ticket=secret"
                .into(),
            client_name: "Claude".into(),
            approved: true,
        }
    }

    #[test]
    fn a_later_link_replaces_one_not_yet_handled() {
        let pending = PendingApproval::default();
        assert_eq!(pending.link(), None);
        pending.receive(link(1));
        pending.remember_client(&link(1), "ChatGPT");
        pending.receive(link(2));
        assert_eq!(pending.link(), Some(link(2)));
        // 名字是上一条的，不跟到新的这一条上。
        assert_eq!(pending.client_name(&link(2)), "");
        pending.remember_client(&link(1), "ChatGPT");
        assert_eq!(pending.client_name(&link(2)), "");
        pending.remember_client(&link(2), "Claude");
        assert_eq!(pending.client_name(&link(2)), "Claude");
        pending.clear();
        assert_eq!(pending.link(), None);
    }

    #[test]
    fn an_unopened_completion_is_kept_for_retry_and_cleared_once_opened() {
        let pending = PendingApproval::default();
        pending.receive(link(1));
        pending.settle(&link(1), Some(unopened()));
        assert!(matches!(
            pending.unopened_state(),
            Some(OAuthApprovalDto::BrowserFailed { approved: true, ref client_name }) if client_name == "Claude"
        ));
        let (taken, again) = pending.take_unopened().expect("留着");
        assert_eq!(taken, link(1));
        assert!(pending.unopened_state().is_none());
        pending.settle(&link(1), Some(again));
        pending.settle(&link(1), None);
        assert_eq!(pending.link(), None, "浏览器打开了就清掉");
    }

    #[test]
    fn settling_an_old_link_leaves_the_new_one_alone() {
        let pending = PendingApproval::default();
        pending.receive(link(2));
        pending.settle(&link(1), None);
        assert_eq!(pending.link(), Some(link(2)));
        pending.settle(&link(1), Some(unopened()));
        assert!(pending.unopened_state().is_none());
    }

    #[test]
    fn the_complete_url_never_reaches_debug() {
        let pending = PendingApproval::default();
        pending.receive(link(1));
        pending.settle(&link(1), Some(unopened()));
        assert!(!format!("{pending:?}").contains("secret"));
        assert!(!format!("{:?}", unopened()).contains("secret"));
    }
}
