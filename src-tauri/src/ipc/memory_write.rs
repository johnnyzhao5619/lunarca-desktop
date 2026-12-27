//! 记忆写入（ADR-185 ②③⑦，TDD-06 §3.10.3）：「记住 / 忘掉」先预览、确认才写，历史里的条目一键恢复。
//!
//! 页面只经 `Vault::write_if_current` 改写：预览时的整文件指纹不符就不写（`Stale`），写前留版本
//! 快照、原子写、同事务重索引——不另造撤销栈。规整走单一 AI 主干（`Summarize` + 忠实指令，
//! 与体检判定同一做法，不新增 `JobKind`），结果在这里解析成 `MemoryItem{section, text}`。
//!
//! 脱敏：日志只记动作、结果码与条数；条目正文、原话与它们的出处一律不进日志。

use super::memory::{item_dto, quote_in_user_turn, MemoryItemDto};
use super::*;
use luna_core::{Job, JobEvent, JobKind, JobOrigin, ResultPayload, SummaryStyle, TextRef};
use luna_sync_core::hashing::ContentHash;
use luna_vault::memory::{self, MemoryItem, MemorySection, MemorySource};
use serde::{Deserialize, Serialize};
use specta::Type;

/// 规整只回一行 JSON；留足余量给会先想一会儿的本机模型。
const NORMALIZE_OUTPUT_TOKENS: u32 = 512;

/// 「记住」能写进的三节（历史只经「忘掉」进入）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MemorySectionDto {
    Preference,
    About,
    People,
}

impl From<MemorySectionDto> for MemorySection {
    fn from(section: MemorySectionDto) -> Self {
        match section {
            MemorySectionDto::Preference => Self::Preference,
            MemorySectionDto::About => Self::About,
            MemorySectionDto::People => Self::People,
        }
    }
}

/// 原话所在的对话笔记。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub(crate) struct MemorySourceDto {
    pub path: String,
    pub title: String,
}

/// 「记住」的预览卡（PRD-16-069）：节与整句可改，确认时原样回传。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub(crate) struct MemoryRememberPreviewDto {
    pub section: MemorySectionDto,
    /// 规整后的整句。
    pub text: String,
    /// 用户原话。
    pub original: String,
    /// 原话所在的对话笔记；输入框「记住：」的原话不在任何笔记里，为空。
    pub source: Option<MemorySourceDto>,
    /// 预览时记忆页的整文件指纹；页面还不存在为空。
    pub fingerprint: Option<String>,
    /// 每轮常驻带上的节；卡上所选的节不在其中时提示「只在相关时被查到」。
    pub resident_sections: Vec<MemorySectionDto>,
}

/// 「忘掉」的预览卡（PRD-16-070）：列出可忘掉的条目让用户勾选。
#[derive(Debug, Clone, Serialize, Type)]
pub(crate) struct MemoryForgetPreviewDto {
    /// 匹配到的生效条目。
    pub items: Vec<MemoryItemDto>,
    /// 关键词也命中的历史条目（可直接恢复）。
    pub history: Vec<MemoryItemDto>,
    pub fingerprint: Option<String>,
}

/// 「合并」的预览卡（ADR-185 ⑩ D4，PRD-16-076）：初始句是较新确认的那条原文，用户在卡上改。
#[derive(Debug, Clone, Serialize, Type)]
pub(crate) struct MemoryMergePreviewDto {
    /// 要合并的生效条目（找不到的不列）。
    pub items: Vec<MemoryItemDto>,
    pub text: String,
    pub fingerprint: Option<String>,
}

/// 「拆成一页」的预览卡（ADR-185 ⑩ D6，PRD-16-077）：列出可搬走的条目让用户勾选。
#[derive(Debug, Clone, Serialize, Type)]
pub(crate) struct MemorySplitPreviewDto {
    pub name: String,
    /// 页面建在哪个空间（ADR-195 ⑧）；确认时原样带回。
    pub space: Option<String>,
    /// 「人与项目」里正文含名称的生效条目（只是名称本身的那条不列）。
    pub items: Vec<MemoryItemDto>,
    /// 这个名称已拆出的实体页：非空时确认即追加到这一页。
    pub target_path: Option<String>,
    pub fingerprint: Option<String>,
}

/// 一次写入的结果。
#[derive(Debug, Clone, Serialize, Type)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub(crate) enum MemoryWriteOutcomeDto {
    /// 已写入；`items` 是这次写进或移动的条目（忘掉时为它们在历史里的新位置）。
    Saved {
        page_path: String,
        items: Vec<MemoryItemDto>,
    },
    /// 预览之后页面被改过、删掉或新出现了：一个字节不写，请重新预览。
    Stale,
}

impl MemoryWriteOutcomeDto {
    fn code(&self) -> &'static str {
        match self {
            Self::Saved { .. } => "saved",
            Self::Stale => "stale",
        }
    }
}

/// 对话输入框里的记忆指令（PRD-16-069/070）。前端不判断，由这里在提交入口识别。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MemoryCommand<'a> {
    Remember(&'a str),
    Forget(&'a str),
    /// 「拆成一页：名称」（ADR-185 ⑩ D6）。
    Split(&'a str),
}

pub(crate) fn memory_command(message: &str) -> Option<MemoryCommand<'_>> {
    const REMEMBER: [&str; 3] = ["记住：", "记住:", "remember:"];
    const FORGET: [&str; 3] = ["忘掉：", "忘掉:", "forget:"];
    const SPLIT: [&str; 3] = ["拆成一页：", "拆成一页:", "split:"];
    let message = message.trim_start();
    let strip = |prefixes: [&str; 3]| {
        prefixes.into_iter().find_map(|prefix| {
            let head = message.get(..prefix.len())?;
            head.eq_ignore_ascii_case(prefix)
                .then(|| message[prefix.len()..].trim())
                .filter(|rest| !rest.is_empty())
        })
    };
    strip(REMEMBER)
        .map(MemoryCommand::Remember)
        .or_else(|| strip(FORGET).map(MemoryCommand::Forget))
        .or_else(|| strip(SPLIT).map(MemoryCommand::Split))
}

/// 记忆指令被拒的原因（随 `ChatEvent::MemoryRefused` 下发，前端按它出说明卡）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MemoryRefusalDto {
    /// 临时对话不读不写记忆。
    Temporary,
}

/// 对话提交入口怎么处置这条消息：不是记忆指令 → `None`（照常对话）；临时对话不读不写记忆
/// （ADR-185 ③④）→ 拒绝，不出预览、也不当普通消息发给模型；其余照常执行指令。
pub(crate) fn memory_route(
    message: &str,
    persist: bool,
) -> Option<Result<MemoryCommand<'_>, MemoryRefusalDto>> {
    let command = memory_command(message)?;
    Some(if persist {
        Ok(command)
    } else {
        Err(MemoryRefusalDto::Temporary)
    })
}

