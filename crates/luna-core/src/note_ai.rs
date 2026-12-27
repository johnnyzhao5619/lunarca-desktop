//! 笔记 AI 的核心动作（PRD-06-020 / 021 / 025，TDD-17 §5.8）：动作 × 作用域 × 选项 × 正文 × 前后文
//! → Job；建议落地、输入上限与截断、前后文裁剪、光标处定稿整理。
//!
//! 纯逻辑、零 IO：桌面悬浮菜单与网页版共用这一份，同一个动作在两端发给服务端的请求体逐字节一致
//! （夹具 `tests/fixtures/note-ai-v1.json`，原生与 WASM 两端各核一遍）。设置与语言检测不进来：调用方
//! 把它们读成 [`NotePrefs`] 交进来——桌面读设置与本机检测器；网页版没有检测器，翻译方向由
//! [`web_detected_lang`] 按文字系统粗判。
//!
//! 只收核心动作。视频脚本、提词器、表格动作，以及术语表注入、记忆、会议纪要换装、长文分段归约、
//! 「只在本机处理」的判定都留在桌面——那些要么依赖桌面才有的数据，要么网页版没有这条路。

use crate::chat_wire::{build_chat_messages, JobRequestBody};
use crate::compute::{ComputeTask, TaskTable};
use crate::job::{Job, JobKind, JobOrigin, Priority, SummaryStyle, TextRef};
use crate::lang::Lang;
use crate::prompt::{Instruction, PromptRegistry, PromptScope};
use crate::translate::{
    compose_job_kind, decide_branch, langs_equal, script_hint, Detection, LangContext,
    TargetLangMode,
};
use serde::{Deserialize, Serialize};

/// 单次输入上限（字符）的**上界**。本地 LLM 上下文有限（随包引擎按档位 8k–16k token，CJK 约
/// 1 字符/token），超窗请求会被引擎拒收、外部端点则可能静默丢弃——违反 PRD-06-025「不静默截断」，
/// 故在提交前显式截断并告知用户。**有效上限由 [`input_limit`] 按当前上下文窗算**。
pub const INPUT_MAX_CHARS: usize = 12_000;

/// 选区前后上下文**每侧**上限（字符）。只改选区、前后文仅供参考（PRD-06-020 上下文策略）：它决定的是
/// 「短句润色不脱离语境」，不是「把整篇喂给模型」——本地小模型的窗口有限，云路径下它还是出域字数，
/// 故封顶且用户可关（`editor.floating_context`）。
pub const CONTEXT_MAX_CHARS: usize = 300;

/// 续写输入上限（字符）：取光标**前文的尾部**——续写只需要最近的语境，整篇前文只会把小模型的窗口挤满。
pub const CONTINUE_MAX_CHARS: usize = 1_500;

/// **有效**输入上限（字符）：按已探测的上下文窗收窄，未探测（`0`）时取封顶值。
///
/// 口径刻意保守（1 字符 ≈ 1 token，即 CJK 的最坏情形）：宁可对英文多提示一次「只处理了前 N 字」，
/// 也不让中文用户在没有任何提示的情况下丢掉后半段。留 1/4 给输出与系统提示——不留的话，输入刚好
/// 填满窗时模型一个字都写不出来。
#[must_use]
pub fn input_limit(ctx_window: u32) -> usize {
    if ctx_window == 0 {
        return INPUT_MAX_CHARS;
    }
    let usable = (ctx_window as usize / 4) * 3;
    usable.clamp(1, INPUT_MAX_CHARS)
}

/// 按字符边界截断输入；返回（截断后文本, 保留字符数——未截断为 `None`）。
#[must_use]
pub fn truncate_input(text: String, limit: usize) -> (String, Option<u32>) {
    if text.chars().count() <= limit {
        return (text, None);
    }
    let kept: String = text.chars().take(limit).collect();
    (kept, Some(u32::try_from(limit).unwrap_or(u32::MAX)))
}

/// 末尾 `max` 个字符（续写取离光标最近的前文）。
#[must_use]
pub fn tail_chars(text: &str, max: usize) -> String {
    let total = text.chars().count();
    if total <= max {
        return text.to_owned();
    }
    text.chars().skip(total - max).collect()
}

fn head_chars(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// 核心笔记 AI 动作。wire 名与桌面 `FloatingMenuAction` 的同名项一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteAction {
    Summarize,
    Translate,
    Optimize,
    Proofread,
    ToneFormal,
    ToneCasual,
    ToneConcise,
    /// 续写（光标处）：以光标前文为输入，只输出接续的内容。
    Continue,
    /// 自定义指令（亦承担结果「追问」）。
    Ask,
}

impl NoteAction {
    /// 是否是「改这一段」的改写类动作（选区里建议替换）。
    #[must_use]
    pub fn rewrites_in_place(self) -> bool {
        matches!(
            self,
            Self::Optimize
                | Self::Ask
                | Self::Proofread
                | Self::ToneFormal
                | Self::ToneCasual
                | Self::ToneConcise
        )
    }

