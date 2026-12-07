//! 会议分身在接入层上的形状（TDD-18 §5.3、§5.5、§5.7，PRD-22-061）。
//!
//! 作用域 [`AccessScope::TwinDrafts`]。外部助手经 MCP 的三个工具或对应 HTTP 端点送稿、看本场、
//! 读回执；两条路的校验与错误码相同（[`codes`]）。

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use uuid::Uuid;

use crate::mcp::{FeatureTools, ToolAnnotations, ToolDefinition};
use crate::scope::AccessScope;

/// 一条稿的正文上限（Unicode 标量）。
pub const DRAFT_TEXT_MAX_CHARS: usize = 600;
/// 一条稿的来源条数上限。
pub const DRAFT_SOURCES_MAX: usize = 10;
/// `send_line` 不带 `ttl_seconds` 时的存活秒数。
pub const DRAFT_TTL_DEFAULT_SECS: u32 = 60;
/// `ttl_seconds` 的下限。
pub const DRAFT_TTL_MIN_SECS: u32 = 10;
/// `ttl_seconds` 的上限；HTTP 入口的 `expires_at` 不得晚于收到时刻加这么久。
pub const DRAFT_TTL_MAX_SECS: u32 = 600;
/// `recent_receipts` 一次至多返回的条数。
pub const RECEIPTS_PAGE_MAX: usize = 50;

/// 会议分身的稳定错误码（TDD-18 §5.3）。MCP 入口把这些作业务拒绝返回
/// （[`crate::mcp::tool_result_refused`]），码相同。
pub mod codes {
    /// 账户没有进行中的本场，或 `session_id` 不是当前场次（409）。
    pub const SESSION_MISMATCH: &str = "twin_session_mismatch";
    /// 本场内 `draft_id` 已出现过（409）。
    pub const DRAFT_DUPLICATE: &str = "draft_duplicate";
    /// 已过期（422）。
    pub const DRAFT_EXPIRED: &str = "draft_expired";
    /// 存活超过 [`super::DRAFT_TTL_MAX_SECS`]（422）。
    pub const DRAFT_TTL_TOO_LONG: &str = "draft_ttl_too_long";
    /// 正文为空或超长、来源过多或缺日期、存活过短（422）。
    pub const DRAFT_INVALID: &str = "draft_invalid";
    /// 账户不允许 `speak`（403）。
    pub const CAPABILITY_NOT_ALLOWED: &str = "capability_not_allowed";
}

/// 给助手的使用说明（英文；技能与官网片段由它导出，TDD-19 §7）。
pub const INSTRUCTIONS: &str = "\
Lunarca meeting twin: you draft lines that the user's own voice can speak in a live meeting.
1. Call twin_status first and send only while a session is active.
2. Keep each line to one or two sentences and send them one at a time with send_line.
3. Sending is not speaking: the user chooses what to say, except in auto mode, where lines are spoken in the order they arrive.
4. Use recent_receipts to learn what was actually said, and exclude those final texts from the meeting transcript you work from so you never answer the user's own words. When gap is true, stop relying on older time windows until you catch up.";

/// 会议分身在 MCP 入口的登记。
pub(crate) const FEATURE: FeatureTools = FeatureTools {
    scope: AccessScope::TwinDrafts,
    instructions: INSTRUCTIONS,
    tools: &[
        ToolDefinition {
            name: "recent_receipts",
            title: "Recent receipts",
            description: "Read what the meeting twin actually spoke, cancelled or skipped in the current session, oldest first, after the given cursor. Returns at most 50 receipts; pass the returned cursor on the next call.",
            scope: AccessScope::TwinDrafts,
            annotations: ToolAnnotations::READ_ONLY,
            input_schema: recent_receipts_input_schema,
            output_schema: recent_receipts_output_schema,
        },
        ToolDefinition {
            name: "send_line",
            title: "Send a line",
            description: "Send one line (one or two sentences) to the user's meeting twin. The user sees it and decides whether to speak it, unless the session is in auto mode. Returns the draft id and when the line expires.",
            scope: AccessScope::TwinDrafts,
            annotations: ToolAnnotations::ADDITIVE,
            input_schema: send_line_input_schema,
            output_schema: send_line_output_schema,
        },
        ToolDefinition {
            name: "twin_status",
            title: "Meeting twin status",
            description: "Report whether a meeting twin session is active, its mode (semi_auto or auto), and whether the user's desktop is connected.",
            scope: AccessScope::TwinDrafts,
            annotations: ToolAnnotations::READ_ONLY,
            input_schema: empty_input_schema,
            output_schema: twin_status_output_schema,
        },
    ],
};

