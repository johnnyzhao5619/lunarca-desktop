//! 授权服务器（TDD-19 §3）：资源 URI、令牌前缀与时限、回跳地址的分类与匹配、在应用里批准的深链与
//! 同意内容。
//!
//! 服务端网页不放口令框（ADR-158 ⑤），所以浏览器授权的同意在已登录的桌面应用里做：等待页上的
//! 「在 Lunarca 中批准」打开 [`ApproveLink`]，桌面经账户会话取 [`AuthorizationRequestView`]，
//! 同意或拒绝后用系统默认浏览器打开 [`AuthorizationDecided::complete_url`]。

use std::fmt;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::scope::AccessScope;

/// 一方预登记的 `luna` CLI（公开客户端、回环回跳，已核实）。
pub const CLI_CLIENT_ID: &str = "luna-cli";
/// 一方预登记客户端的展示名。
pub const CLI_CLIENT_NAME: &str = "Lunarca CLI";

/// 访问令牌明文的前缀（不透明，库里只存散列）。
pub const ACCESS_TOKEN_PREFIX: &str = "lat_";
/// 刷新令牌明文的前缀；其后是凭据 ID（32 位小写十六进制）、`.` 与随机串，带着本行 ID 却不是
/// 当前那一枚即判重放。与设备会话的刷新令牌（`lrt_`）分开，两条刷新接口各认各的。
pub const REFRESH_TOKEN_PREFIX: &str = "lor_";

/// 授权请求（等待页、票据）的寿命。
pub const REQUEST_TTL_SECS: i64 = 600;
/// 授权码的寿命。
pub const CODE_TTL_SECS: i64 = 60;
/// 访问令牌的寿命。
pub const ACCESS_TOKEN_TTL_SECS: i64 = 3600;
/// 连续这么多天没换过令牌的授权失效。
pub const INACTIVE_GRANT_DAYS: i64 = 90;
/// 动态注册的客户端这么多天没用、又没有有效授权即清除。
pub const UNUSED_DYNAMIC_CLIENT_DAYS: i64 = 30;
/// 客户端 ID 元数据文档的缓存时长。
pub const CLIENT_METADATA_CACHE_SECS: i64 = 24 * 3600;
/// 客户端 ID 元数据文档的大小上限。
pub const CLIENT_METADATA_MAX_BYTES: usize = 64 * 1024;

/// 浏览器绑定 Cookie：等待页种下，完成页核对（授权码只交给发起请求的那个浏览器）。
pub const BINDER_COOKIE: &str = "__Host-lunarca_oauth";

/// 受保护资源元数据的路径前缀（RFC 9728，其后接资源路径）。
pub const PROTECTED_RESOURCE_METADATA_PATH: &str = "/.well-known/oauth-protected-resource";
/// 授权服务器元数据的路径（RFC 8414，`issuer` 即部署根地址）。
pub const AUTHORIZATION_SERVER_METADATA_PATH: &str = "/.well-known/oauth-authorization-server";

/// 本部署的受保护资源（访问令牌的受众）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Resource {
    /// MCP 入口 `<BASE>/inference/v1/mcp`。
    Mcp,
    /// 推理与会议分身 HTTP `<BASE>/inference/v1`。
    Http,
}

impl Resource {
    pub const ALL: [Self; 2] = [Self::Mcp, Self::Http];

    /// 资源路径（相对部署根地址）。
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Mcp => "/inference/v1/mcp",
            Self::Http => "/inference/v1",
        }
    }

    /// 库里与令牌受众用的词。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mcp => "mcp",
            Self::Http => "http",
        }
    }

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == word)
    }

    /// 资源 URI（RFC 8707 的 `resource` 参数）。
    #[must_use]
    pub fn uri(self, base: &str) -> String {
        format!("{}{}", base.trim_end_matches('/'), self.path())
    }

    /// 受保护资源元数据的地址（`WWW-Authenticate` 的 `resource_metadata`）。
    #[must_use]
    pub fn metadata_url(self, base: &str) -> String {
        format!(
            "{}{PROTECTED_RESOURCE_METADATA_PATH}{}",
            base.trim_end_matches('/'),
            self.path()
        )
    }

    /// 由 `resource` 参数认出本部署的资源；末尾一个 `/` 不计。
    #[must_use]
    pub fn from_uri(base: &str, uri: &str) -> Option<Self> {
        let uri = uri.strip_suffix('/').unwrap_or(uri);
        Self::ALL.into_iter().find(|r| r.uri(base) == uri)
    }
}

/// 客户端类别（动态注册的 `application_type`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplicationType {
    Web,
    Native,
}

impl ApplicationType {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Native => "native",
        }
    }

    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        [Self::Web, Self::Native]
            .into_iter()
            .find(|t| t.as_str() == word)
    }
}

