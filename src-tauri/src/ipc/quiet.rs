//! 一篇笔记「改完了」的唯一判据：正文安静满 [`QUIET`]（TDD-06 §3.9.3）。
//!
//! 编辑器边打边存，每一存都打标签、算向量、备整理建议，等于每停顿一次就跑一遍模型。
//! 三件事从同一拍出发：安静期内的连续保存合并成最后一次，都只读最新正文。

use super::{embed, graph, ingest, AppState};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tauri::Manager;

pub(super) const QUIET: Duration = Duration::from_secs(120);

/// 逐篇的去抖槽：同一篇只认最后一次，不同篇互不作废。
#[derive(Default)]
struct Slots {
    next: AtomicU64,
    latest: Mutex<HashMap<String, u64>>,
}

impl Slots {
    fn bump(&self, note_rel: &str) -> u64 {
        let revision = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut latest) = self.latest.lock() {
            latest.insert(note_rel.to_owned(), revision);
        }
        revision
    }

    /// 这一拍仍是该篇的最后一次时取走槽位并返回 true；期间又保存过则让给后来那次。
    fn settle(&self, note_rel: &str, revision: u64) -> bool {
        let Ok(mut latest) = self.latest.lock() else {
            return false;
        };
        if latest.get(note_rel) != Some(&revision) {
            return false;
        }
        latest.remove(note_rel);
        true
    }
}

static SLOTS: LazyLock<Slots> = LazyLock::new(Slots::default);

/// 这一篇还没安静下来，到点会自己跑。
pub(super) fn is_waiting(note_rel: &str) -> bool {
    SLOTS
        .latest
        .lock()
        .is_ok_and(|latest| latest.contains_key(note_rel))
}

/// 正文写入后调用。每一步各自按正文指纹判重：只改文件头（如 AI 标签写回）到点即空转。
/// 切库后到点的旧拍作废。
pub(crate) fn schedule(app: &tauri::AppHandle, note_rel: &str) {
    let revision = SLOTS.bump(note_rel);
    let state = app.state::<AppState>();
    let generation = state.vault_generation();
    // 先记下再等：安静期里退出应用，下次开库接着打。
    graph::set_untagged(&state, note_rel, Some(0));
    let app = app.clone();
    let note_rel = note_rel.to_owned();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(QUIET).await;
        if !SLOTS.settle(&note_rel, revision)
            || !app.state::<AppState>().still_current_vault(generation)
        {
            return;
        }
        let _ = tauri::async_runtime::spawn_blocking(move || {
            graph::spawn_graph_tag_refresh(&app, &note_rel);
            embed::spawn_embed_if_configured(&app, &note_rel);
            ingest::enqueue_topic_preparations(&app, &note_rel);
        })
        .await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_save_of_each_note_settles() {
        let slots = Slots::default();
        let first = slots.bump("Notes/A.md");
        let second = slots.bump("Notes/A.md");
        let other = slots.bump("Notes/B.md");
        assert!(
            !slots.settle("Notes/A.md", first),
            "期间又保存过：让给后来那次"
        );
        assert!(slots.settle("Notes/B.md", other), "别的笔记不被作废");
        assert!(slots.settle("Notes/A.md", second));
        assert!(!slots.settle("Notes/A.md", second), "同一拍只落地一次");
    }

    /// 三件事必须从同一拍出发：谁单独挪回「每次保存」，就又是每停顿一次跑一遍模型。
    #[test]
    fn tags_vectors_and_topics_share_one_quiet_period() {
        let source = crate::ipc::source_without_tests(include_str!("quiet.rs"));
        let schedule = source
            .split("pub(crate) fn schedule(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("找得到 schedule");
        let sleep = schedule.find("sleep(QUIET)").expect("先等安静");
        for step in [
            "graph::spawn_graph_tag_refresh(",
            "embed::spawn_embed_if_configured(",
            "ingest::enqueue_topic_preparations(",
        ] {
            assert!(schedule.find(step).expect(step) > sleep, "{step}");
        }
        let notes = crate::ipc::source_without_tests(include_str!("notes.rs"));
        for direct in ["spawn_graph_tag_refresh(", "spawn_embed_if_configured("] {
            assert!(!notes.contains(direct), "保存路径绕过了安静期：{direct}");
        }
    }
}