/// 凭据行上会议分身的活动列（「已连接的应用」与连接卡片，TDD-18 §5.1）。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwinActivity {
    /// 最近一次送稿收下的时刻。
    pub last_draft_at: Option<DateTime<Utc>>,
    /// 此刻是否开着回执订阅（SSE）。
    pub receipts_open: bool,
}

/// 本场的出声方式。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwinMode {
    /// 用户点了才说（默认）。
    SemiAuto,
    /// 按到达顺序自动说。
    Auto,
}

/// 进行中的本场。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwinSessionView {
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    pub mode: TwinMode,
}

/// `twin_status` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwinStatus {
    /// 没有本场为 `null`。
    pub session: Option<TwinSessionView>,
    /// 持租设备此刻是否连着中转。
    pub desktop_connected: bool,
}

/// 草稿的一条来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSource {
    pub label: String,
    /// `YYYY-MM-DD`。
    pub date: NaiveDate,
}

/// `send_line` 的入参；不认识的字段按入参不合法拒绝（与 `inputSchema` 的 `additionalProperties` 一致）。
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendLineArgs {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ttl_seconds: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<DraftSource>,
    /// 重试幂等用；缺省由服务端生成。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_id: Option<Uuid>,
}

/// 正文不进 `Debug`。
impl std::fmt::Debug for SendLineArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SendLineArgs")
            .field("text_chars", &self.text.chars().count())
            .field("ttl_seconds", &self.ttl_seconds)
            .field("sources", &self.sources.len())
            .field("draft_id", &self.draft_id)
            .finish()
    }
}

impl SendLineArgs {
    /// 本条的存活秒数（缺省取 [`DRAFT_TTL_DEFAULT_SECS`]）。
    #[must_use]
    pub fn ttl_seconds(&self) -> u32 {
        self.ttl_seconds.unwrap_or(DRAFT_TTL_DEFAULT_SECS)
    }

    /// 与本场无关的校验；不合法时返回 [`codes`] 里的错误码。本场、重复与权益由中转另查。
    ///
    /// # Errors
    /// 正文为空或超长、来源过多、存活越界。
    pub fn validate(&self) -> Result<(), &'static str> {
        let chars = self.text.trim().chars().count();
        if chars == 0 || self.text.chars().count() > DRAFT_TEXT_MAX_CHARS {
            return Err(codes::DRAFT_INVALID);
        }
        if self.sources.len() > DRAFT_SOURCES_MAX {
            return Err(codes::DRAFT_INVALID);
        }
        let ttl = self.ttl_seconds();
        if ttl > DRAFT_TTL_MAX_SECS {
            return Err(codes::DRAFT_TTL_TOO_LONG);
        }
        if ttl < DRAFT_TTL_MIN_SECS {
            return Err(codes::DRAFT_INVALID);
        }
        Ok(())
    }
}

/// `send_line` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendLineResult {
    pub draft_id: Uuid,
    pub expires_at: DateTime<Utc>,
}

/// `recent_receipts` 的入参。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentReceiptsArgs {
    /// 上次拿到的游标；缺省从回执环里最早的一条读起。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<u64>,
}

/// `recent_receipts` 的结果。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentReceipts {
    pub receipts: Vec<TwinReceipt>,
    /// 下次带上的游标。
    pub cursor: u64,
    /// 传入的游标已越出留存窗口，中间有回执读不到了。
    pub gap: bool,
}

/// 一条回执（外部助手读取：`recent_receipts` 与 `GET /inference/v1/twin/receipts`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TwinReceipt {
    /// 按账户单调的游标。
    pub cursor: u64,
    pub session_id: Uuid,
    /// UTC 毫秒（设备上报的按实际播放边界，已补偿设备延迟）。
    pub at: DateTime<Utc>,
    #[serde(flatten)]
    pub kind: ReceiptKind,
}

/// 回执种类：本场起止由服务端产生，其余由持租设备上报。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ReceiptKind {
    SessionStarted,
    SessionEnded {
        reason: TwinEndReason,
    },
    SpeechStarted {
        epoch: u64,
        utterance_no: u64,
        draft_id: String,
        origin: ReceiptOrigin,
        text: String,
    },
    SpeechFinished {
        epoch: u64,
        utterance_no: u64,
        draft_id: String,
        origin: ReceiptOrigin,
        text: String,
    },
    /// 出声后取消带最终文字，未出声即取消不带。
    SpeechCancelled {
        epoch: u64,
        utterance_no: u64,
        draft_id: String,
        origin: ReceiptOrigin,
        reason: TwinCancelReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    /// 仅自动模式：排队中的稿没说就跳过。
    DraftSkipped {
        epoch: u64,
        draft_id: String,
        reason: TwinSkipReason,
    },
}

