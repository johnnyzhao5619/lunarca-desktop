//! 记忆层注入（ADR-185 ④⑤⑥，TDD-06 §3.10.4）：哪些用途带记忆、带多少、拼成哪一条 system 消息。
//!
//! 这里是命令层唯一入口；各表面不得自拼记忆。整理、归入、体检、蒸馏、标签等知识生产任务
//! 从不调用这里——偏好混进有出处的知识，就再也分不清哪句是用户说的。

use std::collections::HashMap;

use luna_vault::EvidenceState;
use serde::Serialize;
use specta::Type;

use super::chat::parse_chat_markdown;
use super::knowledge::TopicEvidenceStateDto;
use super::AppState;
use luna_core::ChatRole;

/// 用途表（ADR-185 ④）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemoryPurpose {
    Chat,
    /// 临时对话（ADR-185 ④⑨）：不注入常驻块，「人与项目」也不参与检索。
    TemporaryChat,
    NotePanel,
    Translate,
    VoiceInput,
    /// 分身按笔记起草的回答：要念给别人听，不带用户的偏好与「人与项目」（ADR-180）。
    #[cfg(feature = "voice-clone")]
    SpokenAnswer,
}

impl MemoryPurpose {
    /// 总开关 `memory.enabled` 关掉时一律不带；对话与笔记 AI 面板默认带；翻译与语音输入默认不带。
    pub(crate) fn injects(self, settings: &luna_config::Settings) -> bool {
        if !settings.get_bool("memory.enabled").unwrap_or(true) {
            return false;
        }
        match self {
            Self::Chat | Self::NotePanel => true,
            Self::TemporaryChat => false,
            Self::Translate | Self::VoiceInput => {
                settings.get_bool("memory.word_list").unwrap_or(false)
            }
            #[cfg(feature = "voice-clone")]
            Self::SpokenAnswer => false,
        }
    }
}

impl MemoryPurpose {
    /// 这一用途的请求在服务端算哪一项能力（判它落不落在本机，ADR-185 ⑫）。笔记 AI 面板的 Ask 是改写。
    fn server_capability(self) -> &'static str {
        match self {
            Self::Chat | Self::TemporaryChat => "chat",
            Self::Translate => "translate",
            Self::NotePanel | Self::VoiceInput => "refine",
            #[cfg(feature = "voice-clone")]
            Self::SpokenAnswer => "chat",
        }
    }

    /// 对话这一轮的用途：按**本轮发出时**会话的 `persist` 取（中途切换临时开关以每一轮为准）。
    pub(crate) fn of_chat(persist: bool) -> Self {
        if persist {
            Self::Chat
        } else {
            Self::TemporaryChat
        }
    }

    /// 笔记 AI 面板各动作的用途（ADR-185 ⑥、所有者裁决 Q4）：只有 Ask（自定义指令 / 追问）带记忆。
    /// 其余动作都是对原文的变换——翻译、校对、优化、改语气、总结、续写、表格、脚本与提词器改稿——
    /// 输出语言与取舍要跟原文走，偏好一律不注入。逐项列出：新加动作必须在这里表态。
    pub(crate) fn of_note_action(action: super::FloatingMenuAction) -> Option<Self> {
        use super::FloatingMenuAction as A;
        match action {
            A::Ask => Some(Self::NotePanel),
            A::Summarize
            | A::Translate
            | A::Optimize
            | A::Continue
            | A::Proofread
            | A::ToneFormal
            | A::ToneCasual
            | A::ToneConcise
            | A::TableFromText
            | A::TableExplain
            | A::TableFillColumn
            | A::ScriptTighten
            | A::ScriptHook
            | A::ScriptSpoken
            | A::ScriptDictation
            | A::PrompterSpoken
            | A::PrompterFit
            | A::PrompterCues => None,
        }
    }
}

/// 常驻条数上限（ADR-185 ⑫）：请求落在本机且设备档位为 Low 时 12 条，其余 30 条。
pub(crate) fn resident_cap(on_device: bool, tier: crate::model_store::DeviceTier) -> usize {
    if on_device && tier == crate::model_store::DeviceTier::Low {
        luna_vault::memory::RESIDENT_MAX_ITEMS_LOW_LOCAL
    } else {
        luna_vault::memory::RESIDENT_MAX_ITEMS
    }
}