/// 授权后跳回的地方，同意框按它说明「会跳回哪里」。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RedirectTarget {
    /// HTTPS 网站：展示主机名。
    Website { host: String },
    /// 本机回环（`127.0.0.1` / `[::1]` / `localhost`）：这台电脑上的程序。
    ThisComputer,
    /// 原生应用的私有 scheme（RFC 8252 §7.1）。
    App { scheme: String },
}

/// 回跳地址不合法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectError {
    /// 解析不了。
    Malformed,
    /// 带片段。
    Fragment,
    /// 非回环的 `http`。
    InsecureHttp,
    /// 危险或无意义的 scheme（`javascript`、`data`、`file` 等）。
    ForbiddenScheme,
    /// `web` 客户端用了 HTTPS 以外的回跳。
    NotHttpsForWeb,
}

impl fmt::Display for RedirectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "redirect_uri is not a valid absolute URI",
            Self::Fragment => "redirect_uri must not contain a fragment",
            Self::InsecureHttp => "http redirect_uri is only allowed for loopback hosts",
            Self::ForbiddenScheme => "redirect_uri scheme is not allowed",
            Self::NotHttpsForWeb => "web clients must use https redirect_uri",
        })
    }
}

impl std::error::Error for RedirectError {}

const FORBIDDEN_SCHEMES: [&str; 6] = ["javascript", "data", "file", "vbscript", "about", "blob"];

fn is_loopback_host(url: &Url) -> bool {
    matches!(
        url.host(),
        Some(url::Host::Domain("localhost"))
            | Some(url::Host::Ipv4(std::net::Ipv4Addr::LOCALHOST))
            | Some(url::Host::Ipv6(std::net::Ipv6Addr::LOCALHOST))
    )
}

/// 回跳地址分类（不看客户端类别）。
///
/// # Errors
/// 见 [`RedirectError`]。
pub fn classify_redirect_uri(raw: &str) -> Result<RedirectTarget, RedirectError> {
    let url = Url::parse(raw).map_err(|_| RedirectError::Malformed)?;
    if url.fragment().is_some() || raw.contains('#') {
        return Err(RedirectError::Fragment);
    }
    match url.scheme() {
        "https" => url
            .host_str()
            .filter(|h| !h.is_empty())
            .map(|h| RedirectTarget::Website { host: h.to_owned() })
            .ok_or(RedirectError::Malformed),
        "http" if is_loopback_host(&url) => Ok(RedirectTarget::ThisComputer),
        "http" => Err(RedirectError::InsecureHttp),
        scheme if FORBIDDEN_SCHEMES.contains(&scheme) => Err(RedirectError::ForbiddenScheme),
        scheme => Ok(RedirectTarget::App {
            scheme: scheme.to_owned(),
        }),
    }
}

/// 登记的一组回跳地址按客户端类别校验；`declared` 缺省时按回跳推断（全是 HTTPS 记 `web`，
/// 否则记 `native`）。返回落定的类别。
///
/// # Errors
/// 任一地址不合法、列表为空（[`RedirectError::Malformed`]），或 `web` 客户端用了非 HTTPS 回跳。
pub fn settle_application_type(
    declared: Option<ApplicationType>,
    redirect_uris: &[String],
) -> Result<ApplicationType, RedirectError> {
    if redirect_uris.is_empty() {
        return Err(RedirectError::Malformed);
    }
    let targets = redirect_uris
        .iter()
        .map(|u| classify_redirect_uri(u))
        .collect::<Result<Vec<_>, _>>()?;
    let all_https = targets
        .iter()
        .all(|t| matches!(t, RedirectTarget::Website { .. }));
    match declared {
        Some(ApplicationType::Web) if !all_https => Err(RedirectError::NotHttpsForWeb),
        Some(t) => Ok(t),
        None if all_https => Ok(ApplicationType::Web),
        None => Ok(ApplicationType::Native),
    }
}

/// 请求里的回跳地址是否与登记的那一条相符：精确匹配；本机回环不计端口（RFC 8252 §7.3）。
#[must_use]
pub fn redirect_matches(registered: &str, requested: &str) -> bool {
    if registered == requested {
        return true;
    }
    let (Ok(a), Ok(b)) = (Url::parse(registered), Url::parse(requested)) else {
        return false;
    };
    a.scheme() == "http"
        && b.scheme() == "http"
        && is_loopback_host(&a)
        && a.host() == b.host()
        && a.path() == b.path()
        && a.query() == b.query()
        && b.fragment().is_none()
}

/// 「在 Lunarca 中批准」的深链：`lunarca://oauth/approve?server=<部署根地址>&request=<请求 ID>`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApproveLink {
    /// 发起授权的部署根地址（不带末尾 `/`）；桌面核对它就是登录的那台。
    pub server: String,
    pub request: Uuid,
}

