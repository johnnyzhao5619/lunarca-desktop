//! 在应用里批准浏览器授权（TDD-19 §6，PRD-23-004）：核对深链指向的服务器、经账户会话取同意内容、
//! 提交同意或拒绝。
//!
//! 服务端网页不放口令框（ADR-158 ⑤），第三方客户端发起的授权由浏览器等待页打开
//! [`ApproveLink`]，同意在已登录的桌面里做。线上形状只取共享契约 [`luna_access_schema::oauth`]：
//! - `GET /v1/account/oauth/requests/{id}` → [`AuthorizationRequestView`]；不存在或已过期 404
//!   `authorization_not_found`，已同意或拒绝过 409 `authorization_decided`。
//! - `POST /v1/account/oauth/requests/{id}` [`AuthorizationDecision`] → [`AuthorizationDecided`]；
//!   一项都授不出 403 `scope_unavailable`，满额 409 `credentials_full`。
//!
//! 未登录、严格本地、深链指向的不是登录的那台时一个字节都不发。`complete_url` 带一次性票据：
//! 不进日志、不进 `Debug`、不落盘，只交给宿主用系统浏览器打开。

use luna_access_schema::codes;
use luna_access_schema::oauth::{
    ApproveLink, AuthorizationDecided, AuthorizationDecision, AuthorizationRequestView,
};
use reqwest::Url;
use serde::Serialize;

use crate::client::CloudClient;
use crate::error::CloudError;

const REQUESTS_PATH: &str = "/v1/account/oauth/requests";

/// 同意按钮为什么不能点（Rust 判定，界面只渲染原因）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalBlock {
    /// 已连接的应用达到上限：先在账户页断开一个。
    Full,
    /// 申请的能力一项都授不出（账户权益 × 部署宣告）。
    NothingGrantable,
}

/// 同意框此刻的样子。
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OAuthApprovalDto {
    /// 没登录（或会话已失效）：先登录，再回浏览器重新连接。
    NotSignedIn,
    /// 严格本地模式拦着联网。
    StrictLocal,
    /// 请求来自另一台服务器（两者都是去掉末尾 `/` 的根地址）。
    OtherServer { requested: String, current: String },
    /// 请求不存在或已过期：回到那个应用重新连接。
    Expired,
    /// 这个请求已经同意或拒绝过。
    Decided,
    /// 同意内容；`block` 非空时同意按钮不可点。
    Ready {
        request: AuthorizationRequestView,
        block: Option<ApprovalBlock>,
    },
    /// 提交同意时服务端答满额。
    CredentialsFull,
    /// 提交同意时服务端答一项都授不出。
    ScopeUnavailable,
    /// 已决定，浏览器已打开完成页（它会跳回客户端）。
    Completed { client_name: String, approved: bool },
    /// 已决定，但系统浏览器没能打开：完成地址留在进程内存里，可以再试一次。
    BrowserFailed { client_name: String, approved: bool },
    /// 其余失败（连不上、服务端出错……）。
    Failed { error: CloudError },
}

impl OAuthApprovalDto {
    /// 取到的同意内容 → 界面状态（同意按钮可不可点与 [`AuthorizationRequestView::can_approve`]
    /// 同一判据，这里再分出原因）。
    #[must_use]
    pub fn ready(request: AuthorizationRequestView) -> Self {
        let block = if request.connected >= request.max_connected {
            Some(ApprovalBlock::Full)
        } else if !request.scopes.iter().any(|offer| offer.grantable) {
            Some(ApprovalBlock::NothingGrantable)
        } else {
            None
        };
        Self::Ready { request, block }
    }

    /// 错误 → 界面状态：接入层的稳定码各有一态，其余原样交给通用错误文案。
    #[must_use]
    pub fn from_error(err: CloudError) -> Self {
        match err {
            CloudError::StrictLocalBlocked => Self::StrictLocal,
            CloudError::NotLoggedIn | CloudError::NeedsRelogin => Self::NotSignedIn,
            CloudError::Server {
                status: 404,
                ref error_code,
            } if error_code == codes::AUTHORIZATION_NOT_FOUND => Self::Expired,
            CloudError::Server {
                status: 409,
                ref error_code,
            } if error_code == codes::AUTHORIZATION_DECIDED => Self::Decided,
            CloudError::Server {
                status: 409,
                ref error_code,
            } if error_code == codes::CREDENTIALS_FULL => Self::CredentialsFull,
            CloudError::Server {
                status: 403,
                ref error_code,
            } if error_code == codes::SCOPE_UNAVAILABLE => Self::ScopeUnavailable,
            error => Self::Failed { error },
        }
    }
}

