//! 「这个账户正在注销」——服务端 403 `account_frozen` 在用户眼里是哪一种冻结（TDD-18 §4.4）。
//!
//! 注销进入声线清理后（供应商侧还没全部确认删除），服务端把账户视同冻结：推理、同步写入、再订阅都回
//! 403 `account_frozen`，与付款争议的冻结同一个码。客户端不能把它说成「付款争议」——用户刚按下了
//! 注销，要看到的是「正在注销、正在清理声线」和注销进度。
//!
//! **判定只有这一处**：本进程当前账户是否正在注销。由注销流程本身写入（注销请求回 503
//! `voice_provider_unavailable`，或注销预览报 `voice_cleanup.state = in_progress`），注销完成、
//! 退出登录、换服务器时清掉；跨重启由宿主按账户落一个标记再灌回来（零网络：启动不为它发请求）。
//! 各出口（云请求错误、推理失败码、实时字幕停止码、同步状态、语音克隆提示）都只问 [`frozen_means_erasing`]，
//! 不各自判断。
//!
//! 进程级的一个布尔而不是 `CloudClient` 的字段：推理失败码的投影发生在 Job 事件转成 IPC 载荷的
//! 那一刻（`From<&JobError>`），那里拿不到客户端实例；一个进程只有一个当前账户，这个事实本来就是
//! 进程级的。

use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::CloudError;

static ERASING: AtomicBool = AtomicBool::new(false);

/// 服务端此刻对本账户回的 `account_frozen` 是不是「正在注销」那一种。
#[must_use]
pub fn frozen_means_erasing() -> bool {
    ERASING.load(Ordering::Acquire)
}

/// 记下 / 清掉「正在注销」。返回是否有变化（变了宿主才落盘标记）。
pub fn set_erasing(erasing: bool) -> bool {
    ERASING.swap(erasing, Ordering::AcqRel) != erasing
}

/// 云请求错误的投影：正在注销时，冻结说成「正在注销」；其余原样。
#[must_use]
pub fn project(error: CloudError) -> CloudError {
    match error {
        CloudError::AccountFrozen if frozen_means_erasing() => CloudError::AccountErasing,
        other => other,
    }
}

/// 稳定码字符串的投影（推理失败码 `ACCOUNT_FROZEN` 等出口共用）：正在注销时换成
/// `ACCOUNT_ERASING`，其余原样。
#[must_use]
pub fn project_code(code: &str) -> &str {
    if code == "ACCOUNT_FROZEN" && frozen_means_erasing() {
        "ACCOUNT_ERASING"
    } else {
        code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 进程级标记：nextest 每条用例一个进程，用例之间互不干扰；用例结束复位，`cargo test`
    /// 同进程跑时也不把状态漏给别人。
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            set_erasing(false);
        }
    }

    #[test]
    fn frozen_is_projected_only_while_erasing_and_other_errors_pass_through() {
        let _reset = Reset;
        set_erasing(false);
        assert!(matches!(
            project(CloudError::AccountFrozen),
            CloudError::AccountFrozen
        ));
        assert_eq!(project_code("ACCOUNT_FROZEN"), "ACCOUNT_FROZEN");
        assert!(set_erasing(true), "从无到有是变化");
        assert!(!set_erasing(true), "重复设置不算变化");
        assert!(matches!(
            project(CloudError::AccountFrozen),
            CloudError::AccountErasing
        ));
        assert_eq!(project_code("ACCOUNT_FROZEN"), "ACCOUNT_ERASING");
        assert_eq!(project_code("QUOTA_EXHAUSTED"), "QUOTA_EXHAUSTED");
        assert!(matches!(
            project(CloudError::SpendCapReached),
            CloudError::SpendCapReached
        ));
        assert!(set_erasing(false));
        assert!(matches!(
            project(CloudError::AccountFrozen),
            CloudError::AccountFrozen
        ));
    }
}