impl ApproveLink {
    const HOST: &'static str = "oauth";
    const PATH: &'static str = "/approve";

    /// 解析深链；不是这一种链接或参数不全即 `None`。
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        let url = Url::parse(raw).ok()?;
        if url.scheme() != "lunarca"
            || url.host_str() != Some(Self::HOST)
            || url.path() != Self::PATH
        {
            return None;
        }
        let mut server = None;
        let mut request = None;
        for (k, v) in url.query_pairs() {
            match k.as_ref() {
                "server" => server = Some(v.into_owned()),
                "request" => request = Uuid::parse_str(&v).ok(),
                _ => {}
            }
        }
        let server = server?;
        let parsed = Url::parse(&server).ok()?;
        if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
            return None;
        }
        Some(Self {
            server: server.trim_end_matches('/').to_owned(),
            request: request?,
        })
    }

    /// 深链的写法（服务端等待页用）。
    #[must_use]
    pub fn to_url(&self) -> String {
        let mut url = Url::parse("lunarca://oauth/approve").expect("固定串可解析");
        url.query_pairs_mut()
            .append_pair("server", self.server.trim_end_matches('/'))
            .append_pair("request", &self.request.to_string());
        url.into()
    }
}

/// 一项申请的能力能否授出（账户权益 × 部署宣告）。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScopeOffer {
    pub scope: AccessScope,
    pub grantable: bool,
}

/// `GET /v1/account/oauth/requests/{id}`：同意框的内容。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationRequestView {
    pub id: Uuid,
    pub client_name: String,
    /// 预登记或在部署的可信列表里；否则同意框标「未验证」。
    pub client_verified: bool,
    pub redirect: RedirectTarget,
    /// 按作用域的线上写法排序，非空。
    pub scopes: Vec<ScopeOffer>,
    /// 本账户当前有效凭据数（两种合计）。
    pub connected: u32,
    /// 上限（[`crate::MAX_ACTIVE_CREDENTIALS`]）。
    pub max_connected: u32,
    pub expires_at: DateTime<Utc>,
}

impl AuthorizationRequestView {
    /// 同意按钮可点：有可授出的项且没满额。
    #[must_use]
    pub fn can_approve(&self) -> bool {
        self.connected < self.max_connected && self.scopes.iter().any(|s| s.grantable)
    }
}

/// `POST /v1/account/oauth/requests/{id}` 的请求体。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorizationDecision {
    pub approve: bool,
}

/// `POST /v1/account/oauth/requests/{id}` 的返回：用系统默认浏览器打开 `complete_url`。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizationDecided {
    pub complete_url: String,
}

/// 完成地址带一次性票据，不进 `Debug`。
impl fmt::Debug for AuthorizationDecided {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorizationDecided")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE: &str = "https://api.lunarca.app";

    #[test]
    fn resources_round_trip_from_their_uris() {
        assert_eq!(
            Resource::Mcp.uri(BASE),
            "https://api.lunarca.app/inference/v1/mcp"
        );
        assert_eq!(
            Resource::Http.metadata_url("https://api.lunarca.app/"),
            "https://api.lunarca.app/.well-known/oauth-protected-resource/inference/v1"
        );
        for r in Resource::ALL {
            assert_eq!(Resource::from_uri(BASE, &r.uri(BASE)), Some(r));
            assert_eq!(
                Resource::from_uri(BASE, &format!("{}/", r.uri(BASE))),
                Some(r)
            );
            assert_eq!(Resource::parse(r.as_str()), Some(r));
        }
        assert_eq!(
            Resource::from_uri(BASE, "https://evil.example/inference/v1/mcp"),
            None
        );
        assert_eq!(Resource::from_uri(BASE, "https://api.lunarca.app/v1"), None);
    }

    #[test]
    fn redirect_classification() {
        assert_eq!(
            classify_redirect_uri("https://chatgpt.com/connector_platform_oauth_redirect"),
            Ok(RedirectTarget::Website {
                host: "chatgpt.com".into()
            })
        );
        for loopback in [
            "http://127.0.0.1:33418/callback",
            "http://[::1]/cb",
            "http://localhost:8080/",
        ] {
            assert_eq!(
                classify_redirect_uri(loopback),
                Ok(RedirectTarget::ThisComputer)
            );
        }
        assert_eq!(
            classify_redirect_uri("cursor://anysphere.cursor-retrieval/oauth/callback"),
            Ok(RedirectTarget::App {
                scheme: "cursor".into()
            })
        );
        assert_eq!(
            classify_redirect_uri("http://example.com/cb"),
            Err(RedirectError::InsecureHttp)
        );
        assert_eq!(
            classify_redirect_uri("https://example.com/cb#x"),
            Err(RedirectError::Fragment)
        );
        for bad in [
            "javascript:alert(1)",
            "data:text/html,x",
            "file:///etc/passwd",
        ] {
            assert_eq!(
                classify_redirect_uri(bad),
                Err(RedirectError::ForbiddenScheme)
            );
        }
        assert_eq!(
            classify_redirect_uri("/relative"),
            Err(RedirectError::Malformed)
        );
    }

