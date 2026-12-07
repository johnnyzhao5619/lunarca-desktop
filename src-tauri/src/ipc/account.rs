//! 账户的宿主侧（统一登录，ADR-155）：变化广播 + `lunarca://connect` 送达。
//!
//! 账户状态本身（登录了哪台、登录到哪一步）的事实源在 `luna_cloud::account`；这里只做两件
//! 它够不着的事——把全量状态推给每个窗口，以及接住系统送来的链接。

use super::*;

/// 账户变了（选定服务器 / 登录 / 退出 / 等浏览器 / 收到链接）。载荷是**全量**状态：
/// 主窗与设置窗各自订阅同一事件、读同一份 Rust 状态，不各自推导。
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[tauri_specta(event_name = "account://changed")]
pub struct AccountChanged {
    pub state: luna_cloud::account::AccountStateDto,
}

/// 广播一次账户全量状态。
pub(crate) fn emit_account_changed(app: &tauri::AppHandle) {
    if let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() {
        let _ = AccountChanged {
            state: cloud.0.account_state(),
        }
        .emit(app);
    }
}

/// 一条 `lunarca://` 链接归谁处理（同一个入口按 host 分派，ADR-141 ⑥）。
#[derive(Debug, PartialEq, Eq)]
enum DeepLinkRoute {
    /// 指向库里内容（`open` / `search` / `new`）。
    Vault,
    /// 「在 Lunarca 中批准」（`oauth/approve`，TDD-19 §6）。
    Approve(luna_access_schema::oauth::ApproveLink),
    /// 其余交给账户（连接链接；解析不了的也由它如实拒绝）。
    Account,
}

fn route_deep_link(url: &str) -> DeepLinkRoute {
    if luna_vault::uri::is_vault_link(url) {
        DeepLinkRoute::Vault
    } else if let Some(link) = luna_access_schema::oauth::ApproveLink::parse(url) {
        DeepLinkRoute::Approve(link)
    } else {
        DeepLinkRoute::Account
    }
}

/// URL scheme 送达（运行中或冷启动）：交给云客户端**只存不发**、亮主窗、去账户页、广播。
/// 不写任何东西、不发网络请求（ADR-037）——用户在登录界面点「继续」才开始核验。
pub(crate) fn handle_incoming_deep_link(app: &tauri::AppHandle, url: &str) {
    match route_deep_link(url) {
        DeepLinkRoute::Vault => {
            super::vault_links::receive_vault_link(app, url);
            return;
        }
        DeepLinkRoute::Approve(link) => {
            super::oauth_approval::receive_approve_link(app, link);
            return;
        }
        DeepLinkRoute::Account => {}
    }
    let Some(cloud) = app.try_state::<luna_cloud::commands::CloudState>() else {
        return;
    };
    if let Err(rejection) = cloud.0.stash_incoming_link(url) {
        eprintln!("[account] 收到无法解析的 lunarca:// 链接（{rejection}），已忽略");
        return;
    }
    crate::show_main_window(app);
    // 存下再通知（[`super::request_workspace_navigation`]）：冷启动时工作区还没挂上，只发事件
    // 的话这一跳会丢——链接本身已存进云客户端，丢的是"去账户页"。
    super::request_workspace_navigation(app, "settings://account".to_owned());
    emit_account_changed(app);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_links_are_routed_by_host() {
        assert_eq!(
            route_deep_link("lunarca://open?vault=01a10c9a-670b-72d1-a3cb-675742d38201&path=a.md"),
            DeepLinkRoute::Vault
        );
        let approve = "lunarca://oauth/approve?server=https%3A%2F%2Fapi.lunarca.app%2F\
                       &request=00000000-0000-4000-8000-000000000007";
        match route_deep_link(approve) {
            DeepLinkRoute::Approve(link) => {
                assert_eq!(link.server, "https://api.lunarca.app");
                assert_eq!(
                    link.request.to_string(),
                    "00000000-0000-4000-8000-000000000007"
                );
            }
            other => panic!("应为批准链接：{other:?}"),
        }
        // 批准链接缺参数不冒充别的：交给账户如实拒绝。
        assert_eq!(
            route_deep_link("lunarca://oauth/approve?server=https://api.lunarca.app"),
            DeepLinkRoute::Account
        );
        assert_eq!(
            route_deep_link("lunarca://connect?server=https://10.0.0.62:8443"),
            DeepLinkRoute::Account
        );
    }
}