/// 在对话提交入口执行记忆指令：出预览卡，不进入普通对话。`space` = 这段对话在哪个空间里找。
pub(crate) async fn run_memory_command(
    app: &tauri::AppHandle,
    state: &AppState,
    command: MemoryCommand<'_>,
    space: Option<String>,
    on_event: &tauri::ipc::Channel<ChatEvent>,
) -> Result<(), String> {
    let event = match command {
        MemoryCommand::Remember(original) => {
            ChatEvent::MemoryRemember(preview_remember(app, state, original, None).await?)
        }
        MemoryCommand::Forget(query) => {
            ChatEvent::MemoryForget(preview_forget(state, None, Some(query))?)
        }
        MemoryCommand::Split(name) => ChatEvent::MemorySplit(preview_split(state, name, space)?),
    };
    let _ = on_event.send(event);
    Ok(())
}

/// 「关于我」那篇笔记的路径，供设置页打开；还没有就建一篇空的（与第一次「记住」建的是同一页）。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_open_page(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    let zh = super::knowledge::is_zh(&app);
    let dir = knowledge_product_dir(&state.settings_snapshot());
    let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
    let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
    if let Some(rel) = vault.memory_pages().map_err(vault_err)?.into_iter().next() {
        return Ok(rel);
    }
    let rel = super::distill::unique_note_path_in(vault, &dir, MemorySection::About.heading(zh));
    vault
        .write(&rel, &memory::new_memory_page(zh))
        .map_err(vault_err)?;
    Ok(rel)
}

/// 「记住这条」：对话里用户自己的一条消息（PRD-16-069）。AI 回答与临时对话由 Rust 拒绝。
#[tauri::command]
#[specta::specta]
pub(crate) async fn memory_preview_remember(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    scope: ChatScope,
    message_index: u32,
) -> Result<MemoryRememberPreviewDto, String> {
    let (note_path, original) = user_turn_for_memory(&app, &state, scope, message_index).await?;
    let source = MemorySourceDto {
        title: note_stem(&note_path),
        path: note_path,
    };
    preview_remember(&app, &state, &original, Some(source)).await
}

/// 确认「记住」：校验出处是用户那一轮原话（ADR-185 ③）后按指纹写入。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_remember_apply(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    preview: MemoryRememberPreviewDto,
) -> Result<MemoryWriteOutcomeDto, String> {
    let text = one_line(&preview.text);
    if text.is_empty() {
        return Err(coded_error(&app, "MEMORY_EMPTY", "memory-empty"));
    }
    let zh = super::knowledge::is_zh(&app);
    let section = MemorySection::from(preview.section);
    let id = uuid::Uuid::now_v7().to_string();
    let dir = knowledge_product_dir(&state.settings_snapshot());
    let outcome = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        if let Some(source) = &preview.source {
            let archived = vault.read(&source.path).ok().filter(|doc| {
                doc.meta.note_type == luna_vault::NoteType::Chat
                    && quote_in_user_turn(&doc.content, &doc.path, &preview.original)
            });
            if archived.is_none() {
                return Err(coded_error(
                    &app,
                    "MEMORY_QUOTE_NOT_USER",
                    "memory-quote-not-user",
                ));
            }
        }
        let source = preview.source.as_ref().map(|source| MemorySource {
            path: &source.path,
            title: &source.title,
            quote: Some(&preview.original),
        });
        let local_only = source.is_some_and(|source| vault.is_local_only(source.path));
        let page = vault.memory_pages().map_err(vault_err)?.into_iter().next();
        match (page, preview.fingerprint.as_deref()) {
            (Some(rel), Some(fingerprint)) => {
                let content = vault.read(&rel).map_err(vault_err)?.content;
                let next = memory::remember(&rel, &content, section, &text, source, &id, zh);
                let next = keep_local(&rel, next, &id, local_only);
                if vault
                    .write_if_current(&rel, fingerprint, &next)
                    .map_err(vault_err)?
                {
                    saved(rel, &next, &[id])
                } else {
                    MemoryWriteOutcomeDto::Stale
                }
            }
            (None, None) => {
                let rel = super::distill::unique_note_path_in(
                    vault,
                    &dir,
                    MemorySection::About.heading(zh),
                );
                let next = memory::remember(
                    &rel,
                    &memory::new_memory_page(zh),
                    section,
                    &text,
                    source,
                    &id,
                    zh,
                );
                let next = keep_local(&rel, next, &id, local_only);
                vault.write(&rel, &next).map_err(vault_err)?;
                saved(rel, &next, &[id])
            }
            _ => MemoryWriteOutcomeDto::Stale,
        }
    };
    finish(&app, "remember", outcome)
}

/// 「忘掉」的候选：按条目 id（透明行条目旁），或按关键词（输入框「忘掉：」）。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_preview_forget(
    state: tauri::State<'_, AppState>,
    id: Option<String>,
    query: Option<String>,
) -> Result<MemoryForgetPreviewDto, String> {
    preview_forget(&state, id.as_deref(), query.as_deref())
}

/// 确认「忘掉」：把勾选的条目移进历史（ADR-185 ⑦）。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_forget_apply(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    ids: Vec<String>,
    fingerprint: String,
) -> Result<MemoryWriteOutcomeDto, String> {
    let zh = super::knowledge::is_zh(&app);
    let outcome = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        match vault.memory_pages().map_err(vault_err)?.into_iter().next() {
            None => MemoryWriteOutcomeDto::Stale,
            Some(rel) => {
                let content = vault.read(&rel).map_err(vault_err)?.content;
                let now = chrono::Local::now().fixed_offset();
                match memory::forget(&content, &ids, now, zh) {
                    Some((next, moved))
                        if vault
                            .write_if_current(&rel, &fingerprint, &next)
                            .map_err(vault_err)? =>
                    {
                        saved(rel, &next, &moved)
                    }
                    _ => MemoryWriteOutcomeDto::Stale,
                }
            }
        }
    };
    finish(&app, "forget", outcome)
}

/// 长期没用到的常驻条目一键移到「人与项目」（ADR-185 ⑬ 体检建议）：原样搬、只在相关时被检到。
/// 与 [`memory_restore`] 同形：持锁读页、按读到的指纹条件写，页面在这之间被改过就不写。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_move_to_people(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<MemoryWriteOutcomeDto, String> {
    let zh = super::knowledge::is_zh(&app);
    let outcome = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        match vault.memory_pages().map_err(vault_err)?.into_iter().next() {
            None => MemoryWriteOutcomeDto::Stale,
            Some(rel) => {
                let content = vault.read(&rel).map_err(vault_err)?.content;
                let fingerprint = fingerprint_of(&content);
                match memory::move_to_section(&content, &id, memory::MemorySection::People, zh) {
                    Some(next)
                        if vault
                            .write_if_current(&rel, &fingerprint, &next)
                            .map_err(vault_err)? =>
                    {
                        saved(rel, &next, &[id])
                    }
                    _ => MemoryWriteOutcomeDto::Stale,
                }
            }
        }
    };
    finish(&app, "move", outcome)
}

