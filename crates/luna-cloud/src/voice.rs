//! 语音克隆的账户侧接口（协议 v24，TDD-18 §3.1 / §4.1–4.2 / §4.4、ADR-190）。
//!
//! - 权益 `inference.speak { training }`：只在账户获授 Speak 时出现；缺席即不可用——与其余能力「不知道 =
//!   提供」相反（TDD-18 §6.1「撤权」）。`training` 是云端声线的去向与它对素材的要求（没配云端为 `null`）；
//!   合成模型由服务端按声线所属供应商定，客户端不选。
//! - 声音：每种语言至多一个（[`VoiceDto`]），云端声线由服务端从素材库自动建；条目只带当前与替换中的云端声线
//!   状态。列表与删除是账户的数据权利，不随应用安装；登记、重做与素材库在 `voice_training` / `voice_bank`
//!   （功能 `voice-clone`，ADR-182）。没有这个声音（含他人的）回 400 `invalid_input`，按「不存在」处理。
//! - 注销预览的 `voice_cleanup { state, items[], provider_residuals }` 与 `voice_bank { takes }`。
//!
//! 录音、标签、正文都不进日志；错误只带状态码与稳定码（[`CloudError::Server`]）。

use serde::{Deserialize, Serialize};

use crate::client::CloudClient;
use crate::error::CloudError;

/// 权益键：Speak 的录制去向。
pub const ENTITLEMENT_INFERENCE_SPEAK: &str = "inference.speak";

/// 权益键：语音克隆的本机兜底（布尔，恒下发；ADR-186 ①，TDD-18 §3.6）。客户端只从已验签的租约里读它。
pub const ENTITLEMENT_INFERENCE_SPEAK_LOCAL: &str = "inference.speak_local";

/// 一家对素材的要求（TDD-18 §4.3 的表，只在服务端登记一份，经权益下发）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SpeakRequirementsDto {
    /// 有效语音下限（毫秒）。
    pub min_voiced_ms: u32,
    /// 送出的总时长上限（毫秒；超出由服务端按稿序选段）。
    pub max_total_ms: u32,
    /// 单段时长下限（毫秒；短于它的段不计入）。
    pub min_segment_ms: Option<u32>,
    /// 计入的段里至少要有一段连续语音不短于它（毫秒）。
    pub min_continuous_ms: Option<u32>,
    /// 服务端把选出的段拼成一段送出。
    pub single_sample: bool,
}

/// 云端声线的去向（客户端据此显示接收方、时长要求与补录差额）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SpeakTrainingDto {
    /// `elevenlabs` / `cartesia` / `deepinfra` / `bailian` / `self_hosted`。
    pub provider: String,
    /// 这家对素材的要求。
    pub requirements: SpeakRequirementsDto,
    /// 这家在不在本人素材库的接收方名单里（不在 = 交出录音前要本人确认一次）。
    pub recipient_confirmed: bool,
}

/// 权益 `inference.speak`。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct SpeakEntitlementDto {
    /// 云端声线的去向；没配云端为 `None`。
    pub training: Option<SpeakTrainingDto>,
}

impl SpeakEntitlementDto {
    /// 从权益列表里取 `inference.speak`；缺席或形状不对 = `None`（按不可用处理）。
    #[must_use]
    pub fn from_entitlement(value: &serde_json::Value) -> Option<Self> {
        serde_json::from_value(value.clone()).ok()
    }

    /// 云端声线的去向（没配云端为 `None`）。
    #[must_use]
    pub fn training_provider(&self) -> Option<&str> {
        self.training.as_ref().map(|t| t.provider.as_str())
    }
}

/// 云端声线状态（TDD-18 §4.1，线上字段名 `state`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    /// 已写前记录、正向供应商创建。
    Creating,
    /// 不知道供应商是否已建，后台对账中。
    CreateUnknown,
    /// 样本已交、供应商在建。
    Processing,
    /// 能说话。
    Ready,
    /// 失败（带 [`CloudPrintDto::failure_code`]）。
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

