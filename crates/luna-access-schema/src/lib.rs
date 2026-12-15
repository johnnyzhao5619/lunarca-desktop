//! 外部接入的公共契约（ADR-181，TDD-19）。
//!
//! 第三方智能体、应用、脚本与 `luna` CLI 经接入凭据使用 Lunarca 云的能力；能力按作用域
//! （[`AccessScope`]）划分，管理端点、授权服务器与 MCP 入口共用这一套作用域。本 crate 是接入层在
//! 线上的唯一形状：
//!
//! - [`scope`]：作用域闭集与 OAuth `scope` 参数的写法（TDD-19 §2、§3）。
//! - [`credential`]：「已连接的应用」的列表、签发访问密钥的请求与返回、上限与错误码（TDD-19 §2、§5）。
//! - [`mcp`]：MCP 入口的协议常量与工具登记（TDD-19 §4）；给助手的使用说明只在这里写一份，
//!   技能与官网片段由它导出（TDD-19 §7）。
//! - [`oauth`]：授权服务器的资源、令牌前缀与时限、回跳地址规则、在应用里批准的深链与同意内容（TDD-19 §3）。
//! - `twin`（功能 `voice-clone`，ADR-182）：会议分身的三个 MCP 工具、入参与结果、外部读取的回执（TDD-18 §5.3、§5.5、§5.7）。
//!
//! **零 IO**：只有类型、常量与纯函数。客户端（`luna-cloud`）与服务端（按路径引用）用同一份。

pub mod credential;
pub mod mcp;
pub mod oauth;
pub mod scope;
#[cfg(feature = "voice-clone")]
pub mod twin;

pub use credential::{
    CredentialList, CredentialOrigin, CredentialView, IssueAccessKeyRequest, IssueError,
    IssuedAccessKey, IssuedBy, TwinActivity, ACCESS_KEY_DISPLAY_CHARS, ACCESS_KEY_PREFIX,
    CREDENTIAL_NAME_MAX_CHARS, MAX_ACTIVE_CREDENTIALS,
};
pub use mcp::{ToolAnnotations, ToolDefinition};
pub use scope::{AccessScope, ScopeError};

/// 接入层的稳定错误码（TDD-19 §2、§3）。功能自己的错误码在各自模块里。
pub mod codes {
    /// 每账户有效凭据已达上限（[`crate::MAX_ACTIVE_CREDENTIALS`]），HTTP 409。
    pub const CREDENTIALS_FULL: &str = "credentials_full";
    /// 凭据缺少端点所需的作用域，HTTP 403；`WWW-Authenticate` 同时带 `error="insufficient_scope"`。
    pub const INSUFFICIENT_SCOPE: &str = "insufficient_scope";
    /// 签发请求不合法（名字为空或过长、作用域为空或不认识），HTTP 400。
    pub const INVALID_INPUT: &str = "invalid_input";
    /// 在应用里批准：申请的作用域一项都授不出（账户权益 × 部署宣告），HTTP 403。
    pub const SCOPE_UNAVAILABLE: &str = "scope_unavailable";
    /// 授权请求不存在、已过期或不属于本部署，HTTP 404。
    pub const AUTHORIZATION_NOT_FOUND: &str = "authorization_not_found";
    /// 授权请求已经同意或拒绝过，HTTP 409。
    pub const AUTHORIZATION_DECIDED: &str = "authorization_decided";
}