/// 「合并」预览：列出要合并的条目，初始句取较新确认的那条原文——不让模型改写用户的话。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_preview_merge(
    state: tauri::State<'_, AppState>,
    ids: Vec<String>,
) -> Result<MemoryMergePreviewDto, String> {
    let rows = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        vault.memory_items().map_err(vault_err)?
    };
    let picked: Vec<&memory::MemoryRow> = rows
        .iter()
        .filter(|row| ids.contains(&row.id) && row.section != MemorySection::History)
        .collect();
    let text = picked
        .iter()
        .max_by_key(|row| row.confirmed_ms)
        .map(|row| row.text.clone())
        .unwrap_or_default();
    Ok(MemoryMergePreviewDto {
        items: picked.into_iter().map(item_dto).collect(),
        text,
        fingerprint: current_fingerprint(&state)?,
    })
}

/// 确认「合并」：新句写进那一节（不带原话），被合并的条目移进历史、可恢复（ADR-185 ⑩ D4）。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_merge_apply(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    ids: Vec<String>,
    text: String,
    fingerprint: String,
) -> Result<MemoryWriteOutcomeDto, String> {
    let text = one_line(&text);
    if text.is_empty() {
        return Err(coded_error(&app, "MEMORY_EMPTY", "memory-empty"));
    }
    let zh = super::knowledge::is_zh(&app);
    let id = uuid::Uuid::now_v7().to_string();
    let outcome = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        match vault.memory_pages().map_err(vault_err)?.into_iter().next() {
            None => MemoryWriteOutcomeDto::Stale,
            Some(rel) => {
                let content = vault.read(&rel).map_err(vault_err)?.content;
                let content = marked_by_source(vault, &rel, content, &ids).map_err(vault_err)?;
                let now = chrono::Local::now().fixed_offset();
                let spaces = vault.spaces().map_err(vault_err)?;
                match memory::merge(&spaces, &rel, &content, &ids, &text, &id, now, zh) {
                    Some((next, _))
                        if vault
                            .write_if_current(&rel, &fingerprint, &next)
                            .map_err(vault_err)? =>
                    {
                        saved(rel, &next, &[id])
                    }
                    _ => MemoryWriteOutcomeDto::Stale,
                }
            }
        }
    };
    finish(&app, "merge", outcome)
}

/// 历史里的一条一键回到原节（PRD-16-070）。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_restore(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<MemoryWriteOutcomeDto, String> {
    let zh = super::knowledge::is_zh(&app);
    let outcome = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        match vault.memory_pages().map_err(vault_err)?.into_iter().next() {
            None => MemoryWriteOutcomeDto::Stale,
            Some(rel) => {
                let content = vault.read(&rel).map_err(vault_err)?.content;
                let fingerprint = fingerprint_of(&content);
                match memory::restore(&content, &id, zh) {
                    Some(next)
                        if vault
                            .write_if_current(&rel, &fingerprint, &next)
                            .map_err(vault_err)? =>
                    {
                        saved(rel, &next, &[id])
                    }
                    _ => MemoryWriteOutcomeDto::Stale,
                }
            }
        }
    };
    finish(&app, "restore", outcome)
}

/// 新条目 `id` 来自只在本机处理的内容：给它盖上标记，出处删了也还认得（ADR-042 ①）。
fn keep_local(rel: &str, page: String, id: &str, local_only: bool) -> String {
    local_only
        .then(|| memory::mark_local_only(rel, &page, |item| item.id == id))
        .flatten()
        .unwrap_or(page)
}

/// 合并前先把 `ids` 里出处只在本机处理的几条盖上标记：合并后的新句没有出处，靠标记传下去。
fn marked_by_source(
    vault: &luna_vault::Vault,
    rel: &str,
    page: String,
    ids: &[String],
) -> luna_vault::Result<String> {
    let kept = vault.local_only_paths()?;
    Ok(memory::mark_local_only(rel, &page, |item| {
        ids.contains(&item.id)
            && item
                .source_path
                .as_ref()
                .is_some_and(|source| kept.contains(source))
    })
    .unwrap_or(page))
}

async fn preview_remember(
    app: &tauri::AppHandle,
    state: &AppState,
    original: &str,
    source: Option<MemorySourceDto>,
) -> Result<MemoryRememberPreviewDto, String> {
    let fingerprint = current_fingerprint(state)?;
    // 原话来自一段归档对话时，那篇对话只在本机处理，规整也一样。
    let from: Vec<&str> = source.iter().map(|source| source.path.as_str()).collect();
    let local_only = super::routed_locally(state, &from);
    let (section, text) = normalize(app, state, original, local_only).await;
    Ok(MemoryRememberPreviewDto {
        section,
        text,
        original: original.trim().to_owned(),
        source,
        fingerprint,
        resident_sections: resident_sections(),
    })
}

fn resident_sections() -> Vec<MemorySectionDto> {
    [
        MemorySectionDto::Preference,
        MemorySectionDto::About,
        MemorySectionDto::People,
    ]
    .into_iter()
    .filter(|section| MemorySection::from(*section).is_resident())
    .collect()
}

fn preview_forget(
    state: &AppState,
    id: Option<&str>,
    query: Option<&str>,
) -> Result<MemoryForgetPreviewDto, String> {
    let rows = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        vault.memory_items().map_err(vault_err)?
    };
    let hits: Vec<&memory::MemoryRow> = match (id, query) {
        (Some(id), _) => rows
            .iter()
            .filter(|row| row.id == id && row.section != MemorySection::History)
            .collect(),
        (None, Some(query)) => memory::match_items(&rows, query),
        (None, None) => Vec::new(),
    };
    let (history, items): (Vec<_>, Vec<_>) = hits
        .into_iter()
        .partition(|row| row.section == MemorySection::History);
    Ok(MemoryForgetPreviewDto {
        items: items.into_iter().map(item_dto).collect(),
        history: history.into_iter().map(item_dto).collect(),
        fingerprint: current_fingerprint(state)?,
    })
}