/// 一条云端声线的处境（不给供应商与供应商 ID）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CloudPrintDto {
    /// 云端落点的不透明标识（由声线与服务端选定的合成模型算出）：合成历史按它记云端落点，重做换了声线、运营换了
    /// 合成模型即换一个（TDD-18 §6.5）。
    pub print_id: String,
    /// 状态。
    pub state: VoiceState,
    /// 失败码（只在 `failed` 时有值；TDD-18 §4.2「创建失败」）：`sample_rejected`（录音本身有问题）、
    /// `verification_failed`、`clone_not_permitted`、`provider_voice_limit`、`request_rejected`、
    /// `provider_unauthorized`、`provider_busy`、`provider_rejected`（通用「没建成」）。wire 是字符串：
    /// 不认识的码按 `provider_rejected` 兜底。
    pub failure_code: Option<String>,
}

/// 云端为什么还没做（TDD-18 §4.2）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct CloudBlockedDto {
    /// `recipient_unconfirmed` / `bank_missing` / `bank_insufficient` / `workspace_voice_limit_reached` /
    /// `provider_operations_exhausted` / `auto_retry_paused`。
    pub code: String,
    /// 仅 `bank_insufficient`：还差多少毫秒。
    #[serde(default)]
    pub missing_ms: Option<u32>,
}

/// 一个声音（每种语言至多一个）。管理 DTO 只有 Lunarca 声音 ID。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VoiceDto {
    /// Lunarca 声音 ID。
    pub id: String,
    /// 显示名。
    pub label: String,
    /// 语言（BCP-47 带地区：`en-US`、`zh-CN`）。
    pub language: String,
    /// 删除中（名下云端声线在后台删除，删完即不再列出）。
    pub deleting: bool,
    /// 第一次有一份云端声线可用的时刻（RFC 3339）；「默认最近做好的那个」按它。
    pub usable_since: Option<String>,
    /// 当前云端声线；没有为 `None`。
    pub cloud: Option<CloudPrintDto>,
    /// 替换中的云端声线（重做时）；没有为 `None`。
    pub replacing: Option<CloudPrintDto>,
    /// 当前声线那家的选定合成模型认不认语速（不认的照常合成、按默认语速）。
    pub supports_speed: bool,
    /// 云端为什么还没做；没有为 `None`。
    pub cloud_blocked: Option<CloudBlockedDto>,
    /// 登记时刻（RFC 3339）。
    pub created_at: String,
}

impl VoiceDto {
    /// 当前云端声线的状态（没有为 `None`）。
    #[must_use]
    pub fn cloud_state(&self) -> Option<VoiceState> {
        self.cloud.as_ref().map(|c| c.state)
    }

    /// 云端这一份此刻能说话。
    #[must_use]
    pub fn cloud_ready(&self) -> bool {
        !self.deleting && self.cloud_state().is_some_and(VoiceState::can_speak)
    }

    /// 登记时刻的 Unix 秒（读不出为 `None`）。
    #[must_use]
    pub fn created_at_secs(&self) -> Option<u32> {
        rfc3339_secs(&self.created_at)
    }

    /// 第一次可用时刻的 Unix 秒（没有或读不出为 `None`）。
    #[must_use]
    pub fn usable_since_secs(&self) -> Option<u32> {
        rfc3339_secs(self.usable_since.as_deref()?)
    }
}

