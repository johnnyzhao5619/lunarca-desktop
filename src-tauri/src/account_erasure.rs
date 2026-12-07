//! 「这个账户正在注销」的跨重启记忆（TDD-18 §4.4）。判定本身在 `luna_cloud::erasure`（唯一事实源）；
//! 这里只负责按账户落一个标记、启动与换账户时把它灌回去。
//!
//! 标记放在账户的提醒标记目录里（[`crate::account_scope::marker_dir`]），与付款处境、同步宽限的提醒
//! 同一套做法：只存「从什么时候起」，不存任何内容。启动只读标记，不为它发请求（零网络）。
//! 按账户分目录本来就隔离：换账户、退出登录**不清**标记——同一账户重新登录后服务端照样回
//! `account_frozen`，那时仍要认得出是正在注销而不是付款冻结。只有这个账户「正在注销」的结论变为
//! 否时（[`on_changed`]）才清。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager as _};

/// 标记文件名（只在这里写一处）。
pub(crate) const ERASING_MARKER_FILE: &str = "account-erasing.json";

#[derive(Debug, Serialize, Deserialize)]
struct ErasingMarker {
    /// 记下的时刻（Unix 秒），只为排障时看得出是哪一次。
    since: u64,
}

fn marker_path(marker_dir: &Path) -> PathBuf {
    marker_dir.join(ERASING_MARKER_FILE)
}

/// 读：标记在且读得懂 = 正在注销。
#[must_use]
pub(crate) fn load(marker_dir: &Path) -> bool {
    std::fs::read(marker_path(marker_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<ErasingMarker>(&bytes).ok())
        .is_some()
}

/// 写或清（幂等）。
///
/// # Errors
/// 目录创建、写入或删除失败。
pub(crate) fn persist(marker_dir: &Path, erasing: bool) -> std::io::Result<()> {
    let path = marker_path(marker_dir);
    if !erasing {
        return match std::fs::remove_file(&path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        };
    }
    std::fs::create_dir_all(marker_dir)?;
    let since = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let bytes = serde_json::to_vec(&ErasingMarker { since }).map_err(std::io::Error::other)?;
    std::fs::write(path, bytes)
}

fn current_marker_dir(app: &AppHandle) -> Option<PathBuf> {
    let cloud = app.try_state::<luna_cloud::commands::CloudState>()?;
    let owner = crate::account_scope::current(&cloud.0)?;
    let config_dir = app.path().app_config_dir().ok()?;
    Some(crate::account_scope::marker_dir(&config_dir, &owner))
}

/// 某个账户（`None` = 没登录）此刻是否正在注销：只读它自己目录下的标记，不碰别的账户。
fn erasing_for(marker_dir: Option<&Path>) -> bool {
    marker_dir.is_some_and(load)
}

/// 云栈重配时调用：按此刻登录的账户把「正在注销」灌回 `luna_cloud::erasure`。
pub fn seed(app: &AppHandle) {
    luna_cloud::erasure::set_erasing(erasing_for(current_marker_dir(app).as_deref()));
}

/// 「正在注销」变了（`AccountChange::Erasure`）：按此刻账户落盘或清掉标记。
pub fn on_changed(app: &AppHandle) {
    if let Some(dir) = current_marker_dir(app) {
        if let Err(err) = persist(&dir, luna_cloud::erasure::frozen_means_erasing()) {
            eprintln!("[账户] 注销中标记写入失败：{}", err.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marker_survives_a_restart_and_is_cleared_when_erasure_ends() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("accounts").join("acct-a");
        let b = root.path().join("accounts").join("acct-b");
        assert!(!load(&a), "没有标记 = 不在注销");
        persist(&a, true).unwrap();
        assert!(load(&a), "重启后读回");
        assert!(!load(&b), "按账户隔离");
        persist(&a, false).unwrap();
        assert!(!load(&a), "注销完成 / 退出即清");
        persist(&a, false).unwrap();
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(marker_path(&a), b"not json").unwrap();
        assert!(!load(&a), "坏文件不当成正在注销");
    }

    /// 换账户、退出、再登录回同一账户：标记还在，仍认得出正在注销（之前换账户时清掉了上一个账户
    /// 的标记，同账户重登后 `account_frozen` 又被说成付款冻结）。
    #[test]
    fn switching_accounts_or_signing_out_keeps_the_marker_of_the_erasing_account() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("accounts").join("acct-a");
        let b = root.path().join("accounts").join("acct-b");
        persist(&a, true).unwrap();
        assert!(erasing_for(Some(&a)));
        assert!(!erasing_for(Some(&b)), "换到别的账户：它不在注销");
        assert!(!erasing_for(None), "退出登录：没有账户");
        assert!(erasing_for(Some(&a)), "回到同一账户：仍在注销");
    }
}