fn preview_split(
    state: &AppState,
    name: &str,
    space: Option<String>,
) -> Result<MemorySplitPreviewDto, String> {
    let name = one_line(name);
    let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
    let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
    let Some(rel) = vault.memory_pages().map_err(vault_err)?.into_iter().next() else {
        return Ok(MemorySplitPreviewDto {
            name,
            space,
            items: Vec::new(),
            target_path: None,
            fingerprint: None,
        });
    };
    let content = vault.read(&rel).map_err(vault_err)?.content;
    let spaces = vault.spaces().map_err(vault_err)?;
    let plan = split_plan(vault, &spaces, &rel, &content, &name, space);
    Ok(MemorySplitPreviewDto {
        name,
        space: plan.space,
        items: plan.items.iter().map(item_of).collect(),
        target_path: plan.target,
        fingerprint: Some(fingerprint_of(&content)),
    })
}

/// 「拆成一页」的候选与目标（ADR-185 ⑩ D6）：「人与项目」里正文含名称的生效条目（正文只是名称
/// 本身的不算），以及这个名称已拆出的实体页——正文恰为名称、出处是仍在的实体页的那条名称条目所指。
///
/// 限定在 `space` 里时，别的空间的条目不列、页面归那个空间；是整个库时全列，条目的出处都在同一个
/// 空间才归那里（ADR-195 ⑧）。只认同一处的实体页。
fn split_plan(
    vault: &luna_vault::Vault,
    spaces: &[String],
    rel: &str,
    content: &str,
    name: &str,
    space: Option<String>,
) -> SplitPlan {
    let is_name = |item: &MemoryItem| item.text.to_lowercase() == name.to_lowercase();
    let (names, items): (Vec<MemoryItem>, Vec<MemoryItem>) =
        memory::parse_memory_page(rel, content)
            .items
            .into_iter()
            .filter(|item| item.section == MemorySection::People)
            .partition(is_name);
    let items: Vec<MemoryItem> = items
        .into_iter()
        .filter(|item| memory::text_matches(&item.text, name))
        .filter(|item| {
            let source = item.source_path.as_deref();
            !space
                .as_deref()
                .is_some_and(|here| luna_vault::is_from_elsewhere(spaces, source, here))
        })
        .collect();
    let home_of = |item: &MemoryItem| luna_vault::space_of(spaces, item.source_path.as_deref()?);
    let space = space.or_else(|| {
        let first = home_of(items.first()?)?;
        let all = items.iter().all(|item| home_of(item) == Some(first));
        all.then(|| first.to_owned())
    });
    let target = names.into_iter().find_map(|item| {
        item.source_path.filter(|path| {
            luna_vault::space_of(spaces, path) == space.as_deref()
                && vault
                    .read(path)
                    .is_ok_and(|doc| memory::is_entity_page(&doc.meta))
        })
    });
    SplitPlan {
        space,
        items,
        target,
    }
}

struct SplitPlan {
    /// 页面归哪个空间；`None` = 不在任何空间。
    space: Option<String>,
    items: Vec<MemoryItem>,
    /// 已拆出的实体页。
    target: Option<String>,
}

/// 确认「拆成一页」（ADR-185 ⑩ D6）：勾选的条目原样搬进实体页（没有就在记忆页所在目录新建，
/// 归某个空间的建在那个空间里），记忆页按指纹改写。
#[tauri::command]
#[specta::specta]
pub(crate) fn memory_split_apply(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    name: String,
    space: Option<String>,
    ids: Vec<String>,
    fingerprint: String,
) -> Result<MemoryWriteOutcomeDto, String> {
    let zh = super::knowledge::is_zh(&app);
    let settings = state.settings_snapshot();
    let applied = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        let name = one_line(&name);
        split_apply_in(vault, &settings, &name, space, &ids, &fingerprint, zh).map_err(vault_err)?
    };
    let outcome = match applied {
        SplitApplied::Saved {
            memory_rel,
            entity_rel,
            items,
        } => {
            emit_vault_changed(&app, &memory_rel, false);
            MemoryWriteOutcomeDto::Saved {
                page_path: entity_rel,
                items,
            }
        }
        SplitApplied::Stale => MemoryWriteOutcomeDto::Stale,
        SplitApplied::BadName => {
            return Err(coded_error(&app, "MEMORY_SPLIT_NAME", "memory-split-name"));
        }
    };
    finish(&app, "split", outcome)
}

#[derive(Debug)]
enum SplitApplied {
    Saved {
        memory_rel: String,
        entity_rel: String,
        items: Vec<MemoryItemDto>,
    },
    /// 指纹不符、勾选的条目已不是候选：一个字节不写。
    Stale,
    /// 名称做不成文件名（新建时）。
    BadName,
}

/// 先写实体页、再按指纹写记忆页；后一步不符时撤回前一步（新建的删掉、追加的写回原文）。
fn split_apply_in(
    vault: &luna_vault::Vault,
    settings: &luna_config::Settings,
    name: &str,
    space: Option<String>,
    ids: &[String],
    fingerprint: &str,
    zh: bool,
) -> luna_vault::Result<SplitApplied> {
    let Some(rel) = vault.memory_pages()?.into_iter().next() else {
        return Ok(SplitApplied::Stale);
    };
    let content = vault.read(&rel)?.content;
    if fingerprint_of(&content) != fingerprint {
        return Ok(SplitApplied::Stale);
    }
    let spaces = vault.spaces()?;
    let plan = split_plan(vault, &spaces, &rel, &content, name, space.clone());
    // 预览之后空间改了名、取消了，或条目换了地方：重新预览。
    if plan.space != space || space.is_some_and(|space| !spaces.contains(&space)) {
        return Ok(SplitApplied::Stale);
    }
    let (candidates, target) = (plan.items, plan.target);
    let items: Vec<MemoryItemDto> = candidates
        .iter()
        .filter(|item| ids.contains(&item.id))
        .map(item_of)
        .collect();
    let distinct: std::collections::HashSet<&String> = ids.iter().collect();
    if items.is_empty() || items.len() != distinct.len() {
        return Ok(SplitApplied::Stale);
    }
    let (entity_rel, before) = match target {
        Some(path) => {
            let old = vault.read(&path)?.content;
            (path, Some(old))
        }
        None => {
            let Some(stem) = luna_sync_core::naming::sanitized_file_stem(name) else {
                return Ok(SplitApplied::BadName);
            };
            let space = plan.space.as_deref();
            let dir = if luna_vault::space_of(&spaces, &rel) == space {
                rel.rsplit_once('/').map_or("", |(dir, _)| dir).to_owned()
            } else {
                super::spaces::knowledge_dir_in(settings, &spaces, space)
            };
            (
                super::distill::unique_note_path_in(vault, &dir, &stem),
                None,
            )
        }
    };
    let link_id = uuid::Uuid::now_v7().to_string();
    let link = before.is_none().then(|| memory::EntityLink {
        name,
        path: &entity_rel,
        id: &link_id,
    });
    let Some((next, moved)) = memory::split_out(&rel, &content, ids, link, zh) else {
        return Ok(SplitApplied::Stale);
    };
    // 搬来的出处链接是相对记忆页写的；实体页被挪到别处时改写成从它出发。
    let moved = luna_vault::embed::rebase_links(&moved, &rel, &entity_rel);
    let entity = before.as_deref().map_or_else(
        || memory::new_entity_page(name, &moved),
        |old| memory::append_to_entity_page(old, &moved),
    );
    // 条目出自只在本机处理的笔记：实体页也带上标记，源笔记删了也还认得（ADR-042 ①）。
    let local_only = candidates
        .iter()
        .filter(|item| ids.contains(&item.id))
        .any(|item| {
            item.local_only
                || item
                    .source_path
                    .as_deref()
                    .is_some_and(|source| vault.is_local_only(source))
        });
    let entity = if local_only {
        let mut meta = luna_vault::read_luna(&entity);
        meta.compute_raw = Some(luna_vault::COMPUTE_LOCAL.to_owned());
        luna_vault::update_luna(&entity, &meta)?
    } else {
        entity
    };
    if write_split(
        vault,
        &rel,
        fingerprint,
        &next,
        &entity_rel,
        &entity,
        before.as_deref(),
    )? {
        return Ok(SplitApplied::Saved {
            memory_rel: rel,
            entity_rel,
            items,
        });
    }
    Ok(SplitApplied::Stale)
}

