//! 接入凭据：「已连接的应用」的列表、签发访问密钥（TDD-19 §2、§5，PRD-23-002/003）。
//!
//! 一行凭据要么是访问密钥（`kind = key`，给自建程序与脚本），要么是一次浏览器授权
//! （`kind = oauth`，给支持授权的客户端）。两种合计每账户至多 [`MAX_ACTIVE_CREDENTIALS`] 行。
//! 明文只在签发结果（[`IssuedAccessKey`]）里出现一次，库里只存散列。

use std::collections::BTreeSet;
use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::scope::AccessScope;

/// 每账户有效凭据（两种合计）上限；满额签发回 409 [`crate::codes::CREDENTIALS_FULL`]，同意页不给同意。
pub const MAX_ACTIVE_CREDENTIALS: usize = 10;

/// 凭据名字的上限（Unicode 标量），超出截断。
pub const CREDENTIAL_NAME_MAX_CHARS: usize = 100;

/// 访问密钥明文的前缀：用户与密钥扫描器一眼认出这是 Lunarca 的密钥。
pub const ACCESS_KEY_PREFIX: &str = "lk_";

/// 列表里展示的前缀长度（含 [`ACCESS_KEY_PREFIX`]），足以区分、不足以反推明文。
pub const ACCESS_KEY_DISPLAY_CHARS: usize = 9;

/// 谁签发的。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssuedBy {
    /// 账户本人（「已连接的应用」或同意页）。
    Account,
    /// 运营在控制台代签发（复核与审计同 PRD-17-016）。
    Operator,
}

/// 这行凭据是怎么接入的。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CredentialOrigin {
    /// 访问密钥：列表里只显示展示前缀。
    Key { prefix: String },
    /// 浏览器授权：名字取客户端登记的名字；未经预登记或可信列表核实的客户端 `verified = false`。
    Oauth { verified: bool },
}

/// 「已连接的应用」里的一行（`GET /v1/account/credentials`）。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialView {
    pub id: Uuid,
    pub name: String,
    #[serde(flatten)]
    pub origin: CredentialOrigin,
    /// 非空，闭集的子集。
    pub scopes: BTreeSet<AccessScope>,
    pub issued_by: IssuedBy,
    pub created_at: DateTime<Utc>,
    /// 最近一次成功鉴权（每行每分钟至多更新一次）。
    pub last_used_at: Option<DateTime<Utc>>,
    /// 会议分身的活动列；只在带 [`AccessScope::TwinDrafts`] 的行上出现。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub twin: Option<TwinActivity>,
}

/// 凭据行上会议分身的活动列（「已连接的应用」与连接卡片，TDD-18 §5.1）。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwinActivity {
    /// 最近一次送稿收下的时刻。
    pub last_draft_at: Option<DateTime<Utc>>,
    /// 此刻是否开着回执订阅（SSE）。
    pub receipts_open: bool,
}

/// `GET /v1/account/credentials` 的返回。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CredentialList {
    pub credentials: Vec<CredentialView>,
}

/// `POST /v1/account/credentials`：签发访问密钥。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueAccessKeyRequest {
    pub name: String,
    pub scopes: BTreeSet<AccessScope>,
}

/// 签发请求不合法（[`crate::codes::INVALID_INPUT`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssueError {
    /// 名字去掉首尾空白后为空。
    EmptyName,
    /// 一个作用域都没勾。
    NoScope,
}

impl fmt::Display for IssueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::EmptyName => "name must not be empty",
            Self::NoScope => "scopes must not be empty",
        })
    }
}

impl std::error::Error for IssueError {}

impl IssueAccessKeyRequest {
    /// 校验并返回规范化的名字。作用域是否为账户可授由服务端按权益另查（TDD-19 §2）。
    ///
    /// # Errors
    /// 名字为空，或没有作用域。
    pub fn validate(&self) -> Result<String, IssueError> {
        let name = normalize_credential_name(&self.name).ok_or(IssueError::EmptyName)?;
        if self.scopes.is_empty() {
            return Err(IssueError::NoScope);
        }
        Ok(name)
    }
}

/// 签发结果：明文 `key` 只此一次。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedAccessKey {
    #[serde(flatten)]
    pub credential: CredentialView,
    pub key: String,
}