/// 说出的这句从哪来。
#[cfg_attr(feature = "specta", derive(specta::Type))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptOrigin {
    /// 经中转收到的稿。
    Assistant,
    /// 用户自己输入或常用句（`draft_id` 由桌面生成）。
    Local,
}

/// 本场结束的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwinEndReason {
    /// 持租设备退场。
    Ended,
    /// 被另一台设备接管。
    TakenOver,
    /// 租约到期未续。
    LeaseExpired,
    /// 中转进程不再单活（失去锁或关停）。
    RelayStopped,
    /// 账户失去资格（凭据吊销、降权、冻结）。
    Revoked,
}

/// 取消的稳定原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwinCancelReason {
    User,
    Locked,
    DeviceLost,
    Network,
    Late,
    TtsPreempted,
    Error,
}

/// 跳过的稳定原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TwinSkipReason {
    /// 排队中到期。
    Expired,
    /// 出队时连接、设备或租约已不满足。
    Unplayable,
}

fn empty_input_schema() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn send_line_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "text": {
                "type": "string",
                "minLength": 1,
                "maxLength": DRAFT_TEXT_MAX_CHARS,
                "description": "The line to speak: one or two sentences, plain text."
            },
            "ttl_seconds": {
                "type": "integer",
                "minimum": DRAFT_TTL_MIN_SECS,
                "maximum": DRAFT_TTL_MAX_SECS,
                "default": DRAFT_TTL_DEFAULT_SECS,
                "description": "Seconds the line stays usable before it expires."
            },
            "sources": {
                "type": "array",
                "maxItems": DRAFT_SOURCES_MAX,
                "description": "Where the content came from, shown to the user beside the line.",
                "items": {
                    "type": "object",
                    "properties": {
                        "label": { "type": "string", "minLength": 1 },
                        "date": { "type": "string", "format": "date" }
                    },
                    "required": ["label", "date"],
                    "additionalProperties": false
                }
            },
            "draft_id": {
                "type": "string",
                "format": "uuid",
                "description": "Reuse the same id when retrying so the line is not sent twice."
            }
        },
        "required": ["text"],
        "additionalProperties": false
    })
}

fn send_line_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "draft_id": { "type": "string", "format": "uuid" },
            "expires_at": { "type": "string", "format": "date-time" }
        },
        "required": ["draft_id", "expires_at"]
    })
}

fn twin_status_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "session": {
                "anyOf": [
                    {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string", "format": "uuid" },
                            "started_at": { "type": "string", "format": "date-time" },
                            "mode": { "type": "string", "enum": ["semi_auto", "auto"] }
                        },
                        "required": ["id", "started_at", "mode"]
                    },
                    { "type": "null" }
                ]
            },
            "desktop_connected": { "type": "boolean" }
        },
        "required": ["session", "desktop_connected"]
    })
}

fn recent_receipts_input_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "cursor": {
                "type": "integer",
                "minimum": 0,
                "description": "The cursor returned by the previous call; omit to read from the oldest kept receipt."
            }
        },
        "additionalProperties": false
    })
}

