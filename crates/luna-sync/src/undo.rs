//! 撤回一次自动合并（ADR-148 ②）。只动本机文件，不联网；改动随下一轮照常同步。

use luna_sync_core::hashing::ContentHash;
use luna_sync_core::naming::{conflict_copy_path, CONFLICT_COPY_ATTEMPTS};
use uuid::Uuid;

use crate::engine::{OnDemand, SyncAbort};
use crate::ports::{Expect, LocalVault, WriteOutcome};
use crate::state::{AutoMerge, SyncState};

/// 此刻还撤得回的自动合并（新的在前），`path` 是笔记现在的位置。合并之后又改过、或笔记不在了的
/// 不算：撤回会盖掉后来写的东西，那两份原文在版本历史里。
pub fn undoable_merges(
    local: &dyn LocalVault,
    state: &SyncState,
) -> Result<Vec<AutoMerge>, SyncAbort> {
    let mut out = Vec::new();
    for merge in state.merges()? {
        let base = state.base(merge.file_id)?.map(|base| base.path);
        let unchanged = |path: &String| {
            local
                .open(path)
                .ok()
                .and_then(|reader| ContentHash::of_reader(reader).ok())
                .is_some_and(|hash| hash.as_str() == merge.merged)
        };
        if let Some(path) = base.into_iter().chain([merge.path.clone()]).find(unchanged) {
            out.push(AutoMerge { path, ..merge });
        }
    }
    Ok(out)
}

/// 本机那份写回原处，另一台设备那份另存为冲突副本。
pub fn undo_merge(
    local: &dyn LocalVault,
    state: &SyncState,
    file_id: Uuid,
    label: &str,
    today: &str,
) -> Result<OnDemand, SyncAbort> {
    let Some(merge) = undoable_merges(local, state)?
        .into_iter()
        .find(|merge| merge.file_id == file_id)
    else {
        return Ok(OnDemand::Changed);
    };
    let ours = local.read_pinned(&merge.ours)?;
    let theirs = local.read_pinned(&merge.theirs)?;
    // 先落副本再换正文：断在中间时三份都还在。
    let mut copy = None;
    for attempt in 1..=CONFLICT_COPY_ATTEMPTS {
        let path = conflict_copy_path(&merge.path, label, today, attempt);
        if local.write_if(&path, &theirs, &Expect::Absent)? == WriteOutcome::Done {
            copy = Some(path);
            break;
        }
    }
    let Some(copy) = copy else {
        return Ok(OnDemand::Failed);
    };
    let expect = Expect::Hash(merge.merged);
    if local.write_if(&merge.path, &ours, &expect)? == WriteOutcome::Changed {
        local.delete_if(&copy, &merge.theirs)?;
        return Ok(OnDemand::Changed);
    }
    state.forget_merge(file_id)?;
    let in_use = state.pins_in_use()?;
    for pin in [merge.ours, merge.theirs] {
        if !in_use.contains(&pin) {
            let _ = local.unpin(&pin);
        }
    }
    Ok(OnDemand::Done)
}
