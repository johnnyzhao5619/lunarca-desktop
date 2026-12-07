//! 作用域闭集（TDD-19 §2）。
//!
//! 一个作用域对应一项对外能力。签发时每个作用域都要账户当前有对应权益；端点各自声明所需作用域，
//! 缺少即 403 [`crate::codes::INSUFFICIENT_SCOPE`]。新增作用域要同时登记新的 Lunarca 协议版本
//! （TDD-14 §3.4）。

use std::collections::BTreeSet;
use std::fmt;

use serde::{Deserialize, Serialize};

/// 一项对外能力。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessScope {
    /// 推理：`/inference/v1/*` 中的推理端点与 `/openai/v1/*`，按账户额度计量。
    Inference,
    /// 会议分身：送稿、本场状态与回执，含对应 MCP 工具（TDD-18 §5）。
    TwinDrafts,
}

impl AccessScope {
    /// 全部作用域，按线上写法的字典序。
    pub const ALL: [Self; 2] = [Self::Inference, Self::TwinDrafts];

    /// 线上写法（JSON 与 OAuth `scope` 参数里同一个词）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Inference => "inference",
            Self::TwinDrafts => "twin_drafts",
        }
    }

    /// 由线上写法解析；不认识的词为 `None`。
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == word)
    }
}

impl fmt::Display for AccessScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// 作用域参数不合法。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScopeError {
    /// 出现不认识的作用域（OAuth 回 `invalid_scope`，签发回 [`crate::codes::INVALID_INPUT`]）。
    Unknown(String),
}

impl fmt::Display for ScopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(word) => write!(f, "unknown scope `{word}`"),
        }
    }
}

impl std::error::Error for ScopeError {}

/// 解析 OAuth `scope` 参数（RFC 6749 §3.3：以空格分隔，顺序无关，重复无害）。
/// 空串得空集，由调用方决定空集的含义（授权时取本部署可授的全部）。
///
/// # Errors
/// 任一词不在闭集内。
pub fn parse_scope_param(param: &str) -> Result<BTreeSet<AccessScope>, ScopeError> {
    param
        .split(' ')
        .filter(|w| !w.is_empty())
        .map(|w| AccessScope::parse(w).ok_or_else(|| ScopeError::Unknown(w.to_owned())))
        .collect()
}

/// OAuth `scope` 参数的写法：按字典序、单个空格分隔。
#[must_use]
pub fn format_scope_param(scopes: &BTreeSet<AccessScope>) -> String {
    scopes
        .iter()
        .map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_words_are_the_serde_names_and_sorted() {
        for scope in AccessScope::ALL {
            let json = serde_json::to_string(&scope).unwrap();
            assert_eq!(json, format!("\"{}\"", scope.as_str()));
            assert_eq!(AccessScope::parse(scope.as_str()), Some(scope));
        }
        let words: Vec<_> = AccessScope::ALL.iter().map(|s| s.as_str()).collect();
        let mut sorted = words.clone();
        sorted.sort_unstable();
        assert_eq!(words, sorted, "ALL 按线上写法的字典序排列");
    }

    #[test]
    fn scope_param_round_trips_and_rejects_unknown() {
        let set = parse_scope_param("twin_drafts  inference twin_drafts").unwrap();
        assert_eq!(format_scope_param(&set), "inference twin_drafts");
        assert!(parse_scope_param("").unwrap().is_empty());
        assert_eq!(
            parse_scope_param("inference vault"),
            Err(ScopeError::Unknown("vault".into()))
        );
    }
}