/// 明文不进 `Debug`。
impl fmt::Debug for IssuedAccessKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedAccessKey")
            .field("credential", &self.credential)
            .finish_non_exhaustive()
    }
}

/// 凭据名字的规范化：去首尾空白，空即 `None`，超长截断到 [`CREDENTIAL_NAME_MAX_CHARS`]。
/// 访问密钥的名字与浏览器授权的客户端名字同一规则。
#[must_use]
pub fn normalize_credential_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.chars().take(CREDENTIAL_NAME_MAX_CHARS).collect())
}

/// 访问密钥的展示前缀。
#[must_use]
pub fn access_key_display_prefix(plaintext: &str) -> String {
    plaintext.chars().take(ACCESS_KEY_DISPLAY_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn key_row() -> CredentialView {
        CredentialView {
            id: Uuid::nil(),
            name: "CI".into(),
            origin: CredentialOrigin::Key {
                prefix: "lk_a1b2c3".into(),
            },
            scopes: BTreeSet::from([AccessScope::Inference]),
            issued_by: IssuedBy::Account,
            created_at: at("2026-12-01T08:00:00Z"),
            last_used_at: None,
            twin: None,
        }
    }

    #[test]
    fn key_row_wire_shape() {
        assert_eq!(
            serde_json::to_value(key_row()).unwrap(),
            json!({
                "id": "00000000-0000-0000-0000-000000000000",
                "name": "CI",
                "kind": "key",
                "prefix": "lk_a1b2c3",
                "scopes": ["inference"],
                "issued_by": "account",
                "created_at": "2026-12-01T08:00:00Z",
                "last_used_at": null,
            })
        );
    }

    #[test]
    fn oauth_row_with_twin_activity_round_trips() {
        let row = CredentialView {
            name: "ChatGPT".into(),
            origin: CredentialOrigin::Oauth { verified: false },
            scopes: BTreeSet::from([AccessScope::TwinDrafts]),
            twin: Some(TwinActivity {
                last_draft_at: Some(at("2026-12-02T09:30:00Z")),
                receipts_open: true,
            }),
            ..key_row()
        };
        let value = serde_json::to_value(&row).unwrap();
        assert_eq!(value["kind"], "oauth");
        assert_eq!(value["verified"], false);
        assert_eq!(value["twin"]["receipts_open"], true);
        assert_eq!(
            serde_json::from_value::<CredentialView>(value).unwrap(),
            row
        );
    }

    #[test]
    fn issued_key_is_flat_and_hides_plaintext_in_debug() {
        let issued = IssuedAccessKey {
            credential: key_row(),
            key: "lk_a1b2c3secret".into(),
        };
        let value = serde_json::to_value(&issued).unwrap();
        assert_eq!(value["key"], "lk_a1b2c3secret");
        assert_eq!(value["prefix"], "lk_a1b2c3");
        assert!(!format!("{issued:?}").contains("secret"));
        assert_eq!(access_key_display_prefix(&issued.key), "lk_a1b2c3");
    }

    #[test]
    fn issue_request_validation() {
        let ok = IssueAccessKeyRequest {
            name: "  脚本  ".into(),
            scopes: BTreeSet::from([AccessScope::Inference]),
        };
        assert_eq!(ok.validate(), Ok("脚本".into()));
        let blank = IssueAccessKeyRequest {
            name: " ".into(),
            ..ok.clone()
        };
        assert_eq!(blank.validate(), Err(IssueError::EmptyName));
        let none = IssueAccessKeyRequest {
            scopes: BTreeSet::new(),
            ..ok
        };
        assert_eq!(none.validate(), Err(IssueError::NoScope));
        let long = "名".repeat(CREDENTIAL_NAME_MAX_CHARS + 5);
        assert_eq!(
            normalize_credential_name(&long).map(|n| n.chars().count()),
            Some(CREDENTIAL_NAME_MAX_CHARS)
        );
    }

    #[test]
    fn unknown_scope_in_request_is_rejected_by_serde() {
        let err = serde_json::from_value::<IssueAccessKeyRequest>(
            json!({ "name": "x", "scopes": ["vault"] }),
        );
        assert!(err.is_err());
    }
}