    /// 是否带选区前后文：只给改写类，且校对除外——改正稿要与原文逐字对齐算差异，前后文只会诱使
    /// 模型多改。翻译也不带（译文要与原文一一对应，前后文只会诱使模型多译）。
    #[must_use]
    pub fn takes_context(self) -> bool {
        self.rewrites_in_place() && self != Self::Proofread
    }
}

/// 作用域：前端如实上报「用户在哪儿召唤的」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteScope {
    Selection,
    Cursor,
    Doc,
}

/// 建议的落地方式（前端摆成主按钮，用户仍可改选）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteLanding {
    Replace,
    InsertBelow,
    InsertTop,
    InsertEnd,
    InsertCursor,
}

/// 建议落地方式（PRD-06-021）：按「动作 × 作用域」定。
///
/// - 选区：改写类 → **替换**（改的就是这段）；翻译 / 总结 → **插入下方**（原文要留着，Notion / Word 同口径）。
/// - 光标处：一律 **插入此处**。
/// - 整篇：总结 → **插入顶部**（摘要放在正文前面才读得到）；其余 → **插入文末**。
///
/// 只认「是不是总结」「是不是改写」两件事，桌面的非核心动作（脚本、提词器、表格）也走这一条。
#[must_use]
pub fn landing(scope: NoteScope, summarize: bool, rewrites_in_place: bool) -> NoteLanding {
    match scope {
        NoteScope::Cursor => NoteLanding::InsertCursor,
        NoteScope::Doc if summarize => NoteLanding::InsertTop,
        NoteScope::Doc => NoteLanding::InsertEnd,
        NoteScope::Selection if rewrites_in_place => NoteLanding::Replace,
        NoteScope::Selection => NoteLanding::InsertBelow,
    }
}

/// [`landing`] 的核心动作版本。
#[must_use]
pub fn suggested_landing(action: NoteAction, scope: NoteScope) -> NoteLanding {
    landing(
        scope,
        action == NoteAction::Summarize,
        action.rewrites_in_place(),
    )
}

/// 总结风格（「要点 / 段落 / 一句话」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteSummaryStyle {
    Bullets,
    Paragraph,
    OneLine,
}

impl NoteSummaryStyle {
    /// 设置值 `editor.floating_summary_style` → 风格；认不出的按要点档。
    #[must_use]
    pub fn from_setting(value: &str) -> Self {
        match value {
            "paragraph" => Self::Paragraph,
            "one_line" => Self::OneLine,
            _ => Self::Bullets,
        }
    }

    /// 对应的 Job 事实：账本与服务端读的是 Job 形状，不是指令文本，故三档必须原样带进 Job。
    #[must_use]
    pub fn as_summary_style(self) -> SummaryStyle {
        match self {
            Self::Bullets => SummaryStyle::Bullets,
            Self::Paragraph => SummaryStyle::Paragraph,
            Self::OneLine => SummaryStyle::OneLine,
        }
    }
}

/// 选区前后段落。前端**如实切片**（纯文本，不判定取多少），裁剪与拼装在这里。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteContext {
    pub before: String,
    pub after: String,
}

