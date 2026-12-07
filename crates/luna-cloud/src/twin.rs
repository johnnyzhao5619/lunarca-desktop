//! 会议分身的草稿中转——设备一侧（协议 v23，TDD-18 §5.2–5.5）。
//!
//! - 开场 / 接管 `POST /inference/v1/twin/sessions`：201 回租约；409 `twin_session_active` 带旧场标识
//!   与持租设备（[`TwinOpening::Active`]），用户确认后携旧场标识接管。
//! - 续租（带本机此刻的出声方式）、退场（确认本地已静音排空）、取水位：都携代次，旧代次回 409
//!   `twin_session_mismatch`，已被请求接管回 409 `twin_session_revoked`。
//! - 订阅 `GET /inference/v1/twin/events`（SSE）：先快照，再按 `seq` 单调的增量，心跳带租约剩余。
//! - 回执 `POST /inference/v1/twin/receipts`：按（场次、代次、句子编号或稿 ID、类型）幂等；播放回执
//!   带 `origin`（经中转的稿或本机自己输入），跳过不带。
//!
//! 出声方式与回执来源取共享契约 [`luna_access_schema::twin`]。草稿正文、来源、送稿方与最终文字都
//! 不进日志；错误只带状态码与稳定码。

pub use luna_access_schema::twin::{ReceiptOrigin, TwinMode};
use serde::{Deserialize, Serialize};

use crate::client::CloudClient;
use crate::error::CloudError;
use crate::sse::{SseBuffer, SseFrame};

const SESSIONS_PATH: &str = "/inference/v1/twin/sessions";
const EVENTS_PATH: &str = "/inference/v1/twin/events";
const RECEIPTS_PATH: &str = "/inference/v1/twin/receipts";

/// 稳定错误码（TDD-18 §5）。
pub mod codes {
    pub const UNAVAILABLE: &str = "twin_unavailable";
    pub const SESSION_ACTIVE: &str = "twin_session_active";
    pub const SESSION_MISMATCH: &str = "twin_session_mismatch";
    pub const SESSION_REVOKED: &str = "twin_session_revoked";
    pub const VOICE_UNAVAILABLE: &str = "voice_unavailable";
}

/// 获授的本场播放租约。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TwinGrantDto {
    pub session_id: String,
    pub started_at: String,
    pub owner_device_id: String,
    pub epoch: u64,
    pub lease_ms: u64,
}

/// 开场的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TwinOpening {
    Granted(TwinGrantDto),
    /// 账户已有本场：确认后携 `session_id` 接管。
    Active {
        session_id: String,
        owner_device_id: String,
    },
}

/// 草稿的一条来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct DraftSourceDto {
    pub label: String,
    /// `YYYY-MM-DD`。
    pub date: String,
}

/// 中转发来的一条草稿。`remaining_ttl_ms` 是服务端发出那一刻的剩余存活，客户端据收到时刻换算成本机
/// 单调时钟期限，不比较墙钟。`sender` 是服务端附上的送稿凭据名字（写稿方不能自填）。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TwinDraftDto {
    pub seq: u64,
    pub draft_id: String,
    pub turn_id: String,
    pub sender: String,
    pub text: String,
    #[serde(default)]
    pub sources: Vec<DraftSourceDto>,
    pub remaining_ttl_ms: u64,
}

/// 订阅时先收到的快照。
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TwinSnapshotDto {
    pub session_id: String,
    pub epoch: u64,
    pub watermark: u64,
    pub lease_remaining_ms: u64,
    pub drafts: Vec<TwinDraftDto>,
}

/// 本场结束的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwinEndReasonDto {
    Ended,
    TakenOver,
    LeaseExpired,
    RelayStopped,
    Revoked,
    /// 本客户端不认识的原因（服务端新增）：一律按结束处理。
    #[serde(other)]
    Other,
}

/// 订阅流上的一个事件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TwinEventDto {
    Snapshot(TwinSnapshotDto),
    Draft(TwinDraftDto),
    Heartbeat {
        lease_remaining_ms: u64,
    },
    /// 另一台设备请求接管：立即静音、清队、退出自动，再退场确认排空。
    Revoked,
    /// 本场结束（流随即关闭）。
    Ended(TwinEndReasonDto),
    /// 落后过多：重连取快照。
    Resync,
}

