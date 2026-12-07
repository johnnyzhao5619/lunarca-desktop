//! 「连接你的助手」卡片（PRD-22-060 / 025，TDD-18 §6.8）：从账户「已连接的应用」里取带会议分身能力
//! 的那些行，逐个合成从未连接 / 已连接 / 最近没有活动三态与最近一次送稿时间。
//!
//! 判据只看服务端随列表下发的活动列（TDD-18 §5.1）：回执订阅开着即已连接；否则最近一次成功鉴权在
//! [`CONNECTED_WINDOW`] 之内算已连接，更早算最近没有活动；从没鉴权过、也没送过稿是从未连接。

use std::time::Duration;

use chrono::{DateTime, Utc};
use luna_access_schema::{AccessScope, CredentialOrigin, CredentialView};
use luna_cloud::connected_apps::ConnectedAppsDto;
use luna_cloud::hookup::Hookup;
use serde::Serialize;

/// 最近一次活动在这之内算「已连接」（PRD-22-060：最近 5 分钟内有请求）。
pub const CONNECTED_WINDOW: Duration = Duration::from_secs(5 * 60);

/// 卡片可见、没有本场时多久取一次列表。
pub const POLL_VISIBLE: Duration = Duration::from_secs(30);

/// 本场进行中多久取一次（卡片收成一行状态）。
pub const POLL_IN_SESSION: Duration = Duration::from_secs(60);

/// 一个助手的连接状态。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum AssistantStatus {
    /// 从未连接。
    Never,
    /// 已连接。
    Connected,
    /// 最近没有活动。
    Idle,
}

/// 卡片上的一行。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct AssistantRow {
    /// 凭据标识（断开走账户页的同一条命令）。
    pub id: String,
    /// 名字（按纯文本显示）。
    pub name: String,
    /// 接法：访问密钥或浏览器授权。
    pub origin: CredentialOrigin,
    /// 状态。
    pub status: AssistantStatus,
    /// 最近一次送稿收下的时刻。
    pub last_draft_at: Option<DateTime<Utc>>,
}

/// 卡片：已连接的助手与各客户端接法。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
pub struct ConnectCard {
    /// 带会议分身能力的行（顺序同账户页）。
    pub assistants: Vec<AssistantRow>,
    /// MCP 地址与各客户端接法（不带密钥）。
    pub hookup: Hookup,
}

/// 一行凭据此刻的状态。
#[must_use]
pub fn status_of(view: &CredentialView, now: DateTime<Utc>) -> AssistantStatus {
    let receipts_open = view.twin.as_ref().is_some_and(|t| t.receipts_open);
    if receipts_open {
        return AssistantStatus::Connected;
    }
    let last_draft = view.twin.as_ref().and_then(|t| t.last_draft_at);
    match view.last_used_at.max(last_draft) {
        None => AssistantStatus::Never,
        Some(at) => {
            let window = chrono::Duration::from_std(CONNECTED_WINDOW).unwrap_or_default();
            if now - at <= window {
                AssistantStatus::Connected
            } else {
                AssistantStatus::Idle
            }
        }
    }
}

/// 由「已连接的应用」合成卡片。
#[must_use]
pub fn card(apps: &ConnectedAppsDto, now: DateTime<Utc>) -> ConnectCard {
    ConnectCard {
        assistants: apps
            .with_scope(AccessScope::TwinDrafts)
            .map(|view| AssistantRow {
                id: view.id.to_string(),
                name: view.name.clone(),
                origin: view.origin.clone(),
                status: status_of(view, now),
                last_draft_at: view.twin.as_ref().and_then(|t| t.last_draft_at),
            })
            .collect(),
        hookup: apps.hookup.clone(),
    }
}