impl NoteContext {
    /// 按每侧上限裁剪：前文取**尾部**（离选区最近），后文取**头部**。
    #[must_use]
    pub fn clamped(before: Option<&str>, after: Option<&str>) -> Self {
        Self {
            before: tail_chars(before.unwrap_or_default().trim(), CONTEXT_MAX_CHARS),
            after: head_chars(after.unwrap_or_default().trim(), CONTEXT_MAX_CHARS),
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    /// 上下文字符数（回执给前端标注出域字数）。
    #[must_use]
    pub fn chars(&self) -> usize {
        self.before.chars().count() + self.after.chars().count()
    }
}

/// 这一轮实际带上的前后文：开关开着、选区作用域、动作要前后文（[`NoteAction::takes_context`]）
/// 才带，并按每侧上限裁剪；否则为空。
#[must_use]
pub fn effective_context(
    enabled: bool,
    scope: NoteScope,
    takes_context: bool,
    raw: Option<&NoteContext>,
) -> NoteContext {
    if enabled && scope == NoteScope::Selection && takes_context {
        NoteContext::clamped(
            raw.map(|c| c.before.as_str()),
            raw.map(|c| c.after.as_str()),
        )
    } else {
        NoteContext::default()
    }
}

/// 调用方读好的偏好：替代桌面的设置与语言检测器。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotePrefs {
    /// 母语（`popup_translate.native_lang`）。
    pub native_lang: Lang,
    /// 默认外语（`popup_translate.default_foreign`）。
    pub default_foreign: Lang,
    /// 子菜单没点风格时用的总结风格（`editor.floating_summary_style`）。
    pub summary_style: NoteSummaryStyle,
    /// 总结语言：`native` / `default_foreign` / 语言码。
    pub summary_lang: String,
    /// 是否带选区前后文（`editor.floating_context`）。
    pub context_enabled: bool,
    /// 可靠检测到的正文语言；没有检测器或检测不可靠时为 `None`。
    #[serde(default)]
    pub detected_lang: Option<Lang>,
}

impl NotePrefs {
    #[must_use]
    pub fn lang_context(&self) -> LangContext {
        LangContext {
            native: self.native_lang.clone(),
            default_foreign: self.default_foreign.clone(),
        }
    }
}

/// 总结语言：原值 → 语言（空或 `native` = 母语，`default_foreign` = 默认外语，其余当语言码）。
#[must_use]
pub fn summary_lang(raw: &str, ctx: &LangContext) -> Lang {
    match raw.trim() {
        "" | "native" => ctx.native.clone(),
        "default_foreign" => ctx.default_foreign.clone(),
        lang => Lang::from(lang),
    }
}

/// 一次核心动作的 Job 输入（`text` 已截断，`context` 已是 [`effective_context`] 的结果）。
#[derive(Debug, Clone)]
pub struct NoteJobRequest<'a> {
    pub action: NoteAction,
    pub scope: NoteScope,
    pub text: String,
    /// 仅 `Ask` 使用。
    pub instruction: Option<&'a str>,
    pub context: &'a NoteContext,
    /// 翻译子菜单点名的目标语言；`None` 或空 = 智能双向。
    pub target_lang: Option<&'a str>,
    /// 总结子菜单点名的风格；`None` = [`NotePrefs::summary_style`]。
    pub summary_style: Option<NoteSummaryStyle>,
}

/// 构造失败的稳定码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteAiError {
    /// `Ask` 没有指令或只有空白。
    EmptyInstruction,
    /// 输入形状不对（网页版入口的 JSON 解析不了）。
    InvalidInput,
}

impl NoteAiError {
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::EmptyInstruction => "empty_instruction",
            Self::InvalidInput => "invalid_input",
        }
    }
}

/// 动作 → `JobKind`（ADR-001 主干：翻译走 `Translate`、总结走 `Summarize`，其余是带指令的 `Refine`）。
///
/// # Errors
/// [`NoteAiError::EmptyInstruction`]：`Ask` 没给指令。
pub fn job_kind(
    registry: &PromptRegistry,
    request: NoteJobRequest<'_>,
    prefs: &NotePrefs,
) -> Result<JobKind, NoteAiError> {
    let NoteJobRequest {
        action,
        scope,
        text,
        instruction,
        context,
        target_lang,
        summary_style,
    } = request;
    let detected = prefs.detected_lang.as_ref();
    Ok(match action {
        NoteAction::Summarize => {
            let lang = summary_lang(&prefs.summary_lang, &prefs.lang_context());
            let style = summary_style.unwrap_or(prefs.summary_style);
            JobKind::Summarize {
                text: TextRef::Inline(text),
                style: style.as_summary_style(),
                instruction: Some(summary_instruction(registry, style, &lang)),
            }
        }
        NoteAction::Optimize => refine(text, optimize_instruction(registry, detected, context)),
        NoteAction::Proofread => refine(text, proofread_instruction(registry, detected)),
        NoteAction::ToneFormal | NoteAction::ToneCasual | NoteAction::ToneConcise => {
            let tone = match action {
                NoteAction::ToneCasual => "tone.casual",
                NoteAction::ToneConcise => "tone.concise",
                _ => "tone.formal",
            };
            refine(text, tone_instruction(registry, tone, detected, context))
        }
        NoteAction::Continue => refine(text, continue_instruction(registry, detected)),
        NoteAction::Translate => {
            // 子菜单点名了目标语言 → 固定目标；否则智能双向。
            let mode = target_lang
                .filter(|code| !code.is_empty())
                .map_or(TargetLangMode::SmartBidirectional, |code| {
                    TargetLangMode::Fixed(Lang::from(code))
                });
            let detection = detected.map_or_else(Detection::unknown, |lang| {
                Detection::confident(lang.clone())
            });
            let branch = decide_branch(&detection, &mode, &prefs.lang_context());
            compose_job_kind(registry, &branch, None, text)
        }
        NoteAction::Ask => {
            let instruction = instruction
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .ok_or(NoteAiError::EmptyInstruction)?;
            // 光标处的自定义指令是**生成**而不是改写：给定文本只是光标前文（语境），产物是要插进
            // 光标处的新文字，绝不能把前文改一遍再吐回来。单趟渲染（`crate::prompt::render`）：
            // 用户指令里的花括号不会被二次展开。
            refine(
                text,
                if scope == NoteScope::Cursor {
                    editor_instruction(registry, "ask.cursor", &[("instruction", instruction)])
                } else {
                    editor_instruction(
                        registry,
                        "ask.selection",
                        &[
                            ("instruction", instruction),
                            ("context", &context_clause(registry, context)),
                        ],
                    )
                },
            )
        }
    })
}

