//! 语音克隆的账户侧接口（协议 v23，TDD-18 §3.1 / §4.1–4.2 / §4.4）。
//!
//! - 权益 `inference.speak { training }`：只在账户获授 Speak 时出现；缺席即不可用——与其余能力「不知道 =
//!   提供」相反（TDD-18 §6.1「撤权」）。`training` 是新录制的去向（暂停录制时为 `null`）；合成模型由服务端
//!   按声线所属供应商定，客户端不选。
//! - 声线：每账户一条当前声线，重新录制时另有一条替换中的（带 `replaces`，新声线可用时旧的自动删除）。
//!   列表与删除（账户的数据权利，不随应用安装）共用一个条目形状（[`VoiceDto`]）；训练提交与操作查询在
//!   `voice_training`（功能 `voice-clone`，ADR-182）。没有这条声线 / 操作（含他人的）回 400 `invalid_input`，按「不存在」处理。
//! - 注销预览的 `voice_cleanup { state, items[], provider_residuals }`。
//!
//! 样本、标签、正文都不进日志；错误只带状态码与稳定码（[`CloudError::Server`]）。

use serde::{Deserialize, Serialize};

use crate::client::CloudClient;
use crate::error::CloudError;

/// 权益键：Speak 的录制去向。
pub const ENTITLEMENT_INFERENCE_SPEAK: &str = "inference.speak";

/// 权益键：语音克隆的本机兜底（布尔，恒下发；ADR-186 ①，TDD-18 §3.6）。客户端只从已验签的租约里读它。
pub const ENTITLEMENT_INFERENCE_SPEAK_LOCAL: &str = "inference.speak_local";

/// 新录制的去向（客户端据此显示接收方、时长要求与验证步骤）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SpeakTrainingDto {
    /// `elevenlabs` / `cartesia` / `deepinfra` / `bailian`。
    pub provider: String,
}

/// 权益 `inference.speak`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SpeakEntitlementDto {
    /// 新录制的去向；暂停录制时为 `None`。
    pub training: Option<SpeakTrainingDto>,
}

impl SpeakEntitlementDto {
    /// 从权益列表里取 `inference.speak`；缺席或形状不对 = `None`（按不可用处理）。
    #[must_use]
    pub fn from_entitlement(value: &serde_json::Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    /// 录制去向（暂停录制为 `None`）。
    #[must_use]
    pub fn training_provider(&self) -> Option<&str> {
        self.training.as_ref().map(|t| t.provider.as_str())
    }
}

/// 声线状态（TDD-18 §4.1，线上字段名 `state`；`none` = 未设置不在线上出现）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    /// 已写前记录、正向供应商创建。
    Creating,
    /// 不知道供应商是否已建，后台对账中。
    CreateUnknown,
    /// 供应商要求的本人验证尚未通过。
    PendingVerification,
    /// 样本已交、供应商在建。
    Processing,
    /// 能说话。
    Ready,
    /// 失败（带 [`VoiceDto::failure_code`]）。
    Failed,
    /// 已禁止新合成，后台删除中。
    Deleting,
    /// 删除结果未确认，后台续办中。
    DeleteUnknown,
    /// 供应商停用了这条声线（样本仍在供应商处）。
    Disabled,
    /// 确认供应商侧已无此声线。
    Revoked,
}

impl VoiceState {
    /// 只有「可用」的声线能说话（PRD-22-005）。
    #[must_use]
    pub fn can_speak(self) -> bool {
        self == Self::Ready
    }
}

