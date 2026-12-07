//! 本应用此刻能不能用、不能用的原因（TDD-18 §6.2）。Rust 合成，界面只按原因渲染（ADR-003）。
//!
//! 原因按「先本地短路、再看服务端」排：严格本地与未登录在发任何请求之前就拦下（含预热、样本上传）；
//! 组织落点说明本应用只由 Lunarca 云提供，绝不自动改连官方云；权益缺席一律按不可用。

use serde::Serialize;

/// 合成可用性所需的事实（全部由调用方从设置、云客户端与部署事实读出）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AvailabilityFacts {
    /// 本应用已安装且启用。
    pub app_enabled: bool,
    /// 严格本地。
    pub strict_local: bool,
    /// 已登录。
    pub signed_in: bool,
    /// 连的是官方云（`ComputeEndpoint::OfficialCloud`）。
    pub official_cloud: bool,
    /// `/capabilities` 宣告了 `speak`（不知道 = 没宣告）。
    pub deployment_declares_speak: bool,
    /// 权益里显式带 `inference.speak`。
    pub speak_entitled: bool,
    /// 账户正在注销（`luna_cloud::erasure`，TDD-18 §4.4）：服务端视同冻结。
    pub account_erasing: bool,
}

/// 可用性与不可用的原因（界面据此只显示对应原因与可执行动作，PRD-22-002）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum VoiceCloneAvailability {
    /// 可用。
    Available,
    /// 应用未安装或已停用。
    AppDisabled,
    /// 严格本地：在发请求前拦截。
    StrictLocal,
    /// 未登录：引向账户。
    SignedOut,
    /// 账户正在注销、供应商侧声线还在清理：引向注销进度（不是付款问题）。
    AccountErasing,
    /// 连着组织服务端：本应用只由 Lunarca 云提供。
    OrganizationServer,
    /// 官方云此刻没宣告 Speak：服务未就绪。
    ServiceNotReady,
    /// 账户未获授 Speak：引向档位。
    NoEntitlement,
}

impl VoiceCloneAvailability {
    /// 由事实合成（顺序即优先级）。
    #[must_use]
    pub fn from_facts(facts: AvailabilityFacts) -> Self {
        if !facts.app_enabled {
            Self::AppDisabled
        } else if facts.strict_local {
            Self::StrictLocal
        } else if !facts.signed_in {
            Self::SignedOut
        } else if facts.account_erasing {
            Self::AccountErasing
        } else if !facts.official_cloud {
            Self::OrganizationServer
        } else if !facts.deployment_declares_speak {
            Self::ServiceNotReady
        } else if !facts.speak_entitled {
            Self::NoEntitlement
        } else {
            Self::Available
        }
    }

    /// 可用。
    #[must_use]
    pub fn is_available(self) -> bool {
        self == Self::Available
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_OK: AvailabilityFacts = AvailabilityFacts {
        app_enabled: true,
        strict_local: false,
        signed_in: true,
        official_cloud: true,
        deployment_declares_speak: true,
        speak_entitled: true,
        account_erasing: false,
    };

    #[test]
    fn every_missing_fact_names_its_own_reason() {
        use VoiceCloneAvailability as V;
        assert_eq!(V::from_facts(ALL_OK), V::Available);
        type Breaker = fn(&mut AvailabilityFacts);
        let cases: [(Breaker, V); 7] = [
            (|f| f.app_enabled = false, V::AppDisabled),
            (|f| f.strict_local = true, V::StrictLocal),
            (|f| f.signed_in = false, V::SignedOut),
            (|f| f.official_cloud = false, V::OrganizationServer),
            (|f| f.deployment_declares_speak = false, V::ServiceNotReady),
            (|f| f.speak_entitled = false, V::NoEntitlement),
            (|f| f.account_erasing = true, V::AccountErasing),
        ];
        for (break_it, reason) in cases {
            let mut facts = ALL_OK;
            break_it(&mut facts);
            assert_eq!(V::from_facts(facts), reason);
        }
    }

    #[test]
    fn local_short_circuits_come_before_anything_the_server_says() {
        let facts = AvailabilityFacts {
            strict_local: true,
            signed_in: false,
            official_cloud: false,
            ..AvailabilityFacts {
                app_enabled: true,
                ..AvailabilityFacts::default()
            }
        };
        assert_eq!(
            VoiceCloneAvailability::from_facts(facts),
            VoiceCloneAvailability::StrictLocal
        );
        let signed_out_org = AvailabilityFacts {
            app_enabled: true,
            ..AvailabilityFacts::default()
        };
        assert_eq!(
            VoiceCloneAvailability::from_facts(signed_out_org),
            VoiceCloneAvailability::SignedOut,
            "未登录先于组织落点：不登录就不知道连的是谁"
        );
    }
}