/// 此刻该多久取一次列表（`None` = 不取）。
#[must_use]
pub fn poll_period(in_session: bool, visible: bool) -> Option<Duration> {
    if in_session {
        Some(POLL_IN_SESSION)
    } else if visible {
        Some(POLL_VISIBLE)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use luna_access_schema::CredentialList;

    const NOW: &str = "2026-12-04T10:00:00Z";

    fn at(rfc3339: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(rfc3339)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn apps(rows: serde_json::Value) -> ConnectedAppsDto {
        let list: CredentialList =
            serde_json::from_value(serde_json::json!({ "credentials": rows })).unwrap();
        ConnectedAppsDto::compose(list, Vec::new(), Hookup::generate("https://api.test", None))
    }

    fn row(
        i: u8,
        scopes: &[&str],
        last_used_at: Option<&str>,
        twin: Option<serde_json::Value>,
    ) -> serde_json::Value {
        let mut row = serde_json::json!({
            "id": format!("00000000-0000-4000-8000-00000000000{i}"),
            "name": format!("assistant {i}"),
            "kind": "oauth",
            "verified": true,
            "scopes": scopes,
            "issued_by": "account",
            "created_at": "2026-12-01T00:00:00Z",
            "last_used_at": last_used_at,
        });
        if let Some(twin) = twin {
            row["twin"] = twin;
        }
        row
    }

    #[test]
    fn each_assistant_gets_never_connected_or_idle_from_its_activity() {
        let card = card(
            &apps(serde_json::json!([
                row(
                    1,
                    &["twin_drafts"],
                    None,
                    Some(serde_json::json!({ "last_draft_at": null, "receipts_open": false }))
                ),
                row(
                    2,
                    &["twin_drafts"],
                    Some("2026-12-04T09:57:00Z"),
                    Some(serde_json::json!({ "last_draft_at": null, "receipts_open": false }))
                ),
                row(
                    3,
                    &["twin_drafts"],
                    Some("2026-12-04T08:00:00Z"),
                    Some(
                        serde_json::json!({ "last_draft_at": "2026-12-04T08:00:00Z", "receipts_open": false })
                    )
                ),
                row(
                    4,
                    &["twin_drafts"],
                    Some("2026-12-03T08:00:00Z"),
                    Some(serde_json::json!({ "last_draft_at": null, "receipts_open": true }))
                ),
                row(5, &["inference"], Some("2026-12-04T09:59:00Z"), None),
            ])),
            at(NOW),
        );
        let statuses: Vec<_> = card
            .assistants
            .iter()
            .map(|a| (a.name.as_str(), a.status))
            .collect();
        assert_eq!(
            statuses,
            [
                ("assistant 1", AssistantStatus::Never),
                ("assistant 2", AssistantStatus::Connected),
                ("assistant 3", AssistantStatus::Idle),
                ("assistant 4", AssistantStatus::Connected),
            ],
            "只列带会议分身能力的行；开着回执订阅即已连接"
        );
        assert_eq!(
            card.assistants[2].last_draft_at,
            Some(at("2026-12-04T08:00:00Z"))
        );
        assert_eq!(card.hookup.mcp_url, "https://api.test/inference/v1/mcp");
    }

    #[test]
    fn the_connected_window_edge_is_inclusive() {
        let edge = at(NOW) - chrono::Duration::from_std(CONNECTED_WINDOW).unwrap();
        let rows = apps(serde_json::json!([row(
            1,
            &["twin_drafts"],
            Some(&edge.to_rfc3339()),
            None
        )]));
        let view = rows.credentials.first().unwrap();
        assert_eq!(status_of(view, at(NOW)), AssistantStatus::Connected);
        assert_eq!(
            status_of(view, at(NOW) + chrono::Duration::seconds(1)),
            AssistantStatus::Idle
        );
    }

    #[test]
    fn polling_is_every_minute_in_session_every_30_seconds_when_visible_else_off() {
        assert_eq!(poll_period(true, false), Some(POLL_IN_SESSION));
        assert_eq!(poll_period(true, true), Some(POLL_IN_SESSION));
        assert_eq!(poll_period(false, true), Some(POLL_VISIBLE));
        assert_eq!(poll_period(false, false), None);
    }
}