/// 一条本人声线。管理 DTO 只有 Lunarca 声线 ID，没有供应商声线 ID。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VoiceDto {
    /// Lunarca 声线 ID。
    pub id: String,
    /// 供应商。
    pub provider: String,
    /// 显示名。
    pub label: String,
    /// 状态。
    pub state: VoiceState,
    /// 失败码（只在 `failed` 时有值；TDD-18 §4.1）：`sample_rejected`（样本本身有问题）、
    /// `verification_failed`、`clone_not_permitted`（服务方套餐或密钥权限不含即时克隆）、
    /// `provider_voice_limit`（供应商侧声线名额已满）、`request_rejected`（供应商拒绝请求本身，服务端或
    /// 配置问题）、`provider_unauthorized`（服务方的供应商密钥失效）、`provider_busy`（供应商限流）、
    /// `provider_rejected`（通用「没建成」）。wire 是字符串：不认识的码按 `provider_rejected` 兜底。
    pub failure_code: Option<String>,
    /// 重新录制中：被替换的本人旧声线（新声线可用时旧的自动删除，这一项随之清空）。
    pub replaces: Option<String>,
    /// 这家的选定合成模型认不认语速（不认的照常合成、按默认语速）。
    pub supports_speed: bool,
    /// 这家此刻没有可路由的合成模型：声音不能说话，要重新录制（去当前的录制去向）。
    pub needs_rerecord: bool,
    /// 创建时刻（RFC 3339；训练页据它写「何时送出」与「约何时有结论」）。
    #[serde(default)]
    pub created_at: Option<String>,
}

impl VoiceDto {
    /// 创建时刻的 Unix 秒（读不出为 `None`）。
    #[must_use]
    pub fn created_at_secs(&self) -> Option<u32> {
        let at = chrono::DateTime::parse_from_rfc3339(self.created_at.as_deref()?).ok()?;
        u32::try_from(at.timestamp()).ok()
    }
}

/// 注销预览里一条声线的清理处境。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VoiceCleanupItemDto {
    /// Lunarca 声线 ID。
    pub voice_id: String,
    /// 显示名。
    pub label: String,
    /// `pending` / `unconfirmed` / `deleted`。
    pub state: String,
}

/// 注销预览的 `voice_cleanup`（v22 必填；没有声线也没开始时 `items` 为空）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VoiceCleanupDto {
    /// `not_started` / `in_progress` / `done`。
    pub state: String,
    /// 逐项进度。
    pub items: Vec<VoiceCleanupItemDto>,
    /// 供应商侧删除不覆盖的残留说明（运营按目标套餐核实后的文本）。
    pub provider_residuals: String,
}

pub(crate) const VOICES_PATH: &str = "/inference/v1/voices";

/// 给人看的声线列表：去掉已撤销的。服务端列表仍带 `revoked`（删除流程靠轮询看到它才算删完），
/// 但对用户来说它已经不在账户里了——「你的声线」与「没有建成的记录」都不列。
#[must_use]
pub fn without_revoked(mut voices: Vec<VoiceDto>) -> Vec<VoiceDto> {
    voices.retain(|voice| voice.state != VoiceState::Revoked);
    voices
}

/// 服务端对「没有这条声线 / 操作（含他人的）」的回答：400 `invalid_input`（不构成存在性探测）。
#[must_use]
pub fn is_not_found(error: &CloudError) -> bool {
    matches!(error, CloudError::Server { status: 400, error_code } if error_code == "invalid_input")
}

impl CloudClient {
    /// 列声线。`own_only = true` 只要本人的（账户管理：降档、冻结、卸载后仍可调用）。
    ///
    /// # Errors
    /// 严格本地、未登录、网络或服务端错误。
    pub async fn voices(&self, own_only: bool) -> Result<Vec<VoiceDto>, CloudError> {
        #[derive(Deserialize)]
        struct Listed {
            voices: Vec<VoiceDto>,
        }
        let path = format!("{VOICES_PATH}?own_only={own_only}");
        let response = self.authed_with(reqwest::Method::GET, &path, |r| r).await?;
        let listed: Listed = response
            .json()
            .await
            .map_err(|err| CloudError::body(&err, &self.config().api_base))?;
        Ok(listed.voices)
    }