/// 地址的比较形：scheme 与主机小写、默认端口省略，后接路径（不含查询与片段）。只认 http/https。
fn comparable(url: &Url) -> Option<String> {
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{}://{host}{port}{}", url.scheme(), url.path()))
}

/// 根地址的比较形（[`comparable`] 再去掉末尾 `/`）。解析不了为 `None`。
fn normalized_root(raw: &str) -> Option<String> {
    let url = Url::parse(raw.trim()).ok()?;
    comparable(&url).map(|s| s.trim_end_matches('/').to_owned())
}

/// 两个根地址是不是同一台服务器（[`normalized_root`] 之后逐字相等）。
#[must_use]
pub fn same_server(a: &str, b: &str) -> bool {
    matches!((normalized_root(a), normalized_root(b)), (Some(x), Some(y)) if x == y)
}

/// 完成地址必须落在发起请求的那台服务器上（同 scheme / 主机 / 端口、路径在根之下）：交给系统
/// 浏览器的只能是那台服务器自己的完成页。
fn on_server(complete_url: &str, server: &str) -> bool {
    let (Some(target), Some(root)) = (
        Url::parse(complete_url).ok().as_ref().and_then(comparable),
        normalized_root(server),
    ) else {
        return false;
    };
    target.starts_with(&format!("{root}/"))
}

impl CloudClient {
    /// 发请求之前的核对（零网络）：严格本地、没登录、深链指向的不是登录的那台都直接给出原因。
    #[must_use]
    pub fn approval_precheck(&self, link: &ApproveLink) -> Option<OAuthApprovalDto> {
        if let Err(err) = self.require_session() {
            return Some(OAuthApprovalDto::from_error(err));
        }
        let current = self.config().api_base.clone();
        if same_server(&link.server, &current) {
            None
        } else {
            Some(OAuthApprovalDto::OtherServer {
                requested: link.server.clone(),
                current,
            })
        }
    }

    /// 取同意内容（核对不过不发请求）。
    pub async fn authorization_request(&self, link: &ApproveLink) -> OAuthApprovalDto {
        if let Some(blocked) = self.approval_precheck(link) {
            return blocked;
        }
        let path = format!("{REQUESTS_PATH}/{}", link.request);
        let response = match self.authed_with(reqwest::Method::GET, &path, |r| r).await {
            Ok(response) => response,
            Err(err) => return OAuthApprovalDto::from_error(err),
        };
        match response.json::<AuthorizationRequestView>().await {
            Ok(view) => OAuthApprovalDto::ready(view),
            Err(err) => {
                OAuthApprovalDto::from_error(CloudError::body(&err, &self.config().api_base))
            }
        }
    }