fn refine(text: String, instruction: Instruction) -> JobKind {
    JobKind::Refine {
        instruction: Some(instruction),
        text: TextRef::Inline(text),
    }
}

/// 核心动作的 Job：来源 `FloatingMenu`、交互优先级（实时档与「短任务」归类都按这个来源算）。
#[must_use]
pub fn job(kind: JobKind) -> Job {
    let mut job = Job::new(kind, JobOrigin::FloatingMenu);
    job.priority = Priority::Interactive;
    job
}

/// 注册表 `editor` 域的一条**片段**模板（语言子句、语气名、上下文条款……）。
fn editor(registry: &PromptRegistry, key: &str, vars: &[(&str, &str)]) -> String {
    registry.render(PromptScope::Editor, key, vars)
}

/// 注册表 `editor` 域的一条**整句指令**（能进 `JobKind` 的那一层；类型即约束，ADR-050 ②）。
fn editor_instruction(registry: &PromptRegistry, key: &str, vars: &[(&str, &str)]) -> Instruction {
    registry.instruction(PromptScope::Editor, key, vars)
}

/// 「必须留在 X 语」子句：可靠命中即点名全称，否则「与输入同语言」。
fn lang_lock_clause(registry: &PromptRegistry, detected: Option<&Lang>) -> String {
    match detected {
        Some(lang) => editor(
            registry,
            "lang_lock.named",
            &[("lang", lang.display_name())],
        ),
        None => editor(registry, "lang_lock.same", &[]),
    }
}

/// 语言 / 字形锁定条款（优化之外的改写共用，桌面的脚本与提词器动作也用它）：点名检测到的语言
/// 全称，保持书写变体。
#[must_use]
pub fn language_lock_clause(registry: &PromptRegistry, detected: Option<&Lang>) -> String {
    editor(
        registry,
        "language_lock",
        &[("lang_clause", &lang_lock_clause(registry, detected))],
    )
}

/// 上下文条款：拼在改写指令尾部。明确「仅供参考、不得改写/重复/输出」——否则小模型会把前后文
/// 一起改了再吐出来，替换时正文就重复了。
#[must_use]
pub fn context_clause(registry: &PromptRegistry, context: &NoteContext) -> String {
    if context.is_empty() {
        return String::new();
    }
    let before = if context.before.is_empty() {
        String::new()
    } else {
        editor(registry, "context.before", &[("before", &context.before)])
    };
    let after = if context.after.is_empty() {
        String::new()
    } else {
        editor(registry, "context.after", &[("after", &context.after)])
    };
    editor(
        registry,
        "context.intro",
        &[("before", &before), ("after", &after)],
    )
}

/// 「优化/润色」指令：**语言无关地锁定输入语言与字形变体**，强制同语改写、禁翻译。
///
/// 根治「点『优化』却把选区改写成译文」：小模型（如 `qwen3:0.6b`）对全英文 system
/// prompt + 非英文输入极易把「优化」退化成「翻译」，只说 "same language" 不足以约束。
///
/// 通用适配（非只中英，避免硬编码）：
/// - **语言点名**——复用已检测源语言，可靠命中即点名其英文全称（`display_name` 覆盖检测器
///   编译进的全部 17 种语言：英/法/日/韩/德/西/俄/意/葡/阿/印地/泰/越/印尼/荷/土/中），
///   与翻译 prompt 同一显式语言策略（小模型对 "into French" 远比 "into fr" 敏感，[TDD-03 §3.3]）；
///   检测不可靠时回退「与输入同语言」。
/// - **字形/书写变体保持**——检测器只给 ISO 639-1（繁简中文同为 `zh`、西里尔/拉丁塞尔维亚语
///   同为 `sr`），故「保持与输入完全相同的书写系统与字形变体」交由**能看见输入字形的 LLM**，
///   而非在 Rust 端引入繁简字符表/转换依赖（那才是硬编码 + License 负担，ADR-005）。此约束
///   对所有语言通用，繁简中文只是最典型的一例。
///
/// 措辞全在注册表的 `editor` 域（ADR-050 修订 2026-09-05）：这里只准备变量、拼消息。
fn optimize_instruction(
    registry: &PromptRegistry,
    detected: Option<&Lang>,
    context: &NoteContext,
) -> Instruction {
    editor_instruction(
        registry,
        "optimize",
        &[
            ("lang_clause", &lang_lock_clause(registry, detected)),
            ("context", &context_clause(registry, context)),
        ],
    )
}