fn rfc3339_secs(at: &str) -> Option<u32> {
    let at = chrono::DateTime::parse_from_rfc3339(at).ok()?;
    u32::try_from(at.timestamp()).ok()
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

/// 注销预览的 `voice_bank`（协议 v24 必填，TDD-18 §4.4）：素材库随注销立即删除。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
pub struct VoiceBankPreviewDto {
    /// 「我的录音」里的录音条数；没有素材库为 0。
    pub takes: u32,
}

pub(crate) const VOICES_PATH: &str = "/inference/v1/voices";

/// 服务端对「没有这个声音 / 操作 / 录音（含他人的）」的回答：400 `invalid_input`（不构成存在性探测）。
#[must_use]
pub fn is_not_found(error: &CloudError) -> bool {
    matches!(error, CloudError::Server { status: 400, error_code } if error_code == "invalid_input")
}

impl CloudClient {
    /// 列本人的声音（每种语言至多一个，含删除中的）。`own_only = true` 不经能力闸（账户管理：降档、冻结、
    /// 卸载后仍可调用）。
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

    /// 删除一个声音（202 + 条目，`deleting = true`）：名下云端声线交服务端后台去供应商处删，删完即不再列出；
    /// 客户端只刷新、不重发。
    ///
    /// # Errors
    /// 同 [`Self::voices`]；没有这个声音回 400 `invalid_input`。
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
        let speak = SpeakEntitlementDto::from_entitlement(&serde_json::json!({ "training": {
            "provider": "cartesia",
            "requirements": { "min_voiced_ms": 10000, "max_total_ms": 60000, "min_segment_ms": null,
                              "min_continuous_ms": null, "single_sample": true },
            "recipient_confirmed": false
        } }))
        .unwrap();
        assert_eq!(speak.training_provider(), Some("cartesia"));
        let training = speak.training.unwrap();
        assert_eq!(training.requirements.min_voiced_ms, 10_000);
        assert!(training.requirements.single_sample && !training.recipient_confirmed);
        let local_only =
            SpeakEntitlementDto::from_entitlement(&serde_json::json!({ "training": null }))
                .unwrap();
        assert_eq!(local_only.training_provider(), None, "没配云端");
        assert_eq!(
            SpeakEntitlementDto::from_entitlement(
                &serde_json::json!({ "training": { "provider": "cartesia" } })
            ),
            None,
            "缺 requirements 的旧形状读不懂（硬切）"
        );
        assert_eq!(
            SpeakEntitlementDto::from_entitlement(&serde_json::json!(["speak"])),
            None,
            "形状不对按不可用"
        );
    }

    #[test]
    fn voice_states_use_the_wire_spelling_and_only_ready_can_speak() {
        for (status, wire) in [
            (VoiceState::Creating, "creating"),
            (VoiceState::CreateUnknown, "create_unknown"),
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
        // 「待验证」已去掉（TDD-18 §7）：服务端不再发它，客户端也不认。
        assert!(serde_json::from_str::<VoiceState>("\"pending_verification\"").is_err());
    }

    #[test]
    fn the_voice_entry_reads_the_server_shape_and_400_means_not_found() {
        let voice: VoiceDto = serde_json::from_str(
            r#"{"id":"v2","label":"Me","language":"zh-CN","deleting":false,
                "usable_since":"2026-11-30T12:00:00Z",
                "cloud":{"print_id":"p-cloud","state":"ready","failure_code":null},
                "replacing":{"print_id":"p-replacing","state":"processing","failure_code":null},
                "supports_speed":false,
                "cloud_blocked":{"code":"bank_insufficient","missing_ms":4200},
                "created_at":"2026-11-30T11:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(voice.cloud_state(), Some(VoiceState::Ready));
        assert!(voice.cloud_ready());
        assert_eq!(
            voice.replacing.as_ref().unwrap().state,
            VoiceState::Processing
        );
        assert_eq!(
            voice.cloud_blocked.as_ref().unwrap().missing_ms,
            Some(4_200)
        );
        assert_eq!(voice.usable_since_secs(), Some(1_796_040_000));
        assert_eq!(voice.created_at_secs(), Some(1_796_036_400));
        let mut deleting = voice.clone();
        deleting.deleting = true;
        assert!(!deleting.cloud_ready(), "删除中的不能说话");

        let local_only: VoiceDto = serde_json::from_str(
            r#"{"id":"v3","label":"Me","language":"en-US","deleting":false,"usable_since":null,
                "cloud":null,"replacing":null,"supports_speed":false,
                "cloud_blocked":{"code":"recipient_unconfirmed"},"created_at":"2026-11-30T11:00:00Z"}"#,
        )
        .unwrap();
        assert_eq!(local_only.cloud_state(), None);
        assert_eq!(local_only.cloud_blocked.unwrap().missing_ms, None);
        assert!(
            serde_json::from_str::<VoiceDto>(
                r#"{"id":"v1","provider":"cartesia","label":"Me","state":"ready",
                    "failure_code":null,"supports_speed":true,"needs_rerecord":false}"#
            )
            .is_err(),
            "v23 的声线条目读不懂（硬切）"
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