/// 订阅流上的 SSE 事件名（`event:` 行）。
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TwinEventName {
    Snapshot,
    Draft,
    Heartbeat,
    SessionRevoked,
    SessionEnded,
    Resync,
}

fn decode(frame: &SseFrame) -> Option<TwinEventDto> {
    #[derive(Deserialize)]
    struct Heartbeat {
        lease_remaining_ms: u64,
    }
    #[derive(Deserialize)]
    struct Ended {
        reason: TwinEndReasonDto,
    }
    // 不认识的事件名（服务端新增）一律忽略。
    let name = TwinEventName::deserialize(serde::de::value::StrDeserializer::<
        serde::de::value::Error,
    >::new(&frame.event))
    .ok()?;
    match name {
        TwinEventName::Snapshot => serde_json::from_str(&frame.data)
            .ok()
            .map(TwinEventDto::Snapshot),
        TwinEventName::Draft => serde_json::from_str(&frame.data)
            .ok()
            .map(TwinEventDto::Draft),
        TwinEventName::Heartbeat => serde_json::from_str::<Heartbeat>(&frame.data)
            .ok()
            .map(|h| TwinEventDto::Heartbeat {
                lease_remaining_ms: h.lease_remaining_ms,
            }),
        TwinEventName::SessionRevoked => Some(TwinEventDto::Revoked),
        TwinEventName::SessionEnded => Some(TwinEventDto::Ended(
            serde_json::from_str::<Ended>(&frame.data)
                .map_or(TwinEndReasonDto::Other, |e| e.reason),
        )),
        TwinEventName::Resync => Some(TwinEventDto::Resync),
    }
}

/// 设备上报的回执种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptTypeDto {
    SpeechStarted,
    SpeechFinished,
    SpeechCancelled,
    DraftSkipped,
}

/// 取消的稳定原因（TDD-18 §5.5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelReasonDto {
    User,
    Locked,
    DeviceLost,
    Network,
    Late,
    TtsPreempted,
    Error,
}

/// 跳过的稳定原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReasonDto {
    Expired,
    Unplayable,
}

/// 一条回执（`POST /inference/v1/twin/receipts` 的体）。
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct TwinReceiptDto {
    pub session_id: String,
    pub epoch: u64,
    #[serde(rename = "type")]
    pub kind: ReceiptTypeDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utterance_no: Option<u64>,
    pub draft_id: String,
    /// 播放回执必带，跳过不带。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<ReceiptOrigin>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel_reason: Option<CancelReasonDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<SkipReasonDto>,
    /// RFC 3339，毫秒精度（设备实际播放边界映射到的 UTC）。
    pub at: String,
}

/// 最终文字不进 `Debug`。
impl std::fmt::Debug for TwinReceiptDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TwinReceiptDto")
            .field("session_id", &self.session_id)
            .field("epoch", &self.epoch)
            .field("kind", &self.kind)
            .field("utterance_no", &self.utterance_no)
            .field("origin", &self.origin)
            .field("text_chars", &self.text.as_ref().map(|t| t.chars().count()))
            .finish_non_exhaustive()
    }
}

/// 打开着的本场订阅。
pub struct TwinEventStream {
    response: reqwest::Response,
    buffer: SseBuffer,
    pending: std::collections::VecDeque<TwinEventDto>,
    api_base: String,
}

impl TwinEventStream {
    /// 下一个事件；流正常结束 = `None`。`idle` 是两段字节之间最多等多久（服务端心跳不超过 15 秒）。
    ///
    /// # Errors
    /// 连接断开；`idle` 内一个字节都没收到 = 网络超时。
    pub async fn next_event(
        &mut self,
        idle: std::time::Duration,
    ) -> Result<Option<TwinEventDto>, CloudError> {
        loop {
            if let Some(event) = self.pending.pop_front() {
                return Ok(Some(event));
            }
            let chunk = tokio::time::timeout(idle, self.response.chunk())
                .await
                .map_err(|_| CloudError::Network {
                    host: crate::config::server_bucket(&self.api_base),
                    detail: "twin stream idle".into(),
                    kind: crate::error::NetworkFailureKind::Timeout,
                })?
                .map_err(|err| CloudError::network(&err, &self.api_base))?;
            let Some(chunk) = chunk else {
                return Ok(None);
            };
            self.pending
                .extend(self.buffer.push(&chunk).iter().filter_map(decode));
        }
    }
}