    /// 提交同意或拒绝。成功给完成地址（调用方用系统浏览器打开，不留副本）；其余给界面状态。
    ///
    /// # Errors
    /// 核对不过、服务端拒绝、完成地址不在这台服务器上，都以界面状态返回。
    pub async fn decide_authorization(
        &self,
        link: &ApproveLink,
        approve: bool,
    ) -> Result<AuthorizationDecided, OAuthApprovalDto> {
        if let Some(blocked) = self.approval_precheck(link) {
            return Err(blocked);
        }
        let path = format!("{REQUESTS_PATH}/{}", link.request);
        let body = AuthorizationDecision { approve };
        let response = self
            .authed_with(reqwest::Method::POST, &path, |r| r.json(&body))
            .await
            .map_err(OAuthApprovalDto::from_error)?;
        let base = self.config().api_base.clone();
        let decided: AuthorizationDecided = response
            .json()
            .await
            .map_err(|err| OAuthApprovalDto::from_error(CloudError::body(&err, &base)))?;
        if !on_server(&decided.complete_url, &link.server) {
            return Err(OAuthApprovalDto::Failed {
                error: CloudError::UnreadableResponse {
                    host: crate::config::server_bucket(&base),
                    detail: "complete_url is not on this server".to_owned(),
                },
            });
        }
        Ok(decided)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(connected: u32, grantable: bool) -> AuthorizationRequestView {
        serde_json::from_value(serde_json::json!({
            "id": "00000000-0000-4000-8000-000000000007",
            "client_name": "ChatGPT",
            "client_verified": false,
            "redirect": { "kind": "website", "host": "chatgpt.com" },
            "scopes": [{ "scope": "twin_drafts", "grantable": grantable }],
            "connected": connected,
            "max_connected": 10,
            "expires_at": "2026-12-06T10:00:00Z",
        }))
        .expect("服务端形状")
    }

    #[test]
    fn servers_compare_after_normalizing() {
        assert!(same_server(
            "https://API.Lunarca.app/",
            "https://api.lunarca.app"
        ));
        assert!(same_server(
            "HTTPS://api.lunarca.app:443",
            "https://api.lunarca.app"
        ));
        assert!(same_server(
            "https://10.0.0.62:8443",
            "https://10.0.0.62:8443/"
        ));
        assert!(!same_server("https://10.0.0.62:8443", "https://10.0.0.62"));
        assert!(!same_server(
            "http://api.lunarca.app",
            "https://api.lunarca.app"
        ));
        assert!(!same_server(
            "https://evil.example",
            "https://api.lunarca.app"
        ));
        assert!(!same_server("not a url", "not a url"));
    }

    #[test]
    fn the_complete_url_must_be_on_the_requesting_server() {
        let server = "https://api.lunarca.app";
        assert!(on_server(
            "https://api.lunarca.app/v1/oauth/authorize/complete?ticket=t",
            server
        ));
        assert!(on_server(
            "https://API.lunarca.app:443/v1/oauth/authorize/complete?ticket=t",
            server
        ));
        assert!(!on_server("https://evil.example/complete?ticket=t", server));
        assert!(!on_server("https://api.lunarca.app.evil.example/x", server));
        assert!(!on_server("http://api.lunarca.app/x", server));
        assert!(!on_server("lunarca://oauth/approve", server));
        assert!(!on_server("javascript:alert(1)", server));
        // 部署根带路径时，完成页要在那个路径之下。
        let prefixed = "https://corp.example/lunarca";
        assert!(on_server(
            "https://corp.example/lunarca/v1/oauth/x",
            prefixed
        ));
        assert!(!on_server("https://corp.example/lunarcax/v1", prefixed));
        assert!(!on_server("https://corp.example/other", prefixed));
    }

    #[test]
    fn a_view_explains_why_approval_is_blocked() {
        assert!(matches!(
            OAuthApprovalDto::ready(view(3, true)),
            OAuthApprovalDto::Ready { block: None, .. }
        ));
        assert!(matches!(
            OAuthApprovalDto::ready(view(10, true)),
            OAuthApprovalDto::Ready {
                block: Some(ApprovalBlock::Full),
                ..
            }
        ));
        assert!(matches!(
            OAuthApprovalDto::ready(view(3, false)),
            OAuthApprovalDto::Ready {
                block: Some(ApprovalBlock::NothingGrantable),
                ..
            }
        ));
        // 与契约的可点判据一致。
        for (connected, grantable) in [(3, true), (10, true), (3, false), (10, false)] {
            let request = view(connected, grantable);
            let can = request.can_approve();
            let OAuthApprovalDto::Ready { block, .. } = OAuthApprovalDto::ready(request) else {
                unreachable!()
            };
            assert_eq!(can, block.is_none());
        }
    }

    #[test]
    fn the_wire_shape_is_tagged() {
        let ready = serde_json::to_value(OAuthApprovalDto::ready(view(3, true))).unwrap();
        assert_eq!(ready["kind"], "ready");
        assert_eq!(ready["block"], serde_json::Value::Null);
        assert_eq!(ready["request"]["redirect"]["kind"], "website");
        let other = serde_json::to_value(OAuthApprovalDto::OtherServer {
            requested: "https://a.example".into(),
            current: "https://b.example".into(),
        })
        .unwrap();
        assert_eq!(
            other,
            serde_json::json!({
                "kind": "other_server",
                "requested": "https://a.example",
                "current": "https://b.example",
            })
        );
    }

    #[test]
    fn errors_map_to_their_states() {
        let server = |status, code: &str| CloudError::Server {
            status,
            error_code: code.to_owned(),
        };
        let cases = [
            (CloudError::StrictLocalBlocked, "strict_local"),
            (CloudError::NotLoggedIn, "not_signed_in"),
            (CloudError::NeedsRelogin, "not_signed_in"),
            (server(404, codes::AUTHORIZATION_NOT_FOUND), "expired"),
            (server(409, codes::AUTHORIZATION_DECIDED), "decided"),
            (server(409, codes::CREDENTIALS_FULL), "credentials_full"),
            (server(403, codes::SCOPE_UNAVAILABLE), "scope_unavailable"),
            // 码对不上状态（旧服务端没有这条路由）照通用失败说。
            (server(404, "unknown"), "failed"),
            (server(500, codes::AUTHORIZATION_DECIDED), "failed"),
        ];
        for (err, kind) in cases {
            let dto = serde_json::to_value(OAuthApprovalDto::from_error(err)).unwrap();
            assert_eq!(dto["kind"], kind);
        }
    }
}
