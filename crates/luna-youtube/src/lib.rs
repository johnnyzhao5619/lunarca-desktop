//! 创作者自己的 YouTube 频道（ADR-196、PRD-19 §3.8）：连接、看数据、断开，全程只读。
//!
//! 客户端直连 Google，不经 Lunarca 服务端。安全与期限的规矩在 TDD-12 §2.3：
//! - [`oauth`]：系统浏览器授权（PKCE + `127.0.0.1` 一次性监听）、换令牌、撤销；
//! - [`api`]：频道 → 上传列表 → 视频 → 观看时长，只读，不调搜索；
//! - [`connection`]：连接的一生——世代、限时缓存、额度用尽后的静默、断开。
//!
//! 日志里只有步骤名、HTTP 状态与错误种类，没有令牌、频道编号与标题。

mod api;
mod connection;
mod model;
mod oauth;

pub use connection::{Host, YouTube};
pub use model::{
    YouTubeChannel, YouTubeChannelRef, YouTubeConnect, YouTubeDisconnect, YouTubeProblem,
    YouTubeRefresh, YouTubeStatus, YouTubeVideo, YouTubeVisibility,
};
pub use oauth::{ClientIdentity, Endpoints};
