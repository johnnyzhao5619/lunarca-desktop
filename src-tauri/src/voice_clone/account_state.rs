//! 语音克隆按账户隔离的本机状态（TDD-18 §6.1「按账户隔离」）。
//!
//! 录制的操作 ID、向导进度与已读告知标记都属于「某个账户的处境」，
//! 按 [`crate::account_scope`] 的账户键分目录存：`<配置目录>/accounts/<账户键>/voice-clone.json`。
//! 不进设备级设置——换账户登录后看不到上一个账户的这些状态（PRD-22-004）。
//!
//! 文件里只有操作 ID 与布尔标记，没有样本、正文或供应商声线 ID。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 文件名（只在这里写一处）。
pub const VOICE_CLONE_STATE_FILE: &str = "voice-clone.json";

/// 一个账户的语音克隆本机状态。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceCloneAccountState {
    /// 进行中的训练提交的操作 ID（供应商 → 操作 ID）：重新进入按它恢复云端状态。
    #[serde(default)]
    pub pending_operations: BTreeMap<String, String>,
    /// 已读的告知标记（告知键 → 已读）。
    #[serde(default)]
    pub acknowledged_notices: BTreeMap<String, bool>,
    /// 设置向导的进度（TDD-18 §6.7）。
    #[serde(default)]
    pub setup: super::surface::SetupProgress,
}

/// 某账户的状态文件路径。
#[must_use]
pub fn state_path(account_dir: &Path) -> PathBuf {
    account_dir.join(VOICE_CLONE_STATE_FILE)
}

/// 读；文件不在或坏了按空状态（坏文件不阻塞使用，下次写入覆盖）。
#[must_use]
pub fn load(account_dir: &Path) -> VoiceCloneAccountState {
    std::fs::read(state_path(account_dir))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// 写（先写临时文件再改名，崩溃不留半截）。
///
/// # Errors
/// 目录创建、写入或改名失败。
pub fn save(account_dir: &Path, state: &VoiceCloneAccountState) -> std::io::Result<()> {
    std::fs::create_dir_all(account_dir)?;
    let path = state_path(account_dir);
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(state).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_per_account_and_accounts_do_not_see_each_other() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("accounts").join("acct-a");
        let b = root.path().join("accounts").join("acct-b");
        let mut state = VoiceCloneAccountState::default();
        state
            .pending_operations
            .insert("elevenlabs".into(), "op-1".into());
        state
            .setup
            .complete(super::super::surface::SetupStep::Preview);
        save(&a, &state).unwrap();
        assert_eq!(load(&a), state);
        assert_eq!(
            load(&b),
            VoiceCloneAccountState::default(),
            "换账户看不到上一个账户的向导进度"
        );
    }

    #[test]
    fn a_corrupt_file_reads_as_empty() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(state_path(root.path()), b"{not json").unwrap();
        assert_eq!(load(root.path()), VoiceCloneAccountState::default());
    }
}