/// 先写实体页、再按指纹写记忆页；记忆页已被改动时撤回实体页（新建的删掉、追加的写回原文），
/// 返回是否写成。
fn write_split(
    vault: &luna_vault::Vault,
    memory_rel: &str,
    fingerprint: &str,
    memory_next: &str,
    entity_rel: &str,
    entity: &str,
    entity_before: Option<&str>,
) -> luna_vault::Result<bool> {
    vault.write(entity_rel, entity)?;
    if vault.write_if_current(memory_rel, fingerprint, memory_next)? {
        return Ok(true);
    }
    match entity_before {
        Some(old) => vault.write(entity_rel, old)?,
        None => {
            vault.delete(entity_rel, luna_vault::DeleteMode::Permanent)?;
        }
    }
    Ok(false)
}

/// 生效记忆页的整文件指纹（与 `Vault::write_if_current` 的核对同一口径）。
fn current_fingerprint(state: &AppState) -> Result<Option<String>, String> {
    let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
    let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
    let Some(rel) = vault.memory_pages().map_err(vault_err)?.into_iter().next() else {
        return Ok(None);
    };
    Ok(Some(fingerprint_of(
        &vault.read(&rel).map_err(vault_err)?.content,
    )))
}

fn fingerprint_of(content: &str) -> String {
    ContentHash::of(content.as_bytes()).as_str().to_owned()
}

/// 把原话规整成一条记忆。模型不可用或答非所问时退回原话（节归「关于我」）：预览卡里节与整句
/// 都能改，用户不必因为规整失败而记不住一句话。
async fn normalize(
    app: &tauri::AppHandle,
    state: &AppState,
    original: &str,
    local_only: bool,
) -> (MemorySectionDto, String) {
    let fallback = (MemorySectionDto::About, one_line(original));
    let zh = super::knowledge::is_zh(app);
    let mut job = Job::new(
        JobKind::Summarize {
            text: TextRef::Inline(original.to_owned()),
            style: SummaryStyle::Faithful,
            instruction: Some(luna_core::prompt::registry().instruction_for_locale(
                luna_core::PromptScope::Knowledge,
                "memory_normalize",
                if zh { Some("zh-CN") } else { None },
                &[],
            )),
        },
        JobOrigin::Chat,
    );
    job.routing.local_only = local_only;
    job.options.output_budget = Some(NORMALIZE_OUTPUT_TOKENS);
    let mut handle = state.queue.submit(job);
    while let Some(event) = handle.recv().await {
        match event {
            JobEvent::Finished(result) => {
                let text = match result.payload {
                    ResultPayload::Text(text) => text,
                    ResultPayload::Chat(message) => message.content,
                    ResultPayload::Segments(_) | ResultPayload::Embeddings(_) => String::new(),
                };
                return parse_normalized(&text).unwrap_or_else(|| {
                    eprintln!("[memory] normalize result=unparsed");
                    fallback
                });
            }
            JobEvent::Failed(err) => {
                eprintln!("[memory] normalize result=failed code={}", err.code());
                return fallback;
            }
            JobEvent::Cancelled => return fallback,
            _ => {}
        }
    }
    fallback
}