/// 校对指令（PRD-06-021 逐条差异的输入）：**只改错、不改写**，输出改正稿全文；前端拿
/// 改正稿与原文算字符级差异。2026-09-03 用 qwen3.5:4b 跑 20 段中英样本：纯文本改正稿
/// 20/20 干净、25 处错误修对 24 处、过度改写中位数 0；JSON 结构化反而 2/20 解析失败且
/// 慢 4 倍——故这里不要结构化输出。
fn proofread_instruction(registry: &PromptRegistry, detected: Option<&Lang>) -> Instruction {
    editor_instruction(
        registry,
        "proofread",
        &[("language_lock", &language_lock_clause(registry, detected))],
    )
}

/// 改语气指令：保持内容与事实，只换语气；`tone_key` 是 `editor.tone.*` 里的一档。
fn tone_instruction(
    registry: &PromptRegistry,
    tone_key: &str,
    detected: Option<&Lang>,
    context: &NoteContext,
) -> Instruction {
    let tone = editor(registry, tone_key, &[]);
    editor_instruction(
        registry,
        "tone",
        &[
            ("tone", &tone),
            ("language_lock", &language_lock_clause(registry, detected)),
            ("context", &context_clause(registry, context)),
        ],
    )
}

/// 续写指令（光标处）：输入是光标前文，只输出接续内容；语言锁定同优化。
fn continue_instruction(registry: &PromptRegistry, detected: Option<&Lang>) -> Instruction {
    let lang_clause = match detected {
        Some(lang) => editor(
            registry,
            "continue_lang.named",
            &[("lang", lang.display_name())],
        ),
        None => editor(registry, "continue_lang.same", &[]),
    };
    editor_instruction(registry, "continue", &[("lang_clause", &lang_clause)])
}

/// 总结指令按风格生成。
///
/// 三档都**显式写出形态**，且语言用全称：此前要点档只写 `Write the summary in zh.`
/// ——Provider 外套的通用前缀只说「concisely」，一个字没提要点，于是「要点」这一档实际
/// 从未被要求过；而 `zh` 这种代码对小模型几乎不起作用（TDD-03 §3.3，同翻译模板策略）。
fn summary_instruction(
    registry: &PromptRegistry,
    style: NoteSummaryStyle,
    lang: &Lang,
) -> Instruction {
    let key = match style {
        NoteSummaryStyle::Bullets => "summary.bullets",
        NoteSummaryStyle::Paragraph => "summary.paragraph",
        NoteSummaryStyle::OneLine => "summary.one_line",
    };
    editor_instruction(registry, key, &[("lang", lang.display_name())])
}

/// 光标处生成的定稿整理：剥掉输出开头与**输入尾部重复**的行。
///
/// 小模型对「不要重复给定文本」并不可靠——续写时常先把光标所在的标题 / 上一行再吐一遍，插入后正文
/// 里就多出一份。判据是确定性的：输出开头若与输入的最后几行（去空白后）逐行相同，就去掉这几行；最多
/// 比对 3 行，比不上即原样返回。
#[must_use]
pub fn strip_leading_overlap(input: &str, output: &str) -> String {
    let tail: Vec<&str> = input
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .rev()
        .take(3)
        .collect();
    let mut remaining = output;
    // 从离光标最近的那一行开始匹配：输出可能只重复了最后一行，也可能重复了最后两三行（顺序与输入
    // 一致）。先找输出开头命中的最远一行，再逐行往回吃。
    for start in (0..tail.len()).rev() {
        let mut probe = output;
        let mut matched = true;
        for line in tail[..=start].iter().rev() {
            if let Some(rest) = probe.trim_start().strip_prefix(line) {
                probe = rest;
            } else {
                matched = false;
                break;
            }
        }
        if matched {
            remaining = probe;
            break;
        }
    }
    remaining.trim_start_matches(['\n', '\r']).to_owned()
}

/// 网页版的一次请求（TDD-17 §5.8）：前端如实上报的事实加上读好的偏好。
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NoteAiInput {
    pub action: NoteAction,
    pub scope: NoteScope,
    pub text: String,
    #[serde(default)]
    pub instruction: Option<String>,
    /// 选区前后段落的原样切片；取不取、取多少在这里定。
    #[serde(default)]
    pub context: Option<NoteContext>,
    #[serde(default)]
    pub target_lang: Option<String>,
    #[serde(default)]
    pub summary_style: Option<NoteSummaryStyle>,
    pub prefs: NotePrefs,
    /// 权益 `compute.policy` 的原值（账户任务表）；缺席或解不出 [`TaskTable`] 时用默认表，与桌面同一回落。
    #[serde(default)]
    pub compute_policy: Option<serde_json::Value>,
}

