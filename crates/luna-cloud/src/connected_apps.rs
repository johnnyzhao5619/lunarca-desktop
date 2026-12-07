//! 账户页「已连接的应用」（TDD-19 §5–§6，PRD-23-002/003）：接入凭据的列表、签发访问密钥与断开。
//!
//! 线上形状只取共享契约 [`luna_access_schema`]：
//! - `GET /v1/account/credentials` → [`CredentialList`]（只列有效的）。
//! - `POST /v1/account/credentials` [`IssueAccessKeyRequest`] → 201 [`IssuedAccessKey`]（明文只此一次）；
//!   满额 409 `credentials_full`，作用域不在权益内 403 `insufficient_scope`。
//! - `DELETE /v1/account/credentials/{id}` → 204，幂等；降档、冻结或卸载相应应用后照样能断开。
//!
//! 都只认账户会话。桌面不保存明文（ADR-155 ④）：签发结果只交给界面显示一次供复制，不进快照、日志
//! 与本机存储。

use std::collections::BTreeSet;

use luna_access_schema::{
    AccessScope, CredentialList, CredentialView, IssueAccessKeyRequest, IssuedAccessKey,
    MAX_ACTIVE_CREDENTIALS,
};
use serde::Serialize;

use crate::client::CloudClient;
use crate::error::CloudError;
use crate::hookup::Hookup;

const CREDENTIALS_PATH: &str = "/v1/account/credentials";

/// 「已连接的应用」的快照：凭据列表、可签发的作用域与接法（随列表、签发、断开一起下发）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct ConnectedAppsDto {
    pub credentials: Vec<CredentialView>,
    /// 新建访问密钥对话框可勾的作用域（账户此刻可授的，按线上写法排序）；为空即不提供新建。
    pub available_scopes: Vec<AccessScope>,
    /// 对话框默认勾的那一项。
    pub default_scope: Option<AccessScope>,
    /// 达到上限（[`MAX_ACTIVE_CREDENTIALS`]）：新建不可用，先断开一个。
    pub full: bool,
    /// MCP 地址与各客户端的接法（不带密钥，走浏览器授权）。
    pub hookup: Hookup,
}

/// 签发结果：明文与带密钥的接法只此一次，界面显示后即丢。
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct IssuedAccessKeyDto {
    pub issued: IssuedAccessKey,
    /// 带这把密钥的接法（复制即用）。
    pub hookup: Hookup,
    /// 签发后的列表。
    pub apps: ConnectedAppsDto,
}

/// 明文（`issued.key` 与接法里的密钥）不进 `Debug`。
impl std::fmt::Debug for IssuedAccessKeyDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedAccessKeyDto")
            .field("issued", &self.issued)
            .field("apps", &self.apps)
            .finish_non_exhaustive()
    }
}

/// 账户此刻可授的作用域：推理按能力清单（不知道 = 可授，与 [`CloudClient::capability_allowed`]
/// 同一口径，服务端照样按权益再查）；会议分身要获授语音合成且部署宣告了中转。
#[must_use]
pub fn available_scopes(
    capabilities: Option<&[String]>,
    speak_granted: bool,
    twin_available: bool,
) -> Vec<AccessScope> {
    AccessScope::ALL
        .into_iter()
        .filter(|scope| match scope {
            AccessScope::Inference => capabilities.is_none_or(|list| !list.is_empty()),
            AccessScope::TwinDrafts => speak_granted && twin_available,
        })
        .collect()
}

impl ConnectedAppsDto {
    /// 由服务端列表与本机已知的权益合成。
    #[must_use]
    pub fn compose(list: CredentialList, available: Vec<AccessScope>, hookup: Hookup) -> Self {
        let full = list.credentials.len() >= MAX_ACTIVE_CREDENTIALS;
        Self {
            credentials: list.credentials,
            default_scope: available.first().copied(),
            available_scopes: available,
            full,
            hookup,
        }
    }

    /// 带某个作用域的行（功能页的连接卡片，TDD-19 §6）。
    pub fn with_scope(&self, scope: AccessScope) -> impl Iterator<Item = &CredentialView> {
        self.credentials
            .iter()
            .filter(move |row| row.scopes.contains(&scope))
    }
}

impl CloudClient {
    /// 本账户此刻可授的作用域（零网络，按上一次取到的权益与部署事实）。
    #[must_use]
    pub fn grantable_scopes(&self) -> Vec<AccessScope> {
        available_scopes(
            self.allowed_capabilities().as_deref(),
            self.speak_entitlement().is_some(),
            self.deployment_facts().is_some_and(|f| f.twin_available),
        )
    }

    /// 当前服务器的接法（不带密钥）。
    #[must_use]
    pub fn hookup(&self, key: Option<&str>) -> Hookup {
        Hookup::generate(&self.config().api_base, key)
    }