    #[test]
    fn application_type_is_inferred_or_checked() {
        let web = vec!["https://claude.ai/api/mcp/auth_callback".to_owned()];
        let native = vec!["http://127.0.0.1/callback".to_owned()];
        assert_eq!(
            settle_application_type(None, &web),
            Ok(ApplicationType::Web)
        );
        assert_eq!(
            settle_application_type(None, &native),
            Ok(ApplicationType::Native)
        );
        assert_eq!(
            settle_application_type(Some(ApplicationType::Web), &native),
            Err(RedirectError::NotHttpsForWeb)
        );
        assert_eq!(
            settle_application_type(Some(ApplicationType::Native), &web),
            Ok(ApplicationType::Native)
        );
        assert_eq!(
            settle_application_type(None, &[]),
            Err(RedirectError::Malformed)
        );
    }

    #[test]
    fn redirect_matching_is_exact_except_loopback_port() {
        assert!(redirect_matches(
            "https://a.example/cb",
            "https://a.example/cb"
        ));
        assert!(!redirect_matches(
            "https://a.example/cb",
            "https://a.example/cb/"
        ));
        assert!(!redirect_matches(
            "https://a.example:443/cb",
            "https://a.example:8443/cb"
        ));
        assert!(redirect_matches(
            "http://127.0.0.1/callback",
            "http://127.0.0.1:51234/callback"
        ));
        assert!(!redirect_matches(
            "http://127.0.0.1/callback",
            "http://localhost:51234/callback"
        ));
        assert!(!redirect_matches(
            "http://127.0.0.1/callback",
            "http://127.0.0.1:5/other"
        ));
    }

    #[test]
    fn approve_link_round_trips() {
        let link = ApproveLink {
            server: "https://10.0.0.62:8443".into(),
            request: Uuid::from_u128(7),
        };
        let raw = link.to_url();
        assert!(raw
            .starts_with("lunarca://oauth/approve?server=https%3A%2F%2F10.0.0.62%3A8443&request="));
        assert_eq!(ApproveLink::parse(&raw), Some(link));
        assert_eq!(ApproveLink::parse("lunarca://connect?server=x"), None);
        assert_eq!(
            ApproveLink::parse("lunarca://oauth/approve?server=javascript:x&request=00000000-0000-0000-0000-000000000007"),
            None
        );
        assert_eq!(
            ApproveLink::parse("lunarca://oauth/approve?server=https://a.example"),
            None
        );
    }

    #[test]
    fn request_view_wire_shape_and_approvability() {
        let view = AuthorizationRequestView {
            id: Uuid::nil(),
            client_name: "ChatGPT".into(),
            client_verified: false,
            redirect: RedirectTarget::Website {
                host: "chatgpt.com".into(),
            },
            scopes: vec![ScopeOffer {
                scope: AccessScope::TwinDrafts,
                grantable: true,
            }],
            connected: 3,
            max_connected: 10,
            expires_at: DateTime::parse_from_rfc3339("2026-12-06T10:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
        };
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            json!({
                "id": "00000000-0000-0000-0000-000000000000",
                "client_name": "ChatGPT",
                "client_verified": false,
                "redirect": { "kind": "website", "host": "chatgpt.com" },
                "scopes": [{ "scope": "twin_drafts", "grantable": true }],
                "connected": 3,
                "max_connected": 10,
                "expires_at": "2026-12-06T10:00:00Z",
            })
        );
        assert!(view.can_approve());
        let full = AuthorizationRequestView {
            connected: 10,
            ..view.clone()
        };
        assert!(!full.can_approve());
        let nothing = AuthorizationRequestView {
            scopes: vec![ScopeOffer {
                scope: AccessScope::TwinDrafts,
                grantable: false,
            }],
            ..view
        };
        assert!(!nothing.can_approve());
    }

    #[test]
    fn decision_rejects_unknown_fields_and_decided_hides_ticket() {
        assert!(
            serde_json::from_value::<AuthorizationDecision>(json!({"approve": true, "x": 1}))
                .is_err()
        );
        let decided = AuthorizationDecided {
            complete_url: "https://api.lunarca.app/v1/oauth/authorize/complete?ticket=secret"
                .into(),
        };
        assert!(!format!("{decided:?}").contains("secret"));
    }
}
