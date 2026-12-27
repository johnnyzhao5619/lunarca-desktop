//! 写进笔记的内容从笔记库带参考（ADR-026 ⑤、PRD-16-078）：笔记 AI 的自定义指令、创作的选题与脚本。
//!
//! 与对话走同一条检索、同一种材料写法。不同在产出：它要放进正文，所以不编号、不要求标出处，
//! 用了哪几篇由界面列出。翻译、校对、改写这类照原文变换的动作不带。

use super::chat::RetrievalOverrides;
use super::evidence::excerpts;
use super::knowledge::{is_zh, plain_passage, retrieve_passages, RetrievalInfoDto};
use super::memory::MemoryPurpose;
use super::AppState;
use luna_vault::Passage;

/// 正文最多拿开头多少字当检索词。
const QUERY_CHARS: usize = 300;

/// 检索词：指令常常不说主题（「补上日期」「写本周进展」），主题在笔记标题和选中的文字里。
pub(crate) fn reference_query(instruction: &str, title: &str, text: &str) -> String {
    let text: String = text.chars().take(QUERY_CHARS).collect();
    format!("{instruction}\n{title}\n{text}")
}

pub(crate) struct Reference {
    /// 带边界标记的摘录；没找到时为空。
    pub excerpts: String,
    /// 找过哪些、找到哪几篇：交给界面列出来。
    pub info: RetrievalInfoDto,
    pub memory_ids: Vec<String>,
}

/// 摘录拼成一块；没有就是空串。
pub(crate) fn reference_text(passages: &[Passage], zh: bool) -> String {
    if passages.is_empty() {
        return String::new();
    }
    let text: String = passages.iter().map(|p| plain_passage(p, zh)).collect();
    excerpts(&text)
}

/// 摘录在前、要处理的正文在后：反过来的话，隔着几千字摘录，本机小模型会丢下正文去写摘录里的事。
pub(crate) fn before_text(excerpts: &str, text: &str) -> String {
    format!("{excerpts}\n\n{text}")
}

/// 怎么用这些摘录、摘录本身、再说一遍指令：作为 Job 的背景。指令只在最开头说一次的话，隔着几千字
/// 摘录，本机小模型常把原文照抄回来。
pub(crate) fn reference_background(excerpts: &str, instruction: &str, zh: bool) -> String {
    luna_core::prompt::registry().render_for_locale(
        luna_core::PromptScope::Knowledge,
        "reference",
        zh.then_some("zh-CN"),
        &[("excerpts", excerpts), ("instruction", instruction)],
    )
}

/// 每一篇都标了「只在本机处理」才算：取自的标了、要写进的没标，写进去就跟着出去了。
fn all_local_only(vault: &luna_vault::Vault, notes: &[&str]) -> bool {
    !notes.is_empty() && notes.iter().all(|note| vault.is_local_only(note))
}

/// 按 `query` 找参考。`notes` = 内容取自、也要写进的那几篇：它们自己不算参考，`skip` 里的也不算。
/// `room` = 输入里还能放多少字，摘录至多用一半。没有实词可找、或库没打开时返回 `None`。
#[allow(clippy::too_many_arguments)]
pub(crate) async fn library_reference(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    query: &str,
    notes: &[&str],
    skip: Vec<String>,
    room: usize,
    purpose: MemoryPurpose,
    local_only: bool,
) -> Option<Reference> {
    if !luna_vault::has_content_words(query) {
        return None;
    }
    let marked = state
        .with_vault("main", |vault| Ok(all_local_only(vault, notes)))
        .ok()?;
    let overrides = RetrievalOverrides::reference_for(notes, skip, marked)
        .within(state.reference_space(notes), [].iter());
    let found = retrieve_passages(
        app,
        state,
        query,
        &[],
        u32::try_from(room).unwrap_or(u32::MAX),
        &overrides,
        purpose,
        local_only,
    )
    .await?;
    Some(Reference {
        excerpts: reference_text(&found.passages, is_zh(app)),
        info: found.info,
        memory_ids: found.memory_ids,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 简报标了、主页没标：选题要写进主页，标了的笔记就不能当参考。
    #[test]
    fn marked_notes_are_a_reference_only_when_every_note_involved_is_marked() {
        let dir = tempfile::tempdir().unwrap();
        let vault = luna_vault::Vault::open(dir.path()).unwrap();
        vault.write("主页.md", "选题").unwrap();
        vault
            .write("简报.md", "---\nluna.compute: local\n---\n简报\n")
            .unwrap();
        assert!(all_local_only(&vault, &["简报.md"]));
        assert!(!all_local_only(&vault, &["主页.md", "简报.md"]));
        assert!(!all_local_only(&vault, &[]));
    }
}