    /// 本账户的有效接入凭据。
    ///
    /// # Errors
    /// 未登录 [`CloudError::NotSignedIn`]；其余按 [`CloudError::Server`] 与网络错误返回。
    pub async fn credentials(&self) -> Result<CredentialList, CloudError> {
        let response = self
            .authed_with(reqwest::Method::GET, CREDENTIALS_PATH, |r| r)
            .await?;
        response
            .json()
            .await
            .map_err(|err| CloudError::body(&err, &self.config().api_base))
    }

    /// 「已连接的应用」的快照。
    ///
    /// # Errors
    /// 同 [`Self::credentials`]。
    pub async fn connected_apps(&self) -> Result<ConnectedAppsDto, CloudError> {
        let list = self.credentials().await?;
        Ok(ConnectedAppsDto::compose(
            list,
            self.grantable_scopes(),
            self.hookup(None),
        ))
    }

    /// 签发一把访问密钥（名字与作用域的校验在服务端，按共享契约同一规则）。
    ///
    /// # Errors
    /// 名字为空或没勾作用域 400 `invalid_input`；满额 409 `credentials_full`；作用域不在权益内
    /// 403 `insufficient_scope`；冻结 403 `account_frozen`。
    pub async fn issue_access_key(
        &self,
        name: &str,
        scopes: BTreeSet<AccessScope>,
    ) -> Result<IssuedAccessKeyDto, CloudError> {
        let body = IssueAccessKeyRequest {
            name: name.to_owned(),
            scopes,
        };
        let response = self
            .authed_with(reqwest::Method::POST, CREDENTIALS_PATH, |r| r.json(&body))
            .await?;
        let issued: IssuedAccessKey = response
            .json()
            .await
            .map_err(|err| CloudError::body(&err, &self.config().api_base))?;
        let hookup = self.hookup(Some(&issued.key));
        let apps = self.connected_apps().await?;
        Ok(IssuedAccessKeyDto {
            issued,
            hookup,
            apps,
        })
    }

    /// 断开一个已连接的应用（吊销那一行凭据，幂等），回断开后的列表。
    ///
    /// # Errors
    /// 同 [`Self::credentials`]。
    pub async fn disconnect_app(&self, id: &str) -> Result<ConnectedAppsDto, CloudError> {
        self.authed_with(
            reqwest::Method::DELETE,
            &format!("{CREDENTIALS_PATH}/{id}"),
            |r| r,
        )
        .await?;
        self.connected_apps().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn list(rows: usize) -> CredentialList {
        let row = |i: usize| {
            json!({
                "id": format!("00000000-0000-4000-8000-{i:012}"),
                "name": format!("app {i}"),
                "kind": "key",
                "prefix": "lk_abcdef",
                "scopes": ["twin_drafts"],
                "issued_by": "account",
                "created_at": "2026-12-04T08:00:00Z",
                "last_used_at": null,
                "twin": { "last_draft_at": null, "receipts_open": false }
            })
        };
        serde_json::from_value(json!({ "credentials": (0..rows).map(row).collect::<Vec<_>>() }))
            .expect("服务端形状")
    }

    #[test]
    fn scopes_follow_the_known_entitlements() {
        assert_eq!(
            available_scopes(None, true, true),
            vec![AccessScope::Inference, AccessScope::TwinDrafts]
        );
        assert_eq!(
            available_scopes(Some(&[]), true, true),
            vec![AccessScope::TwinDrafts]
        );
        assert_eq!(
            available_scopes(Some(&["chat".to_owned()]), true, false),
            vec![AccessScope::Inference]
        );
        assert!(available_scopes(Some(&[]), false, true).is_empty());
    }

    #[test]
    fn the_snapshot_marks_the_limit_and_the_default_scope() {
        let hookup = Hookup::generate("https://api.example.test", None);
        let nine =
            ConnectedAppsDto::compose(list(9), vec![AccessScope::TwinDrafts], hookup.clone());
        assert!(!nine.full);
        assert_eq!(nine.default_scope, Some(AccessScope::TwinDrafts));
        assert_eq!(nine.with_scope(AccessScope::TwinDrafts).count(), 9);
        assert_eq!(nine.with_scope(AccessScope::Inference).count(), 0);
        let ten = ConnectedAppsDto::compose(list(10), Vec::new(), hookup);
        assert!(ten.full);
        assert_eq!(ten.default_scope, None);
    }

    #[test]
    fn the_issued_key_never_reaches_debug() {
        let credential = list(1).credentials.remove(0);
        let hookup = Hookup::generate("https://api.example.test", Some("lk_secret_plaintext"));
        let dto = IssuedAccessKeyDto {
            issued: IssuedAccessKey {
                credential,
                key: "lk_secret_plaintext".into(),
            },
            hookup: hookup.clone(),
            apps: ConnectedAppsDto::compose(list(1), Vec::new(), hookup),
        };
        assert!(!format!("{dto:?}").contains("secret"));
    }
}