/// 记下一次真正发出的请求里记忆的去留（ADR-185 ⑬）。后台写、一个事务，不拖慢发送；
/// 失败只记一条日志，不影响对话。
pub(crate) fn record_usage(app: &tauri::AppHandle, used: Vec<String>, truncated: Vec<String>) {
    use tauri::Manager as _;
    if used.is_empty() && truncated.is_empty() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let result = state.vault.lock().map_err(|_| "lock").and_then(|guard| {
            guard.as_ref().map_or(Ok(()), |vault| {
                vault
                    .record_memory_usage(&used, &truncated, super::checkup::now_ms())
                    .map_err(|_| "write")
            })
        });
        if let Err(code) = result {
            eprintln!(
                "[memory] usage {code} failed used={} truncated={}",
                used.len(),
                truncated.len()
            );
        }
    });
}

/// 常驻预算 = 输入上限的 10%，与 [`super::knowledge::grounding_char_budget`] 同一「1 字 ≈ 1 token」估算。
pub(crate) fn memory_char_budget(input_limit: u32) -> usize {
    input_limit as usize / 10
}

/// 一条记忆（透明行、忘掉预览与写入回执共用）。
#[derive(Debug, Clone, Serialize, Type)]
pub(crate) struct MemoryItemDto {
    pub id: String,
    /// 节键：`preference` / `about` / `people` / `history`。
    pub section: String,
    pub text: String,
    /// 出处笔记；页面里手写的、在输入框里「记住」的都为空。
    pub source_path: Option<String>,
    /// 用户在页面里手写的（不是经「记住」写进的）。
    pub handwritten: bool,
    /// 出处状态（ADR-185 ⑪）：只在透明行下发；没有出处的条目、忘掉预览与回执里为空。
    pub evidence: Option<TopicEvidenceStateDto>,
}

pub(crate) fn item_dto(row: &luna_vault::memory::MemoryRow) -> MemoryItemDto {
    MemoryItemDto {
        id: row.id.clone(),
        section: row.section.key().to_owned(),
        text: row.text.clone(),
        source_path: row.source_path.clone(),
        handwritten: luna_vault::memory::is_handwritten_id(&row.id),
        evidence: None,
    }
}

/// 引文整段落在这篇对话的某个用户轮次内（ADR-185 ③：AI 的回答不能作记忆出处）。
/// 「记住」确认时的校验与出处核对共用这一处。
pub(crate) fn quote_in_user_turn(content: &str, note_rel: &str, quote: &str) -> bool {
    let quote = quote.trim();
    !quote.is_empty()
        && parse_chat_markdown(luna_vault::body_of(content), note_rel)
            .messages
            .iter()
            .any(|message| message.role == ChatRole::User && message.content.contains(quote))
}

/// 一条记忆的出处状态（ADR-185 ⑪、TDD-06 §3.10.1），即时派生、不落盘。没有出处的条目
/// （手写、对话中记下）为 `None`，不参与。出处笔记读不到 → `Missing`；读得到、但原话已不在
/// 任何用户轮次里（与「记住」确认时同一判定）→ `SourceChanged`；其余 → `Current`。
pub(crate) fn evidence_of(
    vault: &luna_vault::Vault,
    source_path: Option<&str>,
    quote: Option<&str>,
) -> Option<EvidenceState> {
    let path = source_path?;
    let Ok(doc) = vault.read(path) else {
        return Some(EvidenceState::Missing);
    };
    let intact = quote.is_none_or(|quote| {
        doc.meta.note_type == luna_vault::NoteType::Chat
            && quote_in_user_turn(&doc.content, &doc.path, quote)
    });
    Some(if intact {
        EvidenceState::Current
    } else {
        EvidenceState::SourceChanged
    })
}

/// 常驻两节里每条带出处条目的状态。引文只在页面的注释里，故读一次生效页取原话。
fn resident_evidence(
    vault: &luna_vault::Vault,
    rows: &[luna_vault::memory::MemoryRow],
) -> HashMap<String, EvidenceState> {
    let sourced: Vec<_> = rows
        .iter()
        .filter(|row| row.section.is_resident() && row.source_path.is_some())
        .collect();
    if sourced.is_empty() {
        return HashMap::new();
    }
    let quotes: HashMap<String, String> = vault
        .memory_pages()
        .ok()
        .and_then(|pages| pages.into_iter().next())
        .and_then(|rel| {
            let doc = vault.read(&rel).ok()?;
            Some(luna_vault::memory::parse_memory_page(&rel, &doc.content).items)
        })
        .unwrap_or_default()
        .into_iter()
        .filter_map(|item| Some((item.id, item.source_quote?)))
        .collect();
    sourced
        .into_iter()
        .filter_map(|row| {
            let quote = quotes.get(&row.id).map(String::as_str);
            Some((
                row.id.clone(),
                evidence_of(vault, row.source_path.as_deref(), quote)?,
            ))
        })
        .collect()
}