/// 模型回的 `{"section": …, "text": …}`（容忍围栏、思考块与前后废话）。
fn parse_normalized(raw: &str) -> Option<(MemorySectionDto, String)> {
    #[derive(Deserialize)]
    struct Normalized {
        section: MemorySectionDto,
        text: String,
    }
    let cleaned = super::graph::strip_think_blocks(raw);
    let json = &cleaned[cleaned.find('{')?..=cleaned.rfind('}')?];
    let parsed: Normalized = serde_json::from_str(json).ok()?;
    let text = one_line(&parsed.text);
    (!text.is_empty()).then_some((parsed.section, text))
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn note_stem(path: &str) -> String {
    std::path::Path::new(path).file_stem().map_or_else(
        || path.to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    )
}

/// 写入成功：回读新页面里这几条，供回执显示与恢复。
fn saved(page_path: String, content: &str, ids: &[String]) -> MemoryWriteOutcomeDto {
    let parsed = memory::parse_memory_page(&page_path, content);
    let items = ids
        .iter()
        .filter_map(|id| parsed.items.iter().find(|item| &item.id == id))
        .map(item_of)
        .collect();
    MemoryWriteOutcomeDto::Saved { page_path, items }
}

fn item_of(item: &MemoryItem) -> MemoryItemDto {
    MemoryItemDto {
        id: item.id.clone(),
        section: item.section.key().to_owned(),
        text: item.text.clone(),
        source_path: item.source_path.clone(),
        handwritten: memory::is_handwritten_id(&item.id),
        evidence: None,
    }
}

fn finish(
    app: &tauri::AppHandle,
    action: &'static str,
    outcome: MemoryWriteOutcomeDto,
) -> Result<MemoryWriteOutcomeDto, String> {
    let count = match &outcome {
        MemoryWriteOutcomeDto::Saved { page_path, items } => {
            emit_vault_changed(app, page_path, false);
            items.len()
        }
        MemoryWriteOutcomeDto::Stale => 0,
    };
    eprintln!("[memory] {action} result={} items={count}", outcome.code());
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_is_the_only_writable_section_that_is_not_resident() {
        assert_eq!(
            resident_sections(),
            vec![MemorySectionDto::Preference, MemorySectionDto::About]
        );
    }

    /// 脱敏（PRD-16-073）：本模块每条日志只插值动作、结果码与条数，条目正文与原话无从进日志。
    #[test]
    fn logs_carry_only_actions_codes_and_counts() {
        let source = include_str!("memory_write.rs");
        let body = source.split("#[cfg(test)]").next().unwrap();
        let logs: Vec<&str> = body.lines().filter(|l| l.contains("eprintln!(")).collect();
        assert!(logs.len() >= 3);
        for line in logs {
            let format = line.split('"').nth(1).unwrap();
            assert!(format.starts_with("[memory] "), "{line}");
            for hole in format.split('{').skip(1) {
                let name = hole.split('}').next().unwrap();
                assert!(["", "action", "count"].contains(&name), "{line}");
            }
            let args = line.rsplit_once("\",").map_or("", |(_, rest)| rest);
            for arg in args.trim().trim_end_matches(");").split(',').map(str::trim) {
                assert!(
                    ["", "outcome.code()", "err.code()"].contains(&arg),
                    "{line}"
                );
            }
        }
    }

    /// 临时对话里的记忆指令一律拦下（ADR-185 ③④），不当普通消息；普通消息两边都照常。
    #[test]
    fn temporary_chats_refuse_memory_commands() {
        assert_eq!(
            memory_route("记住：回复用中文", true),
            Some(Ok(MemoryCommand::Remember("回复用中文")))
        );
        assert_eq!(
            memory_route("记住：回复用中文", false),
            Some(Err(MemoryRefusalDto::Temporary))
        );
        assert_eq!(
            memory_route("forget: 北极星", false),
            Some(Err(MemoryRefusalDto::Temporary))
        );
        assert_eq!(
            memory_route("拆成一页：苏蔓", false),
            Some(Err(MemoryRefusalDto::Temporary))
        );
        assert_eq!(memory_route("今天天气怎样", false), None);
        assert_eq!(memory_route("今天天气怎样", true), None);
    }

    #[test]
    fn prefixes_turn_into_memory_commands_only_with_content() {
        assert_eq!(
            memory_command("  记住：回复用中文 "),
            Some(MemoryCommand::Remember("回复用中文"))
        );
        assert_eq!(
            memory_command("Remember: reply in English"),
            Some(MemoryCommand::Remember("reply in English"))
        );
        assert_eq!(
            memory_command("忘掉:北极星"),
            Some(MemoryCommand::Forget("北极星"))
        );
        assert_eq!(
            memory_command("拆成一页：苏蔓"),
            Some(MemoryCommand::Split("苏蔓"))
        );
        assert_eq!(
            memory_command("Split: Project Mars"),
            Some(MemoryCommand::Split("Project Mars"))
        );
        assert_eq!(memory_command("拆成一页: "), None);
        assert_eq!(memory_command("记住："), None, "没有内容就是普通消息");
        assert_eq!(memory_command("请记住：这句"), None, "只认开头");
        assert_eq!(memory_command("记住"), None);
    }

    const SPLIT_PAGE: &str = "---\nluna:\n  memory: true\n---\n\n# 关于我\n\n## 偏好\n- 苏蔓的周报用中文\n\n## 人与项目\n- 苏蔓负责北极星\n- 苏蔓周三休假\n- 老周管火星\n- 代号...待定\n<!-- luna:claim:019d1a08-7cf3-72d7-90fa-382ef03524ad -->\n- 苏蔓（[苏蔓](普通.md)）\n<!-- /luna:claim -->\n\n## 历史\n";

    fn split_vault() -> (tempfile::TempDir, luna_vault::Vault) {
        let dir = tempfile::tempdir().unwrap();
        let vault = luna_vault::Vault::open(dir.path()).unwrap();
        vault.write("Knowledge/关于我.md", SPLIT_PAGE).unwrap();
        vault.write("Knowledge/普通.md", "一篇普通笔记").unwrap();
        (dir, vault)
    }

    fn split_preview(
        vault: &luna_vault::Vault,
        name: &str,
    ) -> (Vec<String>, Option<String>, String) {
        let rel = "Knowledge/关于我.md";
        let content = vault.read(rel).unwrap().content;
        let plan = split_plan(vault, &[], rel, &content, name, None);
        (
            plan.items.into_iter().map(|item| item.id).collect(),
            plan.target,
            fingerprint_of(&content),
        )
    }

    /// 没分空间时的确认。
    fn split_apply(
        vault: &luna_vault::Vault,
        name: &str,
        ids: &[String],
        fingerprint: &str,
    ) -> SplitApplied {
        let settings = luna_config::Settings::with_defaults();
        split_apply_in(vault, &settings, name, None, ids, fingerprint, true).unwrap()
    }

    fn texts(vault: &luna_vault::Vault, ids: &[String]) -> Vec<String> {
        let content = vault.read("Knowledge/关于我.md").unwrap().content;
        let page = memory::parse_memory_page("Knowledge/关于我.md", &content);
        ids.iter()
            .filter_map(|id| page.items.iter().find(|item| &item.id == id))
            .map(|item| item.text.clone())
            .collect()
    }

    /// 拆页（ADR-185 ⑩ D6）：候选只取「人与项目」里含名称的条目；同名的名称条目指向普通笔记时
    /// 不算已拆过。新建在记忆页所在目录，第二次同一入口追加到这一页。
    #[test]
    fn split_creates_then_appends_to_the_entity_page() {
        let (_dir, vault) = split_vault();
        let (ids, target, fingerprint) = split_preview(&vault, "苏蔓");
        assert_eq!(texts(&vault, &ids), ["苏蔓负责北极星", "苏蔓周三休假"]);
        assert_eq!(target, None, "名称条目指向的不是实体页");

        let applied = split_apply(&vault, "苏蔓", &ids[..1], &fingerprint);
        let SplitApplied::Saved {
            entity_rel, items, ..
        } = applied
        else {
            panic!("{applied:?}");
        };
        assert_eq!(entity_rel, "Knowledge/苏蔓.md");
        assert_eq!(items.len(), 1);
        let entity = vault.read(&entity_rel).unwrap();
        assert!(memory::is_entity_page(&entity.meta));
        assert!(entity.content.contains("- 苏蔓负责北极星\n"));

        let (ids, target, fingerprint) = split_preview(&vault, "苏蔓");
        assert_eq!(texts(&vault, &ids), ["苏蔓周三休假"], "名称条目本身不列");
        assert_eq!(target.as_deref(), Some("Knowledge/苏蔓.md"));
        let applied = split_apply(&vault, "苏蔓", &ids, &fingerprint);
        assert!(
            matches!(applied, SplitApplied::Saved { ref entity_rel, .. } if entity_rel == "Knowledge/苏蔓.md")
        );
        let entity = vault.read("Knowledge/苏蔓.md").unwrap().content;
        assert!(entity.find("苏蔓负责北极星").unwrap() < entity.find("苏蔓周三休假").unwrap());
        let page = vault.read("Knowledge/关于我.md").unwrap().content;
        assert_eq!(
            page.matches("Knowledge/苏蔓.md").count() + page.matches("](苏蔓.md)").count(),
            1,
            "{page}"
        );
        assert!(page.contains("苏蔓的周报用中文"), "别的节不动");
        assert!(!vault.snapshots("Knowledge/苏蔓.md").is_empty());
    }

    /// 在哪个空间的对话里拆，就只列那里的与判不出归属的，页面建在那里；整个库的对话里全列，条目都在
    /// 同一个空间才建在那里。只往同一处的同名页追加（ADR-195 ⑧）。
    #[tokio::test]
    async fn a_split_stays_in_the_space_of_the_conversation() {
        const REL: &str = "Knowledge/关于我.md";
        let (_dir, state) = crate::ipc::spaces::tests::state_with_spaces();
        let settings = state.settings_snapshot();
        let mut page = memory::new_memory_page(true);
        for (i, (text, path)) in [
            ("苏蔓负责北极星", Some("工作/甲.md")),
            ("苏蔓周六来吃饭", Some("个人/乙.md")),
            ("苏蔓爱喝茶", None),
            ("老周管火星", Some("工作/甲.md")),
        ]
        .into_iter()
        .enumerate()
        {
            let source = path.map(|path| MemorySource {
                path,
                title: "c",
                quote: None,
            });
            let id = format!("019d1a08-7cf3-72d7-90fa-382ef03524c{i}");
            page = memory::remember(REL, &page, MemorySection::People, text, source, &id, true);
        }
        let write = |rel: &str, body: &str| {
            let guard = state.vault.lock().unwrap();
            guard.as_ref().unwrap().write(rel, body).unwrap();
        };
        write(REL, &page);
        let preview = |name: &str, space: Option<&str>| {
            preview_split(&state, name, space.map(str::to_owned)).unwrap()
        };
        let listed = |preview: &MemorySplitPreviewDto| -> Vec<String> {
            preview.items.iter().map(|item| item.text.clone()).collect()
        };
        let apply = |preview: &MemorySplitPreviewDto, pick: usize, space: &str| {
            let guard = state.vault.lock().unwrap();
            split_apply_in(
                guard.as_ref().unwrap(),
                &settings,
                &preview.name,
                Some(space.to_owned()),
                std::slice::from_ref(&preview.items[pick].id),
                preview.fingerprint.as_deref().unwrap(),
                true,
            )
            .unwrap()
        };

        let whole = preview("苏蔓", None);
        assert_eq!((listed(&whole).len(), whole.space.as_deref()), (3, None));
        assert_eq!(preview("老周", None).space.as_deref(), Some("工作"));

        let work = preview("苏蔓", Some("工作"));
        assert_eq!(listed(&work), ["苏蔓负责北极星", "苏蔓爱喝茶"]);
        assert_eq!(work.space.as_deref(), Some("工作"));
        // 夹带别的空间的条目；预览之后空间改了名，连判不出归属的那条也不写。
        for (pick, space) in [(0, "个人"), (1, "已改名")] {
            let applied = apply(&work, pick, space);
            assert!(matches!(applied, SplitApplied::Stale), "{space}");
        }
        let applied = apply(&work, 0, "工作");
        assert!(
            matches!(applied, SplitApplied::Saved { ref entity_rel, .. } if entity_rel == "工作/Knowledge/苏蔓.md"),
            "{applied:?}"
        );
        let entity = {
            let guard = state.vault.lock().unwrap();
            let doc = guard.as_ref().unwrap().read("工作/Knowledge/苏蔓.md");
            doc.unwrap().content
        };
        assert!(entity.contains("](../甲.md)"), "出处照样点得开：{entity}");

        let again = preview("苏蔓", Some("工作"));
        assert_eq!(again.target_path.as_deref(), Some("工作/Knowledge/苏蔓.md"));
        let home = preview("苏蔓", Some("个人"));
        assert_eq!(listed(&home), ["苏蔓周六来吃饭", "苏蔓爱喝茶"]);
        assert_eq!(home.target_path, None, "那一页在「工作」");
        assert_eq!(preview("苏蔓", None).target_path, None);
    }

    /// 搬走的条目出自标了「只在本机处理」的笔记：实体页自己也带上标记（ADR-042 ①）。
    #[test]
    fn splitting_out_a_local_only_item_marks_the_entity_page() {
        for (compute, marked) in [("local", true), ("cloud", false)] {
            let (_dir, vault) = split_vault();
            vault
                .write(
                    "Knowledge/访谈.md",
                    &format!("---\nluna:\n  compute: {compute}\n---\n访谈"),
                )
                .unwrap();
            let page = SPLIT_PAGE.replace(
                "- 苏蔓负责北极星\n",
                "<!-- luna:claim:019d1a08-7cf3-72d7-90fa-382ef03524ae -->\n- 苏蔓负责北极星（[访谈](访谈.md)<!-- luna:quote x -->）\n<!-- /luna:claim -->\n",
            );
            vault.write("Knowledge/关于我.md", &page).unwrap();
            let (ids, _, fingerprint) = split_preview(&vault, "苏蔓");
            split_apply(&vault, "苏蔓", &ids, &fingerprint);
            vault
                .delete("Knowledge/访谈.md", luna_vault::DeleteMode::Permanent)
                .unwrap();
            assert_eq!(
                vault.is_local_only("Knowledge/苏蔓.md"),
                marked,
                "{compute}"
            );
        }
    }

    /// 合并出来的新句没有出处：有一条出自只在本机处理的笔记，新句就带上标记（ADR-042 ①）。
    #[test]
    fn merging_a_local_only_item_keeps_the_result_on_device() {
        const REL: &str = "Knowledge/关于我.md";
        for (compute, shareable) in [("local", 0), ("cloud", 1)] {
            let (_dir, vault) = split_vault();
            vault
                .write(
                    "Knowledge/访谈.md",
                    &format!("---\nluna:\n  compute: {compute}\n---\n访谈"),
                )
                .unwrap();
            let page = "---\nluna:\n  memory: true\n---\n## 偏好\n<!-- luna:claim:019d1a08-7cf3-72d7-90fa-382ef03524ae -->\n- 预算 120 万（[访谈](访谈.md)<!-- luna:quote x -->）\n<!-- /luna:claim -->\n- 预算一百二十万\n";
            vault.write(REL, page).unwrap();
            let ids: Vec<String> = vault
                .memory_items()
                .unwrap()
                .into_iter()
                .map(|row| row.id)
                .collect();
            let content = marked_by_source(&vault, REL, page.to_owned(), &ids).unwrap();
            let at = chrono::Local::now().fixed_offset();
            let id = uuid::Uuid::now_v7().to_string();
            let (next, _) =
                memory::merge(&[], REL, &content, &ids, "预算是 120 万", &id, at, true).unwrap();
            vault.write(REL, &next).unwrap();
            let merged = vault
                .shareable_memory_items()
                .unwrap()
                .into_iter()
                .filter(|row| row.section == MemorySection::Preference)
                .count();
            assert_eq!(merged, shareable, "{compute}");
        }
    }

    /// 「记住」写下的条目自己带标记。
    #[test]
    fn a_remembered_item_from_a_local_only_chat_carries_the_mark() {
        let id = uuid::Uuid::now_v7().to_string();
        let page = memory::remember(
            "关于我.md",
            &memory::new_memory_page(true),
            MemorySection::About,
            "我在做北极星",
            None,
            &id,
            true,
        );
        for local_only in [true, false] {
            let page = keep_local("关于我.md", page.clone(), &id, local_only);
            let item = memory::parse_memory_page("关于我.md", &page)
                .items
                .remove(0);
            assert_eq!(
                (item.local_only, item.text.as_str()),
                (local_only, "我在做北极星")
            );
        }
    }

    /// 指纹不符、勾选了不是候选的条目、名称做不成文件名：一个字节不写。
    #[test]
    fn split_refuses_stale_previews_and_foreign_ids() {
        let (_dir, vault) = split_vault();
        let (ids, _, fingerprint) = split_preview(&vault, "苏蔓");
        let before = vault.read("Knowledge/关于我.md").unwrap().content;
        // 夹带一条不是这个名称候选的条目（别人的「人与项目」）。
        let other = [ids[0].clone(), split_preview(&vault, "老周").0[0].clone()].to_vec();
        for (ids, fingerprint) in [
            (ids.clone(), "stale".to_owned()),
            (other, fingerprint.clone()),
            (Vec::new(), fingerprint.clone()),
        ] {
            let applied = split_apply(&vault, "苏蔓", &ids, &fingerprint);
            assert!(matches!(applied, SplitApplied::Stale), "{applied:?}");
        }
        let (ids, _, fingerprint) = split_preview(&vault, "...");
        assert_eq!(texts(&vault, &ids), ["代号...待定"]);
        assert!(matches!(
            split_apply(&vault, "...", &ids, &fingerprint),
            SplitApplied::BadName
        ));
        assert_eq!(vault.read("Knowledge/关于我.md").unwrap().content, before);
        assert!(vault.read("Knowledge/苏蔓.md").is_err());
    }

    /// 记忆页在写实体页之后被改（外部编辑器）：撤回实体页——新建的删掉、追加的写回原文，
    /// 记忆页一个字节不动。
    #[test]
    fn split_rolls_back_the_entity_page_when_the_memory_page_changed() {
        let (_dir, vault) = split_vault();
        let memory_rel = "Knowledge/关于我.md";
        let before = vault.read(memory_rel).unwrap().content;

        let wrote = write_split(
            &vault,
            memory_rel,
            "stale",
            "新内容",
            "Knowledge/苏蔓.md",
            "实体",
            None,
        )
        .unwrap();
        assert!(!wrote);
        assert!(vault.read("Knowledge/苏蔓.md").is_err(), "新建的撤掉");

        vault.write("Knowledge/老周.md", "原文").unwrap();
        let wrote = write_split(
            &vault,
            memory_rel,
            "stale",
            "新内容",
            "Knowledge/老周.md",
            "原文\n追加",
            Some("原文"),
        )
        .unwrap();
        assert!(!wrote);
        assert_eq!(vault.read("Knowledge/老周.md").unwrap().content, "原文");
        assert_eq!(vault.read(memory_rel).unwrap().content, before);
    }

    /// 实体页被挪到别的目录后再追加：搬来的出处链接改写成从实体页出发。
    #[test]
    fn split_rebases_source_links_when_the_entity_page_moved() {
        let dir = tempfile::tempdir().unwrap();
        let vault = luna_vault::Vault::open(dir.path()).unwrap();
        vault
            .write(
                "Knowledge/关于我.md",
                "---\nluna:\n  memory: true\n---\n\n# 关于我\n\n## 人与项目\n- 苏蔓周三休假（[周会](会议/周会.md)）\n<!-- luna:claim:019d1a08-7cf3-72d7-90fa-382ef03524ad -->\n- 苏蔓（[苏蔓](人物/苏蔓.md)）\n<!-- /luna:claim -->\n\n## 历史\n",
            )
            .unwrap();
        vault.write("Knowledge/会议/周会.md", "周会").unwrap();
        vault
            .write(
                "Knowledge/人物/苏蔓.md",
                &memory::new_entity_page("苏蔓", ""),
            )
            .unwrap();

        let (ids, target, fingerprint) = split_preview(&vault, "苏蔓");
        assert_eq!(texts(&vault, &ids).len(), 1);
        assert_eq!(target.as_deref(), Some("Knowledge/人物/苏蔓.md"));
        let applied = split_apply(&vault, "苏蔓", &ids, &fingerprint);
        assert!(matches!(applied, SplitApplied::Saved { .. }), "{applied:?}");
        let entity = vault.read("Knowledge/人物/苏蔓.md").unwrap().content;
        assert!(entity.contains("](../会议/周会.md)"), "{entity}");
    }

    #[test]
    fn normalized_output_is_parsed_or_rejected() {
        assert_eq!(
            parse_normalized(
                "<think>想一想</think>\n```json\n{\"section\": \"preference\", \"text\": \"回复用\\n中文\"}\n```"
            ),
            Some((MemorySectionDto::Preference, "回复用 中文".to_owned()))
        );
        assert_eq!(
            parse_normalized("{\"section\": \"history\", \"text\": \"x\"}"),
            None,
            "历史不是可写的节"
        );
        assert_eq!(
            parse_normalized("{\"section\": \"about\", \"text\": \" \"}"),
            None
        );
        assert_eq!(parse_normalized("好的，已记住"), None);
    }

    #[test]
    fn only_a_users_own_words_can_be_a_memory_source() {
        let note = "---\nluna:\n  type: chat\n---\n## User\n以后回复都用中文，谢谢\n\n## Assistant\n好的，我会用中文回复\n\n## User\n我在做北极星项目\n";
        let rel = "Chats/c.md";
        assert!(quote_in_user_turn(note, rel, "以后回复都用中文"));
        assert!(quote_in_user_turn(note, rel, " 我在做北极星项目 "));
        assert!(
            !quote_in_user_turn(note, rel, "我会用中文回复"),
            "AI 回答不能作出处"
        );
        assert!(
            !quote_in_user_turn(note, rel, "谢谢\n\n## Assistant"),
            "跨轮次的引文不算"
        );
        assert!(!quote_in_user_turn(note, rel, "  "));
    }
}