impl CloudClient {
    /// 开场；`takeover` 是用户确认接管时带上的旧场标识。
    ///
    /// # Errors
    /// 503 `twin_unavailable`；409 `twin_session_mismatch`（接管标识不是当前场）/ `voice_unavailable`；
    /// 403 `capability_not_allowed` / `account_frozen` / `key_scope`。
    pub async fn twin_open(
        &self,
        voice_id: &str,
        takeover: Option<&str>,
    ) -> Result<TwinOpening, CloudError> {
        #[derive(Deserialize)]
        struct Conflict {
            error: String,
            session_id: Option<String>,
            owner_device_id: Option<String>,
        }

        let body = serde_json::json!({ "voice_id": voice_id, "takeover_session_id": takeover });
        let response = self
            .authed_passing(
                reqwest::Method::POST,
                SESSIONS_PATH,
                |r| r.json(&body),
                |status| status == reqwest::StatusCode::CONFLICT,
            )
            .await?;
        let api_base = &self.config().api_base;
        if response.status() == reqwest::StatusCode::CONFLICT {
            let conflict: Conflict = response
                .json()
                .await
                .map_err(|err| CloudError::body(&err, api_base))?;
            return match (conflict.session_id, conflict.owner_device_id) {
                (Some(session_id), Some(owner_device_id))
                    if conflict.error == codes::SESSION_ACTIVE =>
                {
                    Ok(TwinOpening::Active {
                        session_id,
                        owner_device_id,
                    })
                }
                _ => Err(CloudError::Server {
                    status: 409,
                    error_code: conflict.error,
                }),
            };
        }
        response
            .json()
            .await
            .map(TwinOpening::Granted)
            .map_err(|err| CloudError::body(&err, api_base))
    }

    /// 续租，回新的租约时长（毫秒）。`mode` 是本机此刻的出声方式（外部助手的 `twin_status` 据此报；
    /// 退回半自动也由续租带回）。
    ///
    /// # Errors
    /// 409 `twin_session_mismatch`（含租约已过期）/ `twin_session_revoked`；503 `twin_unavailable`。
    pub async fn twin_renew(
        &self,
        session_id: &str,
        epoch: u64,
        mode: TwinMode,
    ) -> Result<u64, CloudError> {
        #[derive(Deserialize)]
        struct Renewed {
            lease_ms: u64,
        }
        let body = serde_json::json!({ "epoch": epoch, "mode": mode });
        let response = self
            .authed_with(
                reqwest::Method::POST,
                &format!("{SESSIONS_PATH}/{session_id}/renew"),
                |r| r.json(&body),
            )
            .await?;
        response
            .json::<Renewed>()
            .await
            .map(|r| r.lease_ms)
            .map_err(|err| CloudError::body(&err, &self.config().api_base))
    }

    /// 退场：确认本机已静音排空（被撤销的场也以此确认）。
    ///
    /// # Errors
    /// 409 `twin_session_mismatch`。
    pub async fn twin_end(&self, session_id: &str, epoch: u64) -> Result<(), CloudError> {
        self.authed_with(
            reqwest::Method::DELETE,
            &format!("{SESSIONS_PATH}/{session_id}?epoch={epoch}"),
            |r| r,
        )
        .await
        .map(|_| ())
    }

    /// 切自动时取水位（已接收的最大草稿序号）。
    ///
    /// # Errors
    /// 409 `twin_session_mismatch` / `twin_session_revoked`；503 `twin_unavailable`。
    pub async fn twin_watermark(&self, session_id: &str, epoch: u64) -> Result<u64, CloudError> {
        #[derive(Deserialize)]
        struct Watermark {
            watermark: u64,
        }
        let body = serde_json::json!({ "epoch": epoch });
        let response = self
            .authed_with(
                reqwest::Method::POST,
                &format!("{SESSIONS_PATH}/{session_id}/watermark"),
                |r| r.json(&body),
            )
            .await?;
        response
            .json::<Watermark>()
            .await
            .map(|w| w.watermark)
            .map_err(|err| CloudError::body(&err, &self.config().api_base))
    }

    /// 订阅本场（SSE）。
    ///
    /// # Errors
    /// 409 `twin_session_mismatch` / `twin_session_revoked`；503 `twin_unavailable`。
    pub async fn twin_events(
        &self,
        session_id: &str,
        epoch: u64,
    ) -> Result<TwinEventStream, CloudError> {
        let response = self
            .authed_with(
                reqwest::Method::GET,
                &format!("{EVENTS_PATH}?session_id={session_id}&epoch={epoch}"),
                |r| r.header(reqwest::header::ACCEPT, "text/event-stream"),
            )
            .await?;
        Ok(TwinEventStream {
            response,
            buffer: SseBuffer::default(),
            pending: std::collections::VecDeque::new(),
            api_base: self.config().api_base.clone(),
        })
    }

