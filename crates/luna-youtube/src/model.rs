//! 过 IPC 的形状；[`YouTubeChannel`] 同时就是磁盘上那份缓存。
//!
//! 计数与时刻都是 `f64`：TypeScript 那边只有 number，而大频道的总观看数超出 `u32`。

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum YouTubeVisibility {
    Public,
    Unlisted,
    Private,
}

/// 一条视频。`None` = YouTube 没给（刚发布、看的人太少、关掉了评论），界面写「—」，不当 0。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct YouTubeVideo {
    pub id: String,
    pub url: String,
    pub title: String,
    pub visibility: YouTubeVisibility,
    pub published_ms: f64,
    pub views: Option<f64>,
    pub likes: Option<f64>,
    pub comments: Option<f64>,
    pub avg_view_seconds: Option<f64>,
    pub avg_view_percent: Option<f64>,
}

/// 一个频道最近一次读到的样子。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct YouTubeChannel {
    pub fetched_ms: f64,
    pub id: String,
    pub url: String,
    pub title: String,
    /// `None` = 频道隐藏了订阅数。
    pub subscribers: Option<f64>,
    pub views: f64,
    pub video_count: f64,
    /// 用户给了观看时长的权限；没给就不显示那两列。
    pub watch_time: bool,
    pub videos: Vec<YouTubeVideo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct YouTubeChannelRef {
    pub id: String,
    pub title: String,
}

/// 没读成的原因。
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum YouTubeProblem {
    StrictLocal,
    /// 今天的查询次数用完了，到这个时刻再问。
    Quota {
        resumes_ms: f64,
    },
    /// 授权已失效；令牌与数字都已删掉。
    Revoked,
    /// 缓存到期删掉之后，账号下有几个频道、不知道原来是哪一个。
    Choose {
        channels: Vec<YouTubeChannelRef>,
    },
    /// 途中断开或取消了；没有要说的。
    Cancelled,
    /// 没连上，或 YouTube 回了看不懂的东西。
    Failed,
}

/// 连接走到了哪一步。
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum YouTubeConnect {
    Connected,
    Choose {
        channels: Vec<YouTubeChannelRef>,
    },
    NoChannel,
    /// 拒绝、取消、超时：当没连过，什么都没留。
    Cancelled,
    Failed {
        problem: YouTubeProblem,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum YouTubeDisconnect {
    Done,
    /// 撤销没送到（没网或严格本地）；什么都没删，由用户决定。
    Unreachable,
    /// 本机的没删掉。
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct YouTubeRefresh {
    pub channel: Option<YouTubeChannel>,
    pub problem: Option<YouTubeProblem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct YouTubeStatus {
    pub strict_local: bool,
    pub connected: bool,
    pub channel: Option<YouTubeChannel>,
    /// 数字超过 6 小时（或还没有），打开页面时该刷新一次。
    pub due: bool,
}