/// 网页版直接 `POST /inference/v1/jobs` 的东西：请求体原文、建议落地、截断时保留的字数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NoteAiCloudRequest {
    /// 请求体 JSON 原文（与桌面云端 Provider 发出的字节一致）。
    pub body: String,
    pub landing: NoteLanding,
    /// 输入超上限被截断时保留的字符数；`None` = 没截断（续写取尾部不算截断）。
    pub truncated: Option<u32>,
    /// 实际发出去的字符数（正文 + 上下文），与桌面流首事实 `FloatingMenuMeta` 同一口径。
    pub sent_chars: u32,
    /// 其中上下文占的字符数。
    pub context_chars: u32,
}

/// 网页版没有语言检测器：只在智能双向翻译（没点名目标语言）时按文字系统认「这段就是母语」，于是翻向默认外语，
/// 而不是把母语原样翻回母语；别的动作不加语言锁（文字系统分不清同一字母表的语言）。桌面用本机检测器，不走这里。
#[must_use]
pub fn web_detected_lang(
    action: NoteAction,
    target_lang: Option<&str>,
    text: &str,
    prefs: &NotePrefs,
) -> Option<Lang> {
    if prefs.detected_lang.is_some()
        || action != NoteAction::Translate
        || target_lang.is_some_and(|code| !code.is_empty())
    {
        return prefs.detected_lang.clone();
    }
    script_hint(text).filter(|lang| langs_equal(lang, &prefs.native_lang))
}