    /// 上报一条播放回执（幂等），回游标。
    ///
    /// # Errors
    /// 409 `twin_session_mismatch`（不是本设备当前场的当前代次）；400 形状不对。
    pub async fn twin_receipt(&self, receipt: &TwinReceiptDto) -> Result<u64, CloudError> {
        #[derive(Deserialize)]
        struct Accepted {
            cursor: u64,
        }
        let response = self
            .authed_with(reqwest::Method::POST, RECEIPTS_PATH, |r| r.json(receipt))
            .await?;
        response
            .json::<Accepted>()
            .await
            .map(|a| a.cursor)
            .map_err(|err| CloudError::body(&err, &self.config().api_base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(event: &str, data: &str) -> SseFrame {
        SseFrame {
            event: event.into(),
            data: data.into(),
            id: None,
        }
    }

    #[test]
    fn device_events_decode_the_server_shapes() {
        let snapshot = decode(&frame(
            "snapshot",
            r#"{"session_id":"s1","epoch":2,"watermark":1,"lease_remaining_ms":14000,
                "drafts":[{"seq":1,"draft_id":"d1","turn_id":"t1","sender":"Claude","text":"下周三上线",
                "sources":[{"label":"周报","date":"2026-12-03"}],"remaining_ttl_ms":59000}]}"#,
        ));
        let Some(TwinEventDto::Snapshot(snapshot)) = snapshot else {
            panic!("{snapshot:?}");
        };
        assert_eq!((snapshot.epoch, snapshot.watermark), (2, 1));
        assert_eq!(snapshot.drafts[0].sources[0].date, "2026-12-03");
        assert_eq!(snapshot.drafts[0].sender, "Claude");
        assert!(
            decode(&frame(
                "draft",
                r#"{"seq":2,"draft_id":"d2","turn_id":"t2","text":"x","remaining_ttl_ms":1}"#
            ))
            .is_none(),
            "没有送稿方的稿不认（v23 起必带）"
        );
        assert_eq!(
            decode(&frame(
                "heartbeat",
                r#"{"session_id":"s1","epoch":2,"lease_remaining_ms":9000}"#
            )),
            Some(TwinEventDto::Heartbeat {
                lease_remaining_ms: 9000
            })
        );
        assert_eq!(
            decode(&frame("session_revoked", "{}")),
            Some(TwinEventDto::Revoked)
        );
        assert_eq!(
            decode(&frame("session_ended", r#"{"reason":"taken_over"}"#)),
            Some(TwinEventDto::Ended(TwinEndReasonDto::TakenOver))
        );
        assert_eq!(
            decode(&frame("session_ended", r#"{"reason":"from_the_future"}"#)),
            Some(TwinEventDto::Ended(TwinEndReasonDto::Other)),
            "不认识的结束原因照样结束"
        );
        assert_eq!(decode(&frame("unknown", "{}")), None);
    }

    #[test]
    fn receipts_serialize_only_the_fields_their_type_carries() {
        let receipt = TwinReceiptDto {
            session_id: "s1".into(),
            epoch: 2,
            kind: ReceiptTypeDto::DraftSkipped,
            utterance_no: None,
            draft_id: "d1".into(),
            origin: None,
            text: None,
            cancel_reason: None,
            skip_reason: Some(SkipReasonDto::Expired),
            at: "2026-12-03T08:00:00.123Z".into(),
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            serde_json::json!({
                "session_id": "s1", "epoch": 2, "type": "draft_skipped", "draft_id": "d1",
                "skip_reason": "expired", "at": "2026-12-03T08:00:00.123Z",
            })
        );
        let spoken = TwinReceiptDto {
            kind: ReceiptTypeDto::SpeechStarted,
            utterance_no: Some(1),
            origin: Some(ReceiptOrigin::Local),
            text: Some("秘密正文".into()),
            skip_reason: None,
            ..receipt
        };
        assert_eq!(serde_json::to_value(&spoken).unwrap()["origin"], "local");
        assert!(!format!("{spoken:?}").contains("秘密"));
    }
}