/// 检索命中的「人与项目」条目按常驻条目同一判定与同一说明加注（ADR-185 ⑪）。命中在记忆页
/// 那一条合成出处里、一行一条；检索在 Vault 层而对话解析在这里，故检索结果回来后补。只改摘录
/// 正文、不增删行，锚点不动；出处摘要随之带上说明。
pub(crate) fn mark_memory_passages(
    vault: &luna_vault::Vault,
    passages: &mut [luna_vault::Passage],
    notices: &luna_vault::ClaimNotices,
) {
    if notices.is_empty() {
        return;
    }
    let Some(rel) = vault
        .memory_pages()
        .ok()
        .and_then(|pages| pages.into_iter().next())
    else {
        return;
    };
    let Some(passage) = passages.iter_mut().find(|passage| passage.path == rel) else {
        return;
    };
    let Ok(doc) = vault.read(&rel) else {
        return;
    };
    let (mut changed, mut missing) = (0u32, 0u32);
    let notice_of: HashMap<String, &str> =
        luna_vault::memory::parse_memory_page(&rel, &doc.content)
            .items
            .into_iter()
            .filter(|item| item.section == luna_vault::memory::MemorySection::People)
            .filter_map(|item| {
                let notice = match evidence_of(
                    vault,
                    item.source_path.as_deref(),
                    item.source_quote.as_deref(),
                )? {
                    EvidenceState::SourceChanged => notices.source_changed.as_str(),
                    EvidenceState::Missing => notices.missing.as_str(),
                    _ => return None,
                };
                Some((item.text, notice))
            })
            .collect();
    passage.text = passage
        .text
        .lines()
        .map(|line| {
            match line
                .strip_prefix("- ")
                .and_then(|text| Some((text, notice_of.get(text)?)))
            {
                Some((text, notice)) => {
                    if *notice == notices.missing {
                        missing += 1;
                    } else {
                        changed += 1;
                    }
                    format!("- {notice}{text}")
                }
                None => line.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    if changed + missing > 0 {
        eprintln!("[memory] retrieved evidence source_changed={changed} missing={missing}");
    }
}

/// 本轮带上的记忆（PRD-16-071 透明行）。
#[derive(Debug, Clone, Serialize, Type)]
pub(crate) struct MemoryInfoDto {
    pub items: Vec<MemoryItemDto>,
    /// 超出预算没带上的条数。
    pub truncated: u32,
    /// 本轮「这次不用」排除的条目 id（原样回传，重答时前端照带）。
    pub excluded: Vec<String>,
}

pub(crate) struct MemoryContext {
    /// 常驻 system 消息；一条都没带上时为空。
    pub system_text: Option<String>,
    pub info: MemoryInfoDto,
    /// 超出预算或条数上限没带上的条目 id（用量信号，[`record_usage`]）。
    pub truncated_ids: Vec<String>,
}

impl MemoryContext {
    /// 带上的条目 id（用量信号）。
    pub(crate) fn used_ids(&self) -> Vec<String> {
        self.info.items.iter().map(|item| item.id.clone()).collect()
    }
}

/// 本用途、本输入上限下要带的记忆。`None` = 不适用（用途不带 / 总开关关 / 没开库 / 页里没有常驻条目）。
/// 翻译与 HUD 语音输入带的记忆词表（ADR-185 ⑭）：生效页「人与项目」节的条目原文，最近确认的
/// 在前；偏好与自述一律不带。开关关着（或总开关关）时连记忆页都不读。出处只在本机处理的条目
/// 只在严格本地下带（ADR-042 ①）；出处在别的空间的不带（ADR-195 ⑧）。
pub(crate) fn memory_vocabulary_for(state: &AppState, purpose: MemoryPurpose) -> Vec<String> {
    vocabulary_when_enabled(&state.settings_snapshot(), purpose, || {
        let (spaces, current) = state.spaces_now();
        let guard = state.vault.lock().ok()?;
        let mut rows = memory_rows(guard.as_ref()?, state.strict_local())?;
        if let Some(here) = &current {
            rows.retain(|row| {
                !luna_vault::is_from_elsewhere(&spaces, row.source_path.as_deref(), here)
            });
        }
        Some(rows)
    })
}

fn vocabulary_when_enabled(
    settings: &luna_config::Settings,
    purpose: MemoryPurpose,
    read_rows: impl FnOnce() -> Option<Vec<luna_vault::memory::MemoryRow>>,
) -> Vec<String> {
    debug_assert!(matches!(
        purpose,
        MemoryPurpose::Translate | MemoryPurpose::VoiceInput
    ));
    if !purpose.injects(settings) {
        return Vec::new();
    }
    let mut people: Vec<_> = read_rows()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.section == luna_vault::memory::MemorySection::People)
        .collect();
    people.sort_by_key(|row| std::cmp::Reverse(row.confirmed_ms));
    eprintln!(
        "[memory] vocabulary purpose={purpose:?} items={}",
        people.len()
    );
    people.into_iter().map(|row| row.text).collect()
}

/// 这次任务带得走的记忆：限在本机时全部，否则剔除出处只在本机处理的（ADR-042 ①）。
fn memory_rows(
    vault: &luna_vault::Vault,
    local_only: bool,
) -> Option<Vec<luna_vault::memory::MemoryRow>> {
    if local_only {
        vault.memory_items().ok()
    } else {
        vault.shareable_memory_items().ok()
    }
}

pub(crate) fn memory_context_for(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
    purpose: MemoryPurpose,
    input_limit: u32,
    excluded: &[String],
    local_only: bool,
) -> Option<MemoryContext> {
    if !purpose.injects(&state.settings_snapshot()) {
        return None;
    }
    let (rows, evidence) = {
        let guard = state.vault.lock().ok()?;
        let vault = guard.as_ref()?;
        let rows = memory_rows(vault, local_only)?;
        let evidence = resident_evidence(vault, &rows);
        (rows, evidence)
    };
    let changed = evidence
        .values()
        .filter(|state| **state == EvidenceState::SourceChanged)
        .count();
    let missing = evidence
        .values()
        .filter(|state| **state == EvidenceState::Missing)
        .count();
    if changed + missing > 0 {
        eprintln!("[memory] evidence source_changed={changed} missing={missing}");
    }
    // 这里还不知道输入多长：翻译与措辞按「可能在本机」取较小的常驻上限（ADR-187 ⑤），
    // 多留的余量不伤云端，反过来会撑爆本机的窗。
    let task = match purpose {
        MemoryPurpose::Chat | MemoryPurpose::TemporaryChat => luna_core::ComputeTask::Interactive,
        // 从不注入，走不到这里；口径同 `JobOrigin::VoiceClone`。
        #[cfg(feature = "voice-clone")]
        MemoryPurpose::SpokenAnswer => luna_core::ComputeTask::Interactive,
        MemoryPurpose::Translate | MemoryPurpose::NotePanel | MemoryPurpose::VoiceInput => {
            luna_core::ComputeTask::Quick
        }
    };
    let on_device = local_only
        || !super::models::llm_capability_on_server(app, state, purpose.server_capability(), task);
    compose_memory_context(
        &rows,
        &memory_header(super::knowledge::is_zh(app)),
        input_limit,
        resident_cap(on_device, crate::hardware::probe_tier()),
        excluded,
        &evidence,
        &super::knowledge::claim_notices(app),
    )
}

fn memory_header(zh: bool) -> String {
    luna_core::prompt::registry().render_for_locale(
        luna_core::PromptScope::Knowledge,
        "memory",
        if zh { Some("zh-CN") } else { None },
        &[],
    )
}

/// 纯组装：说明头也算进 10% 预算，条目按最近确认时间装入剩下的部分。来源已变 / 已删除的
/// 条目照带，行首加与检索摘录同一套说明（ADR-185 ⑪），说明也计入预算；透明行里的正文不带说明，
/// 状态另随条目下发。
fn compose_memory_context(
    rows: &[luna_vault::memory::MemoryRow],
    header: &str,
    input_limit: u32,
    max_items: usize,
    excluded: &[String],
    evidence: &HashMap<String, EvidenceState>,
    notices: &luna_vault::ClaimNotices,
) -> Option<MemoryContext> {
    let budget = memory_char_budget(input_limit).saturating_sub(header.chars().count());
    let annotated: Vec<_> = rows
        .iter()
        .map(|row| {
            let notice = match evidence.get(&row.id) {
                Some(EvidenceState::SourceChanged) => notices.source_changed.as_str(),
                Some(EvidenceState::Missing) => notices.missing.as_str(),
                _ => "",
            };
            luna_vault::memory::MemoryRow {
                text: format!("{notice}{}", row.text),
                ..row.clone()
            }
        })
        .collect();
    let set = luna_vault::memory::resident_set(&annotated, budget, max_items, excluded);
    let original: HashMap<&str, &luna_vault::memory::MemoryRow> =
        rows.iter().map(|row| (row.id.as_str(), row)).collect();
    if set.items.is_empty() && set.truncated.is_empty() && excluded.is_empty() {
        return None;
    }
    let system_text = (!set.items.is_empty()).then(|| {
        let mut text = header.to_owned();
        for row in &set.items {
            text.push_str(luna_vault::memory::RESIDENT_LINE_PREFIX);
            text.push_str(&row.text);
            text.push('\n');
        }
        text.trim_end().to_owned()
    });
    Some(MemoryContext {
        system_text,
        info: MemoryInfoDto {
            items: set
                .items
                .iter()
                .filter_map(|row| original.get(row.id.as_str()))
                .map(|row| MemoryItemDto {
                    evidence: evidence.get(&row.id).copied().map(Into::into),
                    ..item_dto(row)
                })
                .collect(),
            truncated: u32::try_from(set.truncated.len()).unwrap_or(u32::MAX),
            excluded: excluded.to_vec(),
        },
        truncated_ids: set.truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use luna_vault::memory::{self, MemoryRow, MemorySection, MemorySource};

    fn row(id: &str, section: MemorySection, text: &str, confirmed_ms: i64) -> MemoryRow {
        MemoryRow {
            id: id.to_owned(),
            section,
            text: text.to_owned(),
            source_path: None,
            confirmed_ms,
            local_only: false,
        }
    }

    fn notices() -> luna_vault::ClaimNotices {
        luna_vault::ClaimNotices {
            source_changed: "〔来源已变，待核对〕".into(),
            missing: "〔出处已不存在，未核验〕".into(),
            conflict: String::new(),
        }
    }

    /// 翻译与语音输入只带「人与项目」、最近确认的在前；开关关着（默认）时不读记忆页（ADR-185 ⑭）。
    #[test]
    fn vocabulary_is_people_only_and_unread_when_off() {
        let rows = || {
            Some(vec![
                row("pref", MemorySection::Preference, "回复用中文", 9),
                row("old", MemorySection::People, "张三是供应商联系人", 1),
                row("about", MemorySection::About, "我在做北极星项目", 8),
                row("new", MemorySection::People, "林岚负责北极星的设计", 5),
                row("gone", MemorySection::History, "王五已离职", 7),
            ])
        };
        for purpose in [MemoryPurpose::Translate, MemoryPurpose::VoiceInput] {
            let off = luna_config::Settings::default();
            let read = std::cell::Cell::new(false);
            let none = vocabulary_when_enabled(&off, purpose, || {
                read.set(true);
                rows()
            });
            assert!(
                none.is_empty() && !read.get(),
                "{purpose:?} 默认关，不读页面"
            );
        }
        let mut on = luna_config::Settings::default();
        on.set("memory.word_list", true);
        for purpose in [MemoryPurpose::Translate, MemoryPurpose::VoiceInput] {
            assert_eq!(
                vocabulary_when_enabled(&on, purpose, rows),
                ["林岚负责北极星的设计", "张三是供应商联系人"]
            );
        }
        on.set("memory.enabled", false);
        let read = std::cell::Cell::new(false);
        let none = vocabulary_when_enabled(&on, MemoryPurpose::Translate, || {
            read.set(true);
            rows()
        });
        assert!(none.is_empty() && !read.get(), "总开关关掉时同样不读");
    }

    /// 选了一个空间，词表里就没有别的空间的人与项目；没选时全带（ADR-195 ⑧）。
    #[tokio::test]
    async fn vocabulary_leaves_out_the_people_of_other_spaces() {
        let (_dir, state) = crate::ipc::spaces::tests::state_with_spaces();
        let rel = "Knowledge/关于我.md";
        let mut page = memory::new_memory_page(true);
        for (i, (text, path)) in [
            ("林岚", Some("工作/甲.md")),
            ("外婆", Some("个人/乙.md")),
            ("北极星", Some("其他/丁.md")),
            ("手记", None),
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
            page = memory::remember(rel, &page, MemorySection::People, text, source, &id, true);
        }
        let guard = state.vault.lock().unwrap();
        guard.as_ref().unwrap().write(rel, &page).unwrap();
        drop(guard);
        let mut settings = state.settings.lock().unwrap();
        settings.set("memory.word_list", true);
        drop(settings);
        for (current, expected) in [
            (None, vec!["北极星", "外婆", "手记", "林岚"]),
            (Some("工作"), vec!["北极星", "手记", "林岚"]),
            (Some("个人"), vec!["北极星", "外婆", "手记"]),
        ] {
            state.switch_space(current.map(str::to_owned)).unwrap();
            for purpose in [MemoryPurpose::Translate, MemoryPurpose::VoiceInput] {
                let mut words = memory_vocabulary_for(&state, purpose);
                words.sort();
                assert_eq!(words, expected, "{current:?}");
            }
        }
    }

    /// 出处失效的条目照带，发给模型的那一行加注；透明行正文不带说明，状态随条目下发。
    #[test]
    fn stale_sources_are_carried_with_a_notice() {
        let rows = vec![
            row("ok", MemorySection::Preference, "回复用中文", 4),
            row("changed", MemorySection::Preference, "先给结论", 3),
            row("gone", MemorySection::About, "我在做北极星项目", 2),
            row("hand", MemorySection::About, "我住在上海", 1),
        ];
        let evidence = HashMap::from([
            ("ok".to_owned(), EvidenceState::Current),
            ("changed".to_owned(), EvidenceState::SourceChanged),
            ("gone".to_owned(), EvidenceState::Missing),
        ]);
        let ctx = compose_memory_context(
            &rows,
            "头\n",
            8192,
            luna_vault::memory::RESIDENT_MAX_ITEMS,
            &[],
            &evidence,
            &notices(),
        )
        .unwrap();
        let text = ctx.system_text.unwrap();
        assert!(text.contains("\n- 回复用中文\n"), "{text}");
        assert!(text.contains("- 〔来源已变，待核对〕先给结论"), "{text}");
        assert!(
            text.contains("- 〔出处已不存在，未核验〕我在做北极星项目"),
            "{text}"
        );
        assert!(text.ends_with("\n- 我住在上海"), "{text}");
        let by_id: HashMap<_, _> = ctx
            .info
            .items
            .iter()
            .map(|item| (item.id.as_str(), item))
            .collect();
        assert_eq!(by_id["changed"].text, "先给结论", "透明行正文不带说明");
        assert_eq!(
            by_id["changed"].evidence,
            Some(TopicEvidenceStateDto::SourceChanged)
        );
        assert_eq!(by_id["gone"].evidence, Some(TopicEvidenceStateDto::Missing));
        assert_eq!(by_id["ok"].evidence, Some(TopicEvidenceStateDto::Current));
        assert_eq!(by_id["hand"].evidence, None, "没有出处的不参与判定");
    }

    /// 条数上限（ADR-185 ⑫）：只有落在本机且设备档位 Low 时收紧到 12；31 条常驻按上限装、
    /// 透明行注明截掉几条，截掉的 id 交给用量信号。
    #[test]
    fn resident_cap_follows_lane_and_tier() {
        use crate::model_store::DeviceTier as T;
        assert_eq!(resident_cap(true, T::Low), 12);
        assert_eq!(resident_cap(false, T::Low), 30);
        assert_eq!(resident_cap(true, T::Standard), 30);
        assert_eq!(resident_cap(true, T::High), 30);
        let rows: Vec<_> = (0..31)
            .map(|i| {
                row(
                    &format!("p{i}"),
                    MemorySection::Preference,
                    &format!("偏好{i}"),
                    i,
                )
            })
            .collect();
        for (cap, kept) in [
            (resident_cap(true, T::Low), 12),
            (resident_cap(false, T::Low), 30),
        ] {
            let ctx = compose_memory_context(
                &rows,
                "头\n",
                1_000_000,
                cap,
                &[],
                &HashMap::new(),
                &notices(),
            )
            .unwrap();
            assert_eq!(ctx.info.items.len(), kept);
            assert_eq!(ctx.info.truncated as usize, 31 - kept);
            assert_eq!(ctx.truncated_ids.len(), 31 - kept);
            assert_eq!(ctx.used_ids().len(), kept);
            assert!(ctx.truncated_ids.contains(&"p0".to_owned()));
        }
    }

    /// 出处核对：读不到 → 已删除；原话改掉 → 来源已变；没有出处 → 不判定。
    #[test]
    fn evidence_follows_the_source_note() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Chats")).unwrap();
        let chat =
            "---\nluna:\n  type: chat\n---\n## User\n以后回复都用中文\n\n## Assistant\n好的\n";
        std::fs::write(dir.path().join("Chats/c.md"), chat).unwrap();
        let vault = luna_vault::Vault::open(dir.path()).unwrap();
        vault.scan().unwrap();
        let of = |path: Option<&str>, quote: Option<&str>| evidence_of(&vault, path, quote);
        assert_eq!(
            of(Some("Chats/c.md"), Some("以后回复都用中文")),
            Some(EvidenceState::Current)
        );
        assert_eq!(
            of(Some("Chats/c.md"), Some("好的")),
            Some(EvidenceState::SourceChanged),
            "原话只剩在 AI 回答里不算"
        );
        assert_eq!(
            of(Some("Chats/gone.md"), Some("以后回复都用中文")),
            Some(EvidenceState::Missing)
        );
        assert_eq!(of(None, None), None);
        std::fs::write(
            dir.path().join("Chats/c.md"),
            chat.replace("以后回复都用中文", "以后回复都用英文"),
        )
        .unwrap();
        assert_eq!(
            of(Some("Chats/c.md"), Some("以后回复都用中文")),
            Some(EvidenceState::SourceChanged),
            "用户改掉了原话"
        );
    }

    /// 说明头写明两条用法（ADR-185 ⑯）：与本轮冲突以本轮为准、带说明的条目未经核实。
    #[test]
    fn memory_header_says_this_turn_wins_and_marked_entries_are_unverified() {
        let zh = memory_header(true);
        assert!(zh.contains("以这一轮说的为准"), "{zh}");
        assert!(zh.contains("〔…〕") && zh.contains("没有核实"), "{zh}");
        let en = memory_header(false);
        assert!(en.contains("go with this message"), "{en}");
        assert!(en.contains("[...]") && en.contains("not verified"), "{en}");
    }

    /// 检索命中的「人与项目」条目与常驻条目同一判定、同一说明（ADR-185 ⑪）；没出问题的、手写的不加。
    #[test]
    fn retrieved_people_entries_carry_the_same_notice() {
        use luna_vault::memory::{self, MemorySource};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Chats")).unwrap();
        let chat = "---\nluna:\n  type: chat\n---\n## User\n北极星项目归林岚管\n\n## User\n北极星的预算我来批\n";
        std::fs::write(dir.path().join("Chats/c.md"), chat).unwrap();
        let vault = luna_vault::Vault::open(dir.path()).unwrap();
        let rel = "Knowledge/关于我.md";
        let mut page = memory::new_memory_page(true);
        for (i, (text, path, quote)) in [
            ("北极星项目负责人是林岚", "Chats/c.md", "北极星项目归林岚管"),
            ("北极星预算由我审批", "Chats/c.md", "北极星的预算我来批"),
            ("北极星设计稿归小陈", "Chats/gone.md", "设计稿归小陈"),
        ]
        .into_iter()
        .enumerate()
        {
            let source = MemorySource {
                path,
                title: "c",
                quote: Some(quote),
            };
            let id = format!("019d1a08-7cf3-72d7-90fa-382ef03524b{i}");
            page = memory::remember(
                rel,
                &page,
                MemorySection::People,
                text,
                Some(source),
                &id,
                true,
            );
        }
        let page = page.replacen("## 人与项目\n", "## 人与项目\n- 北极星周会在周三\n", 1);
        vault.write(rel, &page).unwrap();
        std::fs::write(
            dir.path().join("Chats/c.md"),
            chat.replace("北极星的预算我来批", "预算的事再说"),
        )
        .unwrap();
        vault.scan().unwrap();
        let options = luna_vault::RetrieveOptions {
            memory: true,
            ..luna_vault::RetrieveOptions::default()
        };
        let mut retrieval = vault.retrieve("北极星", &options).unwrap();
        mark_memory_passages(&vault, &mut retrieval.passages, &notices());
        let passage = retrieval.passages.iter().find(|p| p.path == rel).unwrap();
        let mut lines: Vec<&str> = passage.text.lines().collect();
        lines.sort_unstable();
        assert_eq!(
            lines,
            [
                "- 〔出处已不存在，未核验〕北极星设计稿归小陈",
                "- 〔来源已变，待核对〕北极星预算由我审批",
                "- 北极星周会在周三",
                "- 北极星项目负责人是林岚",
            ]
        );
    }

    fn page(count: usize) -> Vec<MemoryRow> {
        (0..count)
            .map(|i| {
                let section = if i % 2 == 0 {
                    MemorySection::Preference
                } else {
                    MemorySection::About
                };
                row(
                    &format!("m{i}"),
                    section,
                    &"回复用中文并且先给结论".repeat(2),
                    i as i64,
                )
            })
            .collect()
    }

    #[test]
    fn resident_memory_stays_within_a_tenth_of_small_windows() {
        let rows = page(200);
        for limit in [4096_u32, 8192] {
            for zh in [true, false] {
                let ctx = compose_memory_context(
                    &rows,
                    &memory_header(zh),
                    limit,
                    luna_vault::memory::RESIDENT_MAX_ITEMS,
                    &[],
                    &HashMap::new(),
                    &notices(),
                )
                .unwrap();
                let text = ctx.system_text.unwrap();
                assert!(
                    text.chars().count() <= memory_char_budget(limit),
                    "{limit} {zh}"
                );
                assert!(!ctx.info.items.is_empty(), "{limit} {zh}");
                assert_eq!(ctx.info.items.len() + ctx.info.truncated as usize, 200);
            }
        }
    }

    /// 临时对话不读记忆（ADR-185 ④⑨）：按本轮发出时的 persist 取用途，任何设置下都不带。
    #[test]
    fn temporary_chats_never_carry_memory() {
        assert_eq!(MemoryPurpose::of_chat(true), MemoryPurpose::Chat);
        assert_eq!(MemoryPurpose::of_chat(false), MemoryPurpose::TemporaryChat);
        let settings = luna_config::Settings::default();
        assert!(MemoryPurpose::of_chat(true).injects(&settings));
        assert!(!MemoryPurpose::of_chat(false).injects(&settings));
    }

    #[test]
    fn purpose_table_defaults() {
        let settings = luna_config::Settings::default();
        assert!(MemoryPurpose::Chat.injects(&settings));
        assert!(MemoryPurpose::NotePanel.injects(&settings));
        assert!(!MemoryPurpose::Translate.injects(&settings));
        assert!(!MemoryPurpose::VoiceInput.injects(&settings));

        let mut opted_in = luna_config::Settings::default();
        opted_in.set("memory.word_list", true);
        #[cfg(feature = "voice-clone")]
        assert!(
            !MemoryPurpose::SpokenAnswer.injects(&opted_in),
            "分身的回答要念给别人听：记忆开着也不带"
        );
        assert!(MemoryPurpose::Translate.injects(&opted_in));
        assert!(MemoryPurpose::VoiceInput.injects(&opted_in));

        // 总开关压过一切用途。
        opted_in.set("memory.enabled", false);
        for purpose in [
            MemoryPurpose::Chat,
            MemoryPurpose::NotePanel,
            MemoryPurpose::Translate,
            MemoryPurpose::VoiceInput,
        ] {
            assert!(!purpose.injects(&opted_in), "{purpose:?}");
        }
    }

    #[test]
    fn only_ask_carries_memory_in_the_note_panel() {
        use crate::ipc::FloatingMenuAction;
        let on = luna_config::Settings::default();
        let mut off = luna_config::Settings::default();
        off.set("memory.enabled", false);
        let injects = |tag: &str, settings: &luna_config::Settings| {
            let action = FloatingMenuAction::from_tag(tag).expect(tag);
            MemoryPurpose::of_note_action(action).is_some_and(|p| p.injects(settings))
        };
        assert!(injects("ask", &on));
        assert!(!injects("ask", &off), "总开关关掉就零注入");
        for tag in [
            "summarize",
            "translate",
            "optimize",
            "proofread",
            "tone_formal",
            "tone_casual",
            "tone_concise",
            "continue",
            "table_from_text",
            "table_explain",
            "table_fill_column",
            "script_tighten",
            "script_hook",
            "script_spoken",
            "script_dictation",
            "prompter_spoken",
            "prompter_fit",
            "prompter_cues",
        ] {
            assert!(!injects(tag, &on), "{tag} 是对原文的变换，不该带记忆");
        }
    }

    #[test]
    fn excluded_items_stay_out_and_are_echoed() {
        let rows = vec![
            row("a", MemorySection::Preference, "回复用中文", 2),
            row("b", MemorySection::About, "我在做北极星项目", 1),
        ];
        let header = memory_header(true);
        let ctx = compose_memory_context(
            &rows,
            &header,
            8192,
            luna_vault::memory::RESIDENT_MAX_ITEMS,
            &["a".to_owned()],
            &HashMap::new(),
            &notices(),
        )
        .unwrap();
        let text = ctx.system_text.unwrap();
        assert!(!text.contains("回复用中文"));
        assert!(text.contains("北极星"));
        assert_eq!(ctx.info.excluded, vec!["a".to_owned()]);

        // 全部排除：不发 system 消息，但透明行仍要说这次没带。
        let all = ["a".to_owned(), "b".to_owned()];
        let ctx =
            compose_memory_context(&rows, &header, 8192, 30, &all, &HashMap::new(), &notices())
                .unwrap();
        assert!(ctx.system_text.is_none());
        assert!(ctx.info.items.is_empty());

        // 页里没有常驻条目：整个不适用。
        let people = vec![row("p", MemorySection::People, "张三是设计师", 1)];
        assert!(compose_memory_context(
            &people,
            &header,
            8192,
            30,
            &[],
            &HashMap::new(),
            &notices()
        )
        .is_none());
    }
}