fn recent_receipts_output_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "receipts": {
                "type": "array",
                "maxItems": RECEIPTS_PAGE_MAX,
                "items": {
                    "type": "object",
                    "properties": {
                        "cursor": { "type": "integer", "minimum": 0 },
                        "session_id": { "type": "string", "format": "uuid" },
                        "at": { "type": "string", "format": "date-time" },
                        "type": {
                            "type": "string",
                            "enum": [
                                "session_started", "session_ended", "speech_started",
                                "speech_finished", "speech_cancelled", "draft_skipped"
                            ]
                        },
                        "epoch": { "type": "integer", "minimum": 0 },
                        "utterance_no": { "type": "integer", "minimum": 0 },
                        "draft_id": { "type": "string" },
                        "origin": { "type": "string", "enum": ["assistant", "local"] },
                        "text": {
                            "type": "string",
                            "description": "Final spoken text; present once speech has started."
                        },
                        "reason": { "type": "string" }
                    },
                    "required": ["cursor", "session_id", "at", "type"]
                }
            },
            "cursor": { "type": "integer", "minimum": 0 },
            "gap": { "type": "boolean" }
        },
        "required": ["receipts", "cursor", "gap"]
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::find_tool;
    use crate::mcp::tests::assert_conforms;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn args(text: &str) -> SendLineArgs {
        SendLineArgs {
            text: text.into(),
            ttl_seconds: None,
            sources: Vec::new(),
            draft_id: None,
        }
    }

    #[test]
    fn send_line_validation_matches_http_codes() {
        assert_eq!(args("Thanks, that works for us.").validate(), Ok(()));
        assert_eq!(args("  ").validate(), Err(codes::DRAFT_INVALID));
        assert_eq!(
            args(&"a".repeat(DRAFT_TEXT_MAX_CHARS + 1)).validate(),
            Err(codes::DRAFT_INVALID)
        );
        assert_eq!(args(&"说".repeat(DRAFT_TEXT_MAX_CHARS)).validate(), Ok(()));
        let long = SendLineArgs {
            ttl_seconds: Some(DRAFT_TTL_MAX_SECS + 1),
            ..args("ok")
        };
        assert_eq!(long.validate(), Err(codes::DRAFT_TTL_TOO_LONG));
        let short = SendLineArgs {
            ttl_seconds: Some(DRAFT_TTL_MIN_SECS - 1),
            ..args("ok")
        };
        assert_eq!(short.validate(), Err(codes::DRAFT_INVALID));
        let many = SendLineArgs {
            sources: vec![
                DraftSource {
                    label: "notes".into(),
                    date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
                };
                DRAFT_SOURCES_MAX + 1
            ],
            ..args("ok")
        };
        assert_eq!(many.validate(), Err(codes::DRAFT_INVALID));
    }

    #[test]
    fn send_line_args_conform_reject_unknown_fields_and_hide_text_in_debug() {
        let parsed: SendLineArgs = serde_json::from_value(json!({
            "text": "secret words",
            "sources": [{ "label": "Q3 plan", "date": "2026-11-30" }]
        }))
        .unwrap();
        assert_eq!(parsed.ttl_seconds(), DRAFT_TTL_DEFAULT_SECS);
        assert!(!format!("{parsed:?}").contains("secret"));
        assert_conforms(
            &(find_tool("send_line").unwrap().input_schema)(),
            &serde_json::to_value(&parsed).unwrap(),
        );
        assert!(
            serde_json::from_value::<SendLineArgs>(json!({ "text": "x", "voice": "a" })).is_err()
        );
        assert!(serde_json::from_value::<RecentReceiptsArgs>(json!({ "since": 1 })).is_err());
    }

    #[test]
    fn results_conform_to_their_output_schemas() {
        let status = TwinStatus {
            session: Some(TwinSessionView {
                id: Uuid::nil(),
                started_at: at("2026-12-03T09:00:00Z"),
                mode: TwinMode::SemiAuto,
            }),
            desktop_connected: true,
        };
        let idle = TwinStatus {
            session: None,
            desktop_connected: false,
        };
        let status_schema = (find_tool("twin_status").unwrap().output_schema)();
        assert_conforms(&status_schema, &serde_json::to_value(&status).unwrap());
        assert_conforms(&status_schema, &serde_json::to_value(&idle).unwrap());

        let sent = SendLineResult {
            draft_id: Uuid::nil(),
            expires_at: at("2026-12-03T09:01:00Z"),
        };
        assert_conforms(
            &(find_tool("send_line").unwrap().output_schema)(),
            &serde_json::to_value(&sent).unwrap(),
        );

        let receipt = |cursor, kind| TwinReceipt {
            cursor,
            session_id: Uuid::nil(),
            at: at("2026-12-03T09:00:05.120Z"),
            kind,
        };
        let page = RecentReceipts {
            receipts: vec![
                receipt(1, ReceiptKind::SessionStarted),
                receipt(
                    2,
                    ReceiptKind::SpeechStarted {
                        epoch: 1,
                        utterance_no: 1,
                        draft_id: "d1".into(),
                        origin: ReceiptOrigin::Assistant,
                        text: "Hello".into(),
                    },
                ),
                receipt(
                    3,
                    ReceiptKind::SpeechCancelled {
                        epoch: 1,
                        utterance_no: 2,
                        draft_id: "d2".into(),
                        origin: ReceiptOrigin::Local,
                        reason: TwinCancelReason::TtsPreempted,
                        text: None,
                    },
                ),
                receipt(
                    4,
                    ReceiptKind::DraftSkipped {
                        epoch: 1,
                        draft_id: "d3".into(),
                        reason: TwinSkipReason::Expired,
                    },
                ),
                receipt(
                    5,
                    ReceiptKind::SessionEnded {
                        reason: TwinEndReason::TakenOver,
                    },
                ),
            ],
            cursor: 5,
            gap: false,
        };
        let value = serde_json::to_value(&page).unwrap();
        assert_conforms(
            &(find_tool("recent_receipts").unwrap().output_schema)(),
            &value,
        );
        assert_eq!(value["receipts"][1]["type"], "speech_started");
        assert_eq!(value["receipts"][2]["origin"], "local");
        assert!(
            value["receipts"][2].get("text").is_none(),
            "未出声即取消不带文字"
        );
        assert_eq!(
            serde_json::from_value::<RecentReceipts>(value).unwrap(),
            page
        );
    }
}