/// 网页版入口：输入 → 云端请求体。只走云端（没有上下文窗可探测，上限取封顶值），整篇总结超上限时
/// 截断而不是分段归约。
///
/// # Errors
/// [`NoteAiError::EmptyInstruction`]：`Ask` 没给指令。
pub fn cloud_request(
    registry: &PromptRegistry,
    input: NoteAiInput,
) -> Result<NoteAiCloudRequest, NoteAiError> {
    let NoteAiInput {
        action,
        scope,
        text,
        instruction,
        context,
        target_lang,
        summary_style,
        mut prefs,
        compute_policy,
    } = input;
    // 续写只要最近的语境：前文取尾部，不报截断（那是「只处理了开头」的语义，与「只看结尾」相反）。
    let (text, truncated) = if text.chars().count() <= INPUT_MAX_CHARS {
        (text, None)
    } else if scope == NoteScope::Cursor || action == NoteAction::Continue {
        (tail_chars(&text, CONTINUE_MAX_CHARS), None)
    } else {
        truncate_input(text, INPUT_MAX_CHARS)
    };
    let context = effective_context(
        prefs.context_enabled,
        scope,
        action.takes_context(),
        context.as_ref(),
    );
    prefs.detected_lang = web_detected_lang(action, target_lang.as_deref(), &text, &prefs);
    let context_chars = context.chars() as u32;
    let sent_chars = text.chars().count() as u32 + context_chars;
    let kind = job_kind(
        registry,
        NoteJobRequest {
            action,
            scope,
            text,
            instruction: instruction.as_deref(),
            context: &context,
            target_lang: target_lang.as_deref(),
            summary_style,
        },
        &prefs,
    )?;
    let mut job = job(kind);
    // 桌面由队列在派发时按账户任务表定任务类（`Router::task_of`），这里是同一个函数、同一个回落。
    let quick_max = compute_policy
        .and_then(|policy| serde_json::from_value::<TaskTable>(policy).ok())
        .unwrap_or_default()
        .quick_max_chars;
    job.routing.task = Some(ComputeTask::of(
        job.kind.capability(),
        job.origin,
        job.input_chars(),
        quick_max as usize,
    ));
    let body = JobRequestBody::new(&job, build_chat_messages(registry, &job));
    Ok(NoteAiCloudRequest {
        body: serde_json::to_string(&body).map_err(|_| NoteAiError::InvalidInput)?,
        landing: suggested_landing(action, scope),
        truncated,
        sent_chars,
        context_chars,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled() -> PromptRegistry {
        PromptRegistry::bundled()
    }

    fn lang(code: &str) -> Lang {
        Lang::from(code)
    }

    /// 建议落地方式按「动作 × 作用域」定（PRD-06-021）：改这一段的替换、要留原文的插入
    /// 下方、整篇总结插顶部、光标处一律插此处。
    #[test]
    fn suggested_landing_follows_action_and_scope() {
        use NoteAction as A;
        use NoteLanding as L;
        use NoteScope as S;
        assert_eq!(suggested_landing(A::Optimize, S::Selection), L::Replace);
        assert_eq!(suggested_landing(A::Ask, S::Selection), L::Replace);
        assert_eq!(suggested_landing(A::Proofread, S::Selection), L::Replace);
        assert_eq!(suggested_landing(A::ToneFormal, S::Selection), L::Replace);
        assert_eq!(
            suggested_landing(A::Translate, S::Selection),
            L::InsertBelow
        );
        assert_eq!(
            suggested_landing(A::Summarize, S::Selection),
            L::InsertBelow
        );
        assert_eq!(suggested_landing(A::Summarize, S::Doc), L::InsertTop);
        assert_eq!(suggested_landing(A::Ask, S::Doc), L::InsertEnd);
        for action in [A::Continue, A::Ask, A::Summarize] {
            assert_eq!(suggested_landing(action, S::Cursor), L::InsertCursor);
        }
    }

    /// 上下文每侧封顶：前文取尾部、后文取头部；空白只算空。
    #[test]
    fn context_is_clamped_per_side() {
        let long: String = "a".repeat(CONTEXT_MAX_CHARS + 50);
        let before = format!("HEAD{long}");
        let after = format!("{long}TAIL");
        let context = NoteContext::clamped(Some(&before), Some(&after));
        assert_eq!(context.before.chars().count(), CONTEXT_MAX_CHARS);
        assert!(
            !context.before.starts_with("HEAD"),
            "前文应保留离选区最近的尾部"
        );
        assert_eq!(context.after.chars().count(), CONTEXT_MAX_CHARS);
        assert!(
            !context.after.ends_with("TAIL"),
            "后文应保留离选区最近的头部"
        );
        assert_eq!(context.chars(), CONTEXT_MAX_CHARS * 2);
        assert!(NoteContext::clamped(Some("  "), None).is_empty());
    }

    /// 前后文只给选区里的改写类动作（校对除外），且开关关掉即不带。
    #[test]
    fn context_goes_only_to_selection_rewrites_except_proofread() {
        let raw = NoteContext {
            before: "B".into(),
            after: "A".into(),
        };
        let with = |enabled, scope, action: NoteAction| {
            !effective_context(enabled, scope, action.takes_context(), Some(&raw)).is_empty()
        };
        assert!(with(true, NoteScope::Selection, NoteAction::Optimize));
        assert!(with(true, NoteScope::Selection, NoteAction::Ask));
        assert!(with(true, NoteScope::Selection, NoteAction::ToneConcise));
        assert!(!with(true, NoteScope::Selection, NoteAction::Proofread));
        assert!(!with(true, NoteScope::Selection, NoteAction::Translate));
        assert!(!with(true, NoteScope::Selection, NoteAction::Summarize));
        assert!(!with(true, NoteScope::Doc, NoteAction::Optimize));
        assert!(!with(false, NoteScope::Selection, NoteAction::Optimize));
    }

    #[test]
    fn input_is_truncated_at_char_boundary() {
        let short = "短文本".to_owned();
        assert_eq!(
            truncate_input(short.clone(), INPUT_MAX_CHARS),
            (short, None)
        );
        let long: String = "语".repeat(INPUT_MAX_CHARS + 5);
        let (kept, notice) = truncate_input(long, INPUT_MAX_CHARS);
        assert_eq!(kept.chars().count(), INPUT_MAX_CHARS);
        assert_eq!(notice, Some(INPUT_MAX_CHARS as u32));
    }

    /// 光标处定稿整理：输出开头重复了输入尾行（标题 / 上一行）时剥掉；不重复则原样。
    #[test]
    fn strip_leading_overlap_drops_echoed_tail_lines_only() {
        let input = "前文。\n\n## 高级技巧与扩展";
        assert_eq!(
            strip_leading_overlap(input, "## 高级技巧与扩展\n\n- 动态斜率切换"),
            "- 动态斜率切换"
        );
        assert_eq!(
            strip_leading_overlap(input, "前文。\n## 高级技巧与扩展\n正文"),
            "正文"
        );
        assert_eq!(strip_leading_overlap(input, "全新的一段。"), "全新的一段。");
        assert_eq!(strip_leading_overlap("", "任何输出"), "任何输出");
    }

    #[test]
    fn optimize_instruction_pins_detected_language_across_scripts_and_forbids_translation() {
        let registry = bundled();
        // 通用适配：任一检测语言都点名其英文全称（非只中英，避免硬编码），并保持字形变体。
        for (code, name) in [
            ("zh", "Chinese"),
            ("en", "English"),
            ("fr", "French"),
            ("ja", "Japanese"),
            ("ko", "Korean"),
            ("de", "German"),
            ("ru", "Russian"),
        ] {
            let instruction =
                optimize_instruction(&registry, Some(&lang(code)), &NoteContext::default());
            assert!(
                instruction.contains(&format!("must stay in {name}")),
                "{code} 应点名 {name}"
            );
            assert!(instruction.contains("same script and character variant"));
            assert!(instruction.contains("never translate"));
            assert!(instruction.contains("Output only"));
        }
        // 检测不可靠 → 回退「与输入同语言」通用措辞，仍保字形 + 禁翻译。
        let unknown = optimize_instruction(&registry, None, &NoteContext::default());
        assert!(unknown.contains("must stay in the same language as the input"));
        assert!(unknown.contains("same script and character variant"));
        assert!(unknown.contains("never translate"));
    }

    #[test]
    fn optimize_instruction_preserves_traditional_chinese_script() {
        // 繁简同为 ISO 639-1 `zh`，检测层无从区分；靠 prompt 的字形保持约束交 LLM 保持繁体。
        let zh = optimize_instruction(&bundled(), Some(&lang("zh")), &NoteContext::default());
        assert!(zh.contains("Traditional Chinese"));
        assert!(zh.contains("same script and character variant"));
    }

    fn input(action: NoteAction, scope: NoteScope, text: String) -> NoteAiInput {
        NoteAiInput {
            action,
            scope,
            text,
            instruction: None,
            context: None,
            target_lang: None,
            summary_style: None,
            prefs: NotePrefs {
                native_lang: lang("zh"),
                default_foreign: lang("en"),
                summary_style: NoteSummaryStyle::Bullets,
                summary_lang: "native".into(),
                context_enabled: true,
                detected_lang: None,
            },
            compute_policy: None,
        }
    }

    /// 网页版超上限：改写类截断并报保留字数；续写取尾部、不报截断；短任务按任务表归类。
    #[test]
    fn cloud_request_truncates_tails_and_classifies() {
        let registry = bundled();
        let long: String = "语".repeat(INPUT_MAX_CHARS + 5);
        let optimized = cloud_request(
            &registry,
            input(NoteAction::Optimize, NoteScope::Doc, long.clone()),
        )
        .unwrap();
        assert_eq!(optimized.truncated, Some(INPUT_MAX_CHARS as u32));
        let body: serde_json::Value = serde_json::from_str(&optimized.body).unwrap();
        assert_eq!(body["task"], "interactive", "超过短任务上限就不是短任务");

        let continued = cloud_request(
            &registry,
            input(NoteAction::Continue, NoteScope::Cursor, long),
        )
        .unwrap();
        assert_eq!(continued.truncated, None);
        let body: serde_json::Value = serde_json::from_str(&continued.body).unwrap();
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert_eq!(user.chars().count(), CONTINUE_MAX_CHARS);

        let short = cloud_request(
            &registry,
            input(NoteAction::Optimize, NoteScope::Selection, "hi".into()),
        )
        .unwrap();
        let body: serde_json::Value = serde_json::from_str(&short.body).unwrap();
        assert_eq!(body["task"], "quick");
        assert_eq!(body["service_class"], "realtime");
    }

    /// 任务表取自权益原值；解不出时回落默认表（与桌面同一回落），不让整次请求失败。
    #[test]
    fn the_quick_task_limit_comes_from_the_account_policy() {
        let registry = bundled();
        let task = |policy: Option<serde_json::Value>| {
            let mut request = input(NoteAction::Optimize, NoteScope::Selection, "hello".into());
            request.compute_policy = policy;
            let body: serde_json::Value =
                serde_json::from_str(&cloud_request(&registry, request).unwrap().body).unwrap();
            body["task"].as_str().unwrap().to_owned()
        };
        let mut table = serde_json::to_value(TaskTable::default()).unwrap();
        table["quick_max_chars"] = 3.into();
        assert_eq!(task(Some(table)), "interactive");
        assert_eq!(
            task(Some(serde_json::json!({ "quick_max_chars": 3 }))),
            "quick"
        );
        assert_eq!(task(None), "quick");
    }

    /// 没点名目标语言、也没有检测结果：认得出是母语的文字才翻向默认外语，别的照旧翻向母语、不声称来源。
    #[test]
    fn web_translate_sends_native_text_to_the_default_foreign_language() {
        let prefs = |native: &str| NotePrefs {
            native_lang: lang(native),
            default_foreign: lang(if native == "zh" { "en" } else { "zh" }),
            ..input(NoteAction::Translate, NoteScope::Selection, String::new()).prefs
        };
        let hint = |text: &str, native: &str, target: Option<&str>| {
            web_detected_lang(NoteAction::Translate, target, text, &prefs(native))
        };
        assert_eq!(hint("今天下午三点开会。", "zh", None), Some(lang("zh")));
        assert_eq!(hint("See you at three.", "en", None), Some(lang("en")));
        assert_eq!(hint("See you at three.", "zh", None), None);
        assert_eq!(hint("今天下午三点开会。", "en", None), None);
        assert_eq!(
            hint("会議は三時からです。", "zh", None),
            None,
            "带假名的是日文"
        );
        assert_eq!(
            hint("今天下午三点开会。", "zh", Some("ja")),
            None,
            "点名了目标"
        );
        assert_eq!(
            web_detected_lang(NoteAction::Optimize, None, "今天开会。", &prefs("zh")),
            None,
            "只管翻译"
        );
    }

    #[test]
    fn ask_without_instruction_is_rejected() {
        let registry = bundled();
        let mut ask = input(NoteAction::Ask, NoteScope::Selection, "sel".into());
        ask.instruction = Some("   ".into());
        assert_eq!(
            cloud_request(&registry, ask),
            Err(NoteAiError::EmptyInstruction)
        );
    }
}