    /// 请供应商删除一条声线（202 + 声线条目，`state = deleting`；未确认不释放名额，后台续办）。
    ///
    /// # Errors
    /// 同 [`Self::voices`]；创建结果还在对账（`creating` / `create_unknown`）时回 409
    /// `voice_unavailable`；没有这条声线回 400 `invalid_input`。
    pub async fn delete_voice(&self, voice_id: &str) -> Result<VoiceDto, CloudError> {
        let path = format!("{VOICES_PATH}/{voice_id}");
        let response = self
            .authed_with(reqwest::Method::DELETE, &path, |r| r)
            .await?;
        response
            .json()
            .await
            .map_err(|err| CloudError::body(&err, &self.config().api_base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speak_entitlement_reads_the_training_destination_or_null() {
        let speak = SpeakEntitlementDto::from_entitlement(
            &serde_json::json!({ "training": { "provider": "cartesia" } }),
        )
        .unwrap();
        assert_eq!(speak.training_provider(), Some("cartesia"));
        let paused =
            SpeakEntitlementDto::from_entitlement(&serde_json::json!({ "training": null }))
                .unwrap();
        assert_eq!(paused.training_provider(), None, "暂停录制");
        assert_eq!(
            SpeakEntitlementDto::from_entitlement(&serde_json::json!(["speak"])),
            None,
            "形状不对按不可用"
        );
    }

    #[test]
    fn revoked_voices_are_not_listed_to_people() {
        let entry = |id: &str, state| VoiceDto {
            id: id.into(),
            provider: "elevenlabs".into(),
            label: "Me".into(),
            state,
            failure_code: None,
            replaces: None,
            supports_speed: true,
            needs_rerecord: false,
            created_at: None,
        };
        let shown = without_revoked(vec![
            entry("ready", VoiceState::Ready),
            entry("gone", VoiceState::Revoked),
            entry("failed", VoiceState::Failed),
            entry("deleting", VoiceState::Deleting),
        ]);
        let ids: Vec<&str> = shown.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, ["ready", "failed", "deleting"]);
    }

    #[test]
    fn voice_states_use_the_wire_spelling_and_only_ready_can_speak() {
        for (status, wire) in [
            (VoiceState::Creating, "creating"),
            (VoiceState::CreateUnknown, "create_unknown"),
            (VoiceState::PendingVerification, "pending_verification"),
            (VoiceState::Processing, "processing"),
            (VoiceState::Ready, "ready"),
            (VoiceState::Failed, "failed"),
            (VoiceState::Deleting, "deleting"),
            (VoiceState::DeleteUnknown, "delete_unknown"),
            (VoiceState::Disabled, "disabled"),
            (VoiceState::Revoked, "revoked"),
        ] {
            assert_eq!(
                serde_json::to_string(&status).unwrap(),
                format!("\"{wire}\"")
            );
            assert_eq!(status.can_speak(), status == VoiceState::Ready);
        }
    }

    #[test]
    fn the_voice_entry_reads_the_server_shape_and_400_means_not_found() {
        let voice: VoiceDto = serde_json::from_str(
            r#"{"id":"v2","provider":"deepinfra","label":"Me","state":"create_unknown",
                "failure_code":null,"replaces":"v1","supports_speed":false,
                "needs_rerecord":false,"created_at":"2026-11-30T12:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(voice.state, VoiceState::CreateUnknown);
        assert_eq!(voice.replaces.as_deref(), Some("v1"));
        assert!(!voice.supports_speed);
        assert_eq!(voice.created_at_secs(), Some(1_796_040_000));
        let mut odd = voice.clone();
        odd.created_at = Some("yesterday".into());
        assert_eq!(odd.created_at_secs(), None, "读不出的时刻不猜");
        assert!(
            serde_json::from_str::<VoiceDto>(
                r#"{"id":"v1","provider":"cartesia","label":"Me","state":"ready",
                    "failure_code":null,"preset":false}"#
            )
            .is_err(),
            "缺 supports_speed / needs_rerecord 读不懂（硬切）"
        );
        assert!(is_not_found(&CloudError::Server {
            status: 400,
            error_code: "invalid_input".into()
        }));
        assert!(!is_not_found(&CloudError::Server {
            status: 409,
            error_code: "voice_unavailable".into()
        }));
    }
}
