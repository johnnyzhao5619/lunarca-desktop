//! 库内检索（PRD-16 §3.2、ADR-026 ⑤⑥）：
//! 把一个**自然语言问题**变成「带出处的上下文」。
//!
//! 与 [`luna_sync_core::search`] 分工明确——那个模块面向**搜索视图**（一行查询语法、AND 语义、
//! 命中行高亮、可替换）；本模块面向**问答**：问题是一整句话，需要的是「哪几篇最相关 +
//! 每篇给一段可读摘录 + 一个能跳回去的锚」。
//!
//! ## 四条口径（都是刻意的）
//!
//! 1. **确定性管线，不是 agentic 工具调用**（ADR-026 ⑤）：词提取 → 索引粗筛 → 读文件精算
//!    → 摘录 → 预算装箱，每一步都是纯函数或确定性 IO，可无头单测、可预算、可解释。
//! 2. **索引只做粗筛、文件读取定权威**（与 [`luna_sync_core::search`] 同一条）：索引是派生数据，
//!    摘录与锚点必须对得上此刻磁盘上的字节，否则跳转会跳到错的地方。
//! 3. **禁区与索引同源**：时间码标记与结构脚手架行（转写哨兵 / 对话角色标题）不参与匹配、
//!    也不进摘录——判定复用 [`luna_sync_core::search::SearchableLine`]，不写第二份。
//! 4. **锚点是复合的、绝不写进源文件**（ADR-026 ⑥）：`{标题路径, 引文±前后文, 行提示}`
//!    按序降级解析；锚不上时如实告知「原文已改动」，**绝不静默跳到错行**。
//!
//! ## 为什么词提取要分「探测词」与「计分词」两套
//!
//! 索引侧 FTS 用的是 trigram 分词器——**少于 3 字符的词命中不了 `MATCH`**，只能退 `LIKE`
//! 全表扫描。故送进 SQL 的**探测词**以 ≥3 字符为主（CJK 取三字窗），把粗筛留在索引路径上；
//! 而读到文件之后的**计分词**可以更细（二字窗 + 整块），因为那时已经是内存里的字符串匹配，
//! 细粒度只提升准确度、不再有扫库代价。两套词表同源于一次切分，不是两套解析。
//!
//! 例外是**至多 [`MAX_BIGRAM_PROBES`] 个二字探测词**：中文实词多为两字（预算、合同、上线），
//! 只靠三字窗时，原文里没有恰好连着的那三个字就一篇都找不到（评审 2026-12-08 复现：
//! 「预算是多少」对「项目预算最终定为…」零召回）。二字词走 `LIKE` 兜底，代价是全表扫描，
//! 故只给极少几个，且只取不含功能字的二字窗；句首那一个例外（「年会在哪儿办」），那里必是词的开头。

use crate::frontmatter::{body_of, NoteStage, NoteType};
use luna_sync_core::scaffold::timecode_spans;
use luna_sync_core::search::SearchableLine;

/// 送进 SQL 粗筛的探测词上限（每个词一次索引查询，故这是扫库次数的天花板）。
pub const MAX_PROBE_TERMS: usize = 8;
/// 其中二字探测词的上限（走 `LIKE` 全表扫描，见模块文档）。
pub const MAX_BIGRAM_PROBES: usize = 3;
/// 读文件后用于计分的词上限（内存匹配，可比探测词细）。
pub const MAX_SCORE_TERMS: usize = 32;
/// 单个探测词取回的候选上限。
pub const CANDIDATES_PER_TERM: usize = 40;
/// 全部探测词合并后的候选上限（= 需要读盘的篇数天花板）。
pub const MAX_CANDIDATES: usize = 160;
/// 参与上下文的笔记数上限（默认）。总量由字数预算管，这里只防一次铺得太散；由 `evals/` 的知识库
/// 问答评测定：6 篇时跨笔记的题常漏掉其中一篇。
pub const DEFAULT_MAX_NOTES: usize = 10;
/// 全部摘录的字符预算（默认）。刻意保守——本地引擎上下文窗小，
/// 且摘录挤掉的是用户自己的对话历史。
pub const DEFAULT_CHAR_BUDGET: usize = 6_000;
/// 单段摘录的字符上限；预算小时按 [`passage_limit`] 收窄。
const MAX_PASSAGE_CHARS: usize = 1_200;
/// 再小就读不出意思了。
const MIN_PASSAGE_CHARS: usize = 240;
/// 按页切开的摘录，每段的段头大约占多少字：页短时段头比正文还长，装箱要算上。
const PAGE_HEADING_CHARS: usize = 40;
/// 同一篇最多给几段。
const MAX_PASSAGES_PER_NOTE: usize = 3;
/// 同一篇里第二、三段的命中分至少要有最高那行的这个比例，否则只是顺带提到。
const SECONDARY_HIT_FLOOR: f64 = 0.5;
/// 锚点前后文各取多少字符（够消歧即可，存长了徒增漂移面）。
const ANCHOR_CONTEXT_CHARS: usize = 48;
/// 出处芯片 hover 预览的字符上限。
const SNIPPET_CHARS: usize = 160;
/// 引文模糊匹配的最短长度——太短的引文在长文里会撞出一堆假命中。
const MIN_QUOTE_CHARS: usize = 8;

/// CJK 功能字。**只用来判定「整个 n-gram 是否全由功能字组成」，绝不用来切断词。**
///
/// 这条纪律是踩过坑立的：按功能字**切断**长句看似能得到实词，实则会毁掉大量真词——
/// 「上」在停用表里（「以上」），于是「上周」被切成孤字丢掉；「中」「关」「个」「一」
/// 同理毁掉「中国」「关系」「个人」「一致」。中文没有词边界，字级停用表只能做**过滤**
/// 不能做**切分**：两个功能字连在一起（「是什」「的了」）必然不是实词，可以安全丢弃；
/// 而只要有一个实字，这个二字窗就可能是真词，必须留下。
const CJK_FUNCTION_CHARS: &str = "的了是在和与及对于我你他她它这那些什么怎样如何为何吗呢啊吧哪个么有没不都很就也还要会能可被把让给从到向并且但而或如因所以一之其此该则由至已将中关下上以及等请帮们";

/// 英文停用词（小写比对）。只收最高频的功能词——停用词表越长越容易误伤专有名词。
const LATIN_STOP_WORDS: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "be", "been", "being", "of", "to", "in", "on",
    "at", "for", "with", "by", "from", "as", "and", "or", "but", "if", "then", "than", "that",
    "this", "these", "those", "it", "its", "i", "we", "you", "he", "she", "they", "them", "my",
    "our", "your", "their", "do", "does", "did", "done", "have", "has", "had", "what", "which",
    "who", "whom", "how", "why", "when", "where", "can", "could", "would", "should", "will",
    "shall", "may", "might", "must", "about", "into", "over", "under", "please", "me", "so",
];

/// 一次问题解析出的两套检索词（同源于一次切分，见模块文档）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryTerms {
    /// 送进索引粗筛的词（恒 ≥3 字符，走 FTS trigram 路径）。
    pub probe: Vec<String>,
    /// 读到文件后用于计分的词（更细，含二字窗）。
    pub score: Vec<String>,
}

impl QueryTerms {
    /// 无任何可用检索词（不应发起检索）。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.score.is_empty()
    }
}

/// 一个「块」被当作 CJK 处理时，短到可以整块作检索词的上限（超过即只取窗）。
const MAX_WHOLE_CHUNK_CHARS: usize = 8;

/// 从自然语言问题提取检索词。
///
/// 切分只按**标点与空白**（非字母数字非下划线即分隔符），得到「块」；块内不再切断——
/// 于是 `项目X` 这类中英混排标识符天然保持完整（切开会同时毁掉「项目」与「X」两个信号）。
/// 含 CJK 的块取整块（≤[`MAX_WHOLE_CHUNK_CHARS`]）+ 滑动二字窗（计分）+ 滑动三字窗
/// （探测）；纯 Latin 块取整词并去停用词。全由功能字组成的窗一律丢弃（见
/// [`CJK_FUNCTION_CHARS`] 的纪律说明）。
///
/// 探测词的取舍次序（截断时从尾部丢）：整块（长者先）→ 二字词（至多
/// [`MAX_BIGRAM_PROBES`] 个，按出现顺序，最后一个名额留给句首含功能字的）→ 三字窗（含功能字越少越先，同档按出现顺序）。
/// 此前三字窗按码点排序后截断，与语义无关：长句里留下「三讨论」「周和张」这类跨词窗，
/// 丢掉「项目预」，于是零召回（评审 2026-12-08 复现）。
#[must_use]
pub fn question_terms(question: &str) -> QueryTerms {
    let mut score: Vec<String> = Vec::new();
    let mut whole: Vec<String> = Vec::new();
    let mut bigrams: Vec<String> = Vec::new();
    let mut leading: Option<String> = None;
    let mut windows: Vec<String> = Vec::new();

    for chunk in split_chunks(question) {
        let chars: Vec<char> = chunk.chars().collect();
        if chars.iter().copied().any(is_cjk) {
            if (2..=MAX_WHOLE_CHUNK_CHARS).contains(&chars.len()) && !is_all_function(&chunk) {
                push_unique(&mut score, chunk.clone());
                if chars.len() >= 3 {
                    push_unique(&mut whole, chunk.clone());
                } else {
                    push_unique(&mut bigrams, chunk.clone());
                }
            }
            // 二字窗给计分（细）；不含功能字的二字窗另作二字探测词候选。
            for (at, window) in chars.windows(2).enumerate() {
                let term: String = window.iter().collect();
                if !is_all_function(&term) {
                    if function_chars(&term) == 0 {
                        push_unique(&mut bigrams, term.clone());
                    } else if at == 0 {
                        leading.get_or_insert_with(|| term.clone());
                    }
                    push_unique(&mut score, term);
                }
            }
            // 三字窗给探测（FTS trigram 可命中）。
            for window in chars.windows(3) {
                let term: String = window.iter().collect();
                if !is_all_function(&term) {
                    push_unique(&mut windows, term);
                }
            }
        } else {
            let lowered = chunk.to_lowercase();
            if lowered.chars().count() < 2 || LATIN_STOP_WORDS.contains(&lowered.as_str()) {
                continue;
            }
            push_unique(&mut score, lowered.clone());
            if lowered.chars().count() >= 3 {
                push_unique(&mut whole, lowered);
            } else {
                push_unique(&mut bigrams, lowered);
            }
        }
    }

    // 长词更具体 → 优先保留（截断时先丢最泛的）。
    sort_by_specificity(&mut score);
    score.truncate(MAX_SCORE_TERMS);
    // 两处都是稳定排序：同档保持出现顺序。
    whole.sort_by_key(|term| std::cmp::Reverse(term.chars().count()));
    windows.sort_by_key(|term| function_chars(term));
    let mut probe: Vec<String> = Vec::new();
    for term in whole
        .into_iter()
        .chain(bigrams.into_iter().take(MAX_BIGRAM_PROBES - 1))
        .chain(leading)
        .chain(windows)
    {
        push_unique(&mut probe, term);
    }
    probe.truncate(MAX_PROBE_TERMS);
    QueryTerms { probe, score }
}

/// 问数量、大小、时间的字：「有多大」「什么时候」里没有要找的东西，不算实词。
const CJK_MEASURE_CHARS: &str = "多少几大小长短远近久谁时候";

/// 一句话里能拿去找笔记的实词。「为什么？」「它有多大？」里没有，要找的东西在上一问里。
pub(crate) fn content_terms(text: &str) -> Vec<String> {
    let mut terms = question_terms(text).score;
    terms.retain(|term| {
        !term.chars().any(is_cjk)
            || term.chars().collect::<Vec<_>>().windows(2).any(|pair| {
                pair.iter().all(|c| {
                    is_cjk(*c)
                        && !CJK_FUNCTION_CHARS.contains(*c)
                        && !CJK_MEASURE_CHARS.contains(*c)
                })
            })
    });
    terms
}

/// 只含一个功能字的二字词：「年会」「上海」照样是名字。里面也有「的预」这样的碎片，不算实词，只拿去对
/// 篇名的开头：「会议上定了什么」不是在问《客户会议》。
pub(crate) fn name_terms(text: &str) -> Vec<String> {
    let mut terms = question_terms(text).score;
    terms.retain(|term| {
        term.chars().count() == 2
            && term
                .chars()
                .all(|c| is_cjk(c) && !CJK_MEASURE_CHARS.contains(c))
            && function_chars(term) == 1
    });
    terms
}

/// `names`（[`name_terms`]）里有没有这一篇的名字。
pub(crate) fn named_by(names: &[String], title: &str) -> bool {
    names.iter().any(|name| title.starts_with(name.as_str()))
}

/// 问题里有这一篇的名字，而 [`has_content_words`] 看不出来（「年会呢？」）。
#[must_use]
pub fn names_note(question: &str, title: &str) -> bool {
    named_by(&name_terms(question), title)
}

/// 这句话里有没有实词。
#[must_use]
pub fn has_content_words(question: &str) -> bool {
    !content_terms(question).is_empty()
}

/// 追问找资料用的问句，关键词与语义两路同一句（ADR-026 ⑤：确定性拼接，不做 LLM 改写）：本轮没有
/// 实词时才拼上一条用户消息。`earlier` = 前面的用户消息，近的在前。
#[must_use]
pub fn retrieval_query(question: &str, earlier: &[String]) -> String {
    match earlier.first() {
        Some(previous) if !has_content_words(question) => format!("{question}\n{previous}"),
        _ => question.to_owned(),
    }
}

/// 问的是好几处而不是正在聊的那一处。
/// shortcut: 只认这些说法，认不出时追问留在原处；真机常见别的说法再补。
const ACROSS_WORDS: &[&str] = &[
    "哪个项目",
    "哪些项目",
    "几个项目",
    "各项目",
    "各个",
    "每个",
    "所有",
    "全部",
    "其他",
    "其它",
    "别的",
    "across",
    "every",
    "each",
    "other",
    "projects",
];

/// 这句问的是不是好几处（「哪个项目的预算最高」）。
#[must_use]
pub fn asks_across(question: &str) -> bool {
    let question = question.to_lowercase();
    ACROSS_WORDS.iter().any(|word| question.contains(word))
}

/// 名字或正文里出现了几个词（`words` 已小写）。
pub(crate) fn words_in(words: &[String], text: &str) -> usize {
    let text = text.to_lowercase();
    words.iter().filter(|word| text.contains(*word)).count()
}

/// 一句话点了哪些地方的名：名字里有它的实词的文件夹，连同篇名含同一个词的笔记（主题页常在别处）；
/// 没点到文件夹就取篇名对上最多的那几篇。只装着子文件夹的（「项目」）不算一个地方。
pub(crate) fn named_places(text: &str, paths: &[&str]) -> Vec<RetrieveScope> {
    let terms = content_terms(text);
    let folders: std::collections::BTreeSet<&str> = paths
        .iter()
        .filter_map(|path| Some(path.rsplit_once('/')?.0))
        .collect();
    let mut places = Vec::new();
    let mut matched: Vec<String> = Vec::new();
    for dir in folders {
        let name = dir.rsplit('/').next().unwrap_or(dir).to_lowercase();
        let known = matched.len();
        matched.extend(terms.iter().filter(|term| name.contains(*term)).cloned());
        if matched.len() > known {
            places.push(RetrieveScope::Folder(dir.to_owned()));
        }
    }
    let by_folder = !places.is_empty();
    let words = if by_folder { &matched } else { &terms };
    let names = if by_folder {
        Vec::new()
    } else {
        name_terms(text)
    };
    let titled: Vec<(usize, &str)> = paths
        .iter()
        .filter(|path| !by_folder || !in_scope(path, &[], &places))
        .map(|path| {
            let title = luna_sync_core::links::title_of(path);
            let hits = words_in(words, &title) + usize::from(named_by(&names, &title));
            (hits, *path)
        })
        .collect();
    let most = titled.iter().map(|(hits, _)| *hits).max().unwrap_or(0);
    let enough = if by_folder { 1 } else { most.max(1) };
    let notes = titled.into_iter().filter(|(hits, _)| *hits >= enough);
    places.extend(notes.map(|(_, path)| RetrieveScope::Note(path.to_owned())));
    places
}

/// 一个 n-gram 里有几个功能字（三字窗按它排序：越少越可能落在一个实词里）。
fn function_chars(term: &str) -> usize {
    term.chars()
        .filter(|c| CJK_FUNCTION_CHARS.contains(*c))
        .count()
}

/// 整串都是功能字/数字——这种 n-gram 不可能是实词，丢弃它只减噪不减召回。
fn is_all_function(term: &str) -> bool {
    term.chars()
        .all(|c| CJK_FUNCTION_CHARS.contains(c) || c.is_ascii_digit())
}

fn sort_by_specificity(terms: &mut [String]) {
    terms.sort_by(|a, b| {
        b.chars()
            .count()
            .cmp(&a.chars().count())
            .then_with(|| a.cmp(b))
    });
}

fn push_unique(out: &mut Vec<String>, value: String) {
    if !value.is_empty() && !out.contains(&value) {
        out.push(value);
    }
}

/// 按标点与空白切块；块内一律不切（中英混排标识符如 `项目X` 保持完整）。
fn split_chunks(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in input.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// CJK 表意文字（含扩展 A 与兼容区）与日文假名——判定只服务「要不要按字切窗」，
/// 故把同样无词边界的假名一并纳入。
fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3040..=0x30FF      // 平假名 / 片假名
        | 0x3400..=0x4DBF    // CJK 扩展 A
        | 0x4E00..=0x9FFF    // CJK 基本区
        | 0xF900..=0xFAFF    // CJK 兼容表意
    )
}

/// 复合锚（ADR-026 ⑥）：**记录**在派生层，**绝不写进源文件**。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Anchor {
    /// 从文首到该位置的标题路径（`["项目 X", "本周进展"]`）。
    pub heading_path: Vec<String>,
    /// 引文（摘录首行的规范化文本）。
    pub quote: String,
    /// 引文之前的上下文（消歧用）。
    pub prefix: String,
    /// 引文之后的上下文（消歧用）。
    pub suffix: String,
    /// 行提示（1-based，相对整篇文件；**只是提示**，解析时最后才用）。
    pub line_hint: u32,
    /// 生成锚点时源笔记正文的指纹。只用于归档后判断来源是否发生过变化，不参与定位。
    pub source_hash: String,
}

/// 锚点解析结果。区分「找到了」与「只能给个大概」——后者必须如实告知用户。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorHit {
    /// 引文在原处（含前后文一致）。
    Exact(u32),
    /// 引文找到了，但位置移动过（编辑导致行号漂移）——跳转照常准确。
    Moved(u32),
    /// 引文没了，只能定位到它所属的标题。
    Heading(u32),
    /// 完全锚不上：原文已改动。
    Lost,
}

impl AnchorHit {
    /// 可跳转的行号（1-based）；[`AnchorHit::Lost`] 无行号。
    #[must_use]
    pub fn line(self) -> Option<u32> {
        match self {
            Self::Exact(line) | Self::Moved(line) | Self::Heading(line) => Some(line),
            Self::Lost => None,
        }
    }

    /// 是否精确命中引文——`false` 即须向用户如实说明「原文已改动」。
    #[must_use]
    pub fn is_exact(self) -> bool {
        matches!(self, Self::Exact(_) | Self::Moved(_))
    }
}

/// 笔记的日期（`YYYY-MM-DD`）。录音、速记等记了创建时间；手写的笔记没有，只知道最后改动日。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassageDate {
    Created(String),
    Edited(String),
}

/// 一段摘录（= 一条出处）。
#[derive(Clone, Debug, PartialEq)]
pub struct Passage {
    /// 笔记相对路径。
    pub path: String,
    /// 标题（= 文件名 stem）。
    pub title: String,
    /// 笔记类型 kebab 键（前端按此分「知识 / 资料」呈现，判定在 Rust）。
    pub note_type: String,
    /// 这条出处**来自记录**吗（ADR-086 / PRD-16-041）：引用标注与透明行分组的事实来源。
    /// 判定在 Rust（[`crate::NoteStage`]），前端只渲染。
    pub draft: bool,
    /// 摘录所在的小节（`["预算", "推广"]`）；给的是整篇，或就从小节标题开始时为空。
    pub section: Vec<String>,
    /// 出自 PDF 时，这一段在第几页：一段只属于一页（ADR-164 ⑧）。
    pub page: Option<u32>,
    /// 这篇的日期（命令层写进段头，模型据此分辨先后）。
    pub date: Option<PassageDate>,
    /// 摘录正文（已剥时间码、已去脚手架行）。
    pub text: String,
    /// 主题页摘录里带上的原句出自哪些笔记。
    pub quoted: Vec<String>,
    /// 复合锚。
    pub anchor: Anchor,
    /// 相关度（越大越相关）。
    pub score: f64,
}

impl Passage {
    /// 排名阶段只知道「哪一篇、多相关」；摘录等入选之后再取（[`note_passages`]）。
    #[must_use]
    pub fn ranked(
        path: &str,
        title: &str,
        note_type: NoteType,
        stage: NoteStage,
        score: f64,
    ) -> Self {
        Self {
            path: path.to_owned(),
            title: title.to_owned(),
            note_type: note_type.key().to_owned(),
            draft: stage.is_draft(),
            section: Vec::new(),
            page: None,
            date: None,
            text: String::new(),
            quoted: Vec::new(),
            anchor: Anchor::default(),
            score,
        }
    }

    /// hover 预览用的短摘要。
    #[must_use]
    pub fn snippet(&self) -> String {
        truncate_chars(&self.text.replace('\n', " "), SNIPPET_CHARS)
    }
}

/// 一次检索的结果。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Retrieval {
    /// 入选的摘录（按相关度降序，编号即出处序号）。
    pub passages: Vec<Passage>,
    /// 实际读盘打分的候选篇数（= 界面上的「已检索 N 篇」）。
    pub scanned: u32,
    /// 候选触顶——结果不完整，UI 须如实提示。
    pub truncated: bool,
    /// 随摘录发出的「人与项目」条目 id（ADR-185 ⑬ 用量信号）。
    pub memory_ids: Vec<String>,
    /// 摘录里有「只在本机处理」的内容（ADR-042 ①）：用它的任务只能在本机跑。
    pub local_only: bool,
    /// `@` 点名的某一篇标了「只在本机处理」，这次会离开本机，所以没有纳入。
    pub named_local_only: bool,
}

/// 一次 `@` 提及框定的检索范围（PRD-16-009）。
///
/// 三种形态对应用户脑子里已有的三个概念（某一篇 / 某个文件夹 / 某个标签），**不发明
/// 第四种**——`@` 的语义之所以零教学成本，正因为它指的就是库里看得见的那些东西。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RetrieveScope {
    /// 某一篇笔记（相对路径）。
    Note(String),
    /// 某个文件夹（相对路径，含子孙）。
    Folder(String),
    /// 某个标签（含子标签，`项目` 覆盖 `项目/luna`）。
    Tag(String),
}

/// 检索选项。**默认值即产品默认口径**（PRD-16-008），覆盖项由命令层按用户此刻的
/// 显式动作传入，不落设置。
#[derive(Clone, Debug)]
pub struct RetrieveOptions {
    /// 参与上下文的笔记数上限。
    pub max_notes: usize,
    /// 全部摘录的字符预算。
    pub char_budget: usize,
    /// 临时纳入对话笔记（透明行内的一次性动作，PRD-16-008）。
    pub include_chat: bool,
    /// 本次**整组排除记录态**（透明行内的一次性动作，PRD-16-041）。
    ///
    /// 与 `include_chat` 同为透明行上的口径翻转，方向相反：一次查询有效、**不改设置**。
    /// 之所以必须由 Rust 承担而不能让前端筛掉已返回的命中——「排除这一组并重答」要的是
    /// **重新检索**，前端只能删掉它看得见的那几条，库里其余记录态照样会在下一轮补位。
    pub exclude_drafts: bool,
    /// 本次剔除的笔记路径（透明行内「不要这篇」，PRD-16-006）。
    pub excluded: Vec<String>,
    /// 本次 `@` 提及框定的范围（空 = 全库，PRD-16-009）。多条取**并集**——
    /// `@工作 @项目 X` 读作"在这两处里找"，取交集会让第二次提及把结果清空。
    pub scope: Vec<RetrieveScope>,
    /// 只在这个空间（库顶层的一个文件夹）里找（ADR-195 ⑦）；`None` = 不分空间。用 `@` 另定了
    /// 范围时由调用方给 `None`。
    pub space: Option<String>,
    /// 这段对话里点过名、不在 `space` 里的笔记：照样参与，追问才接得上。
    pub carried: Vec<String>,
    /// **已算好的**语义命中（按相似度降序，ADR-027 / PRD-16-028）。
    ///
    /// 由调用方（命令层）先跑一次嵌入 + 内存余弦得到——`luna-vault` 不认识 Provider，
    /// 也不做 async（依赖方向：只依赖 `luna-core`，TDD-00 §3）。故这里收的是**结果**
    /// 而不是"去算一下"。
    ///
    /// **空 = 纯关键词检索，行为与批次 1 逐字节一致**（缺模型/关闭语义时的降级路径
    /// 必须是"什么都没变"，而不是"另一套排序"，PRD-16-029）。
    pub semantic: Vec<crate::semantic::SemanticHit>,
    /// 主题页里出处已失效的声明在摘录中的行内说明（K4）；空即不加注。文案随界面语言，
    /// 由命令层给——`luna-vault` 不认识 i18n。
    pub claim_notices: ClaimNotices,
    /// 对话里前面的用户消息，近的在前（追问检索，[`retrieval_query`]）；空 = 单问。
    pub earlier: Vec<String>,
    /// 逐条检索记忆页「人与项目」节（ADR-185）；记忆总开关关掉时调用方给 `false`。
    pub memory: bool,
    /// 结果会离开本机：标了「只在本机处理」的笔记与由它派生的内容一概不进结果（ADR-042 ①）。
    pub skip_local_only: bool,
}

/// 主题页声明的行内说明文案（每种情况一句，结尾自带分隔）：出处已失效，或本页对它有
/// 分歧说法——模型据此不把它当作当前已核实、无争议的事实。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClaimNotices {
    /// 来源正文已不是引用时的那一版。
    pub source_changed: String,
    /// 来源已不存在。
    pub missing: String,
    /// 本页对这条有分歧说法（分歧本身与它所并列的原说法都标）；不判定哪边对。
    pub conflict: String,
}

impl ClaimNotices {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.source_changed.is_empty() && self.missing.is_empty() && self.conflict.is_empty()
    }
}

impl RetrieveOptions {
    /// 这一篇能不能参与：在限定的空间里，或者对话里已经点过它的名。
    #[must_use]
    pub fn in_space(&self, path: &str) -> bool {
        self.space.as_deref().is_none_or(|space| {
            crate::graph::scope_covers(space, path) || self.carried.iter().any(|note| note == path)
        })
    }
}

impl Default for RetrieveOptions {
    fn default() -> Self {
        Self {
            max_notes: DEFAULT_MAX_NOTES,
            char_budget: DEFAULT_CHAR_BUDGET,
            include_chat: false,
            exclude_drafts: false,
            excluded: Vec::new(),
            scope: Vec::new(),
            space: None,
            carried: Vec::new(),
            semantic: Vec::new(),
            claim_notices: ClaimNotices::default(),
            earlier: Vec::new(),
            memory: false,
            skip_local_only: false,
        }
    }
}

/// 某篇笔记是否落在 `@` 框定的范围内（PRD-16-009，判定在 Rust——前端只搬运提及）。
///
/// `tags` 是该篇的全部标签（含 AI 标注，与检索同池）。标签比对**大小写不敏感且认子标签**，
/// 与标签面板/图谱同一口径；文件夹认前缀（含子孙）。
#[must_use]
pub fn in_scope(path: &str, tags: &[String], scope: &[RetrieveScope]) -> bool {
    if scope.is_empty() {
        return true;
    }
    scope.iter().any(|entry| match entry {
        RetrieveScope::Note(target) => path == target,
        RetrieveScope::Folder(dir) => {
            let dir = dir.trim_end_matches('/');
            dir.is_empty() || path.starts_with(&format!("{dir}/"))
        }
        RetrieveScope::Tag(tag) => tags.iter().any(|owned| {
            owned.eq_ignore_ascii_case(tag)
                || owned
                    .split_at_checked(tag.len())
                    .is_some_and(|(head, rest)| {
                        head.eq_ignore_ascii_case(tag) && rest.starts_with('/')
                    })
        }),
    })
}

/// 这一篇是否参与本轮问答检索——**两根轴上的两道闸门，只有这一处**。
///
/// **来源轴（ADR-026 ②b）**：默认排除对话笔记——它是 AI 产物的镜像，作为事实源即
/// 「AI 引用 AI」自证闭环；而资料层（录音/转写）**必须在**，它们才是原文。
/// `include_chat` 为真时（用户在透明行里显式纳入这一次）对话笔记照常参与。
///
/// **成熟度轴（PRD-16-041）**：记录态默认**参与**——它们是用户之言，不进默认排除集；
/// 只有用户在透明行里显式「排除记录并重答」（`exclude_drafts`）时才整组退场。
/// 平时它只是降权（[`stage_weight`]），**降权不排除**。
#[must_use]
pub fn allows_grounding(note_type: NoteType, stage: NoteStage, options: &RetrieveOptions) -> bool {
    if stage.is_draft() && options.exclude_drafts {
        return false;
    }
    match note_type {
        NoteType::Chat => options.include_chat,
        _ => true,
    }
}

/// 资料区的相关度权重：**降权不排除**（与 ADR-024 搜索分组同一口径）——
/// 转写可查是核心价值，但同等相关时知识笔记该排在前面。
const SOURCE_MATERIAL_WEIGHT: f64 = 0.85;
/// 记录态的相关度权重（PRD-16-041）：同样**降权不排除**——记录是用户之言，不是 `chat`
/// 那种「AI 引用 AI」的自证闭环，故不进默认排除集；但同一事实同时存在于记录与知识时，
/// 回答该优先引用已经沉淀过的那一篇。
///
/// **只是权重，不是阈值**：ADR-027 ④ 明令不设绝对分数阈值，降权的全部作用是让记录态
/// 在各路排序里**让位**，融合名次随之下滑（RRF 是重排而非过滤）。一旦某轮里只有记录态
/// 有话说，它照样进得了上下文——那正是"降权不排除"与"永远搜不到"的分界。
///
/// > 假设：取 0.92（理由：需求只给了「降权」的方向没给数值。ADR-086 ③ 的总原则是
/// > 「记录态介于资料与知识之间」，故权重取在 `SOURCE_MATERIAL_WEIGHT` 与 1.0 之间；
/// > 偏向 1.0 一侧是因为记录终究是用户亲手写的，惩罚该比机器产物轻。真机反馈后再议）。
const DRAFT_WEIGHT: f64 = 0.92;

/// 记录层三态各自的相关度权重——**问答检索里唯一一处**把 stage 换算成分数的地方。
fn stage_weight(stage: NoteStage) -> f64 {
    match stage {
        NoteStage::SourceMaterial => SOURCE_MATERIAL_WEIGHT,
        NoteStage::Draft => DRAFT_WEIGHT,
        NoteStage::Knowledge => 1.0,
    }
}
/// 标题命中的加权（标题是作者亲手写的主题声明，比正文任一处都更有信号）。
const TITLE_HIT_WEIGHT: f64 = 3.0;

/// BM25 参数（业界通行默认值）。
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;

/// 候选集上的词统计（BM25 的 idf 与平均篇长）。[`crate::Vault::retrieve`] 读完候选后算一次。
#[derive(Clone, Debug)]
pub struct TermStats {
    /// 与计分词一一对应。
    idf: Vec<f64>,
    /// `None` = 不做篇长归一（单篇打分没有可比的集合）。
    avg_len: Option<f64>,
}

impl TermStats {
    /// 没有集合可比时：idf 恒 1、不做篇长归一。
    #[must_use]
    pub fn neutral(terms: usize) -> Self {
        Self {
            idf: vec![1.0; terms],
            avg_len: None,
        }
    }

    /// 在候选笔记上统计。idf 取 Lucene 的非负形式 `ln(1 + (N − df + 0.5) / (df + 0.5))`：
    /// 候选里篇篇都有的词趋近于零，但不为零（命中与否照旧成立）。
    /// shortcut: 出现与否按小写子串判，与逐行计分的折叠规则（全半角等）不完全一致；只影响权重，
    /// 不影响命中。
    #[must_use]
    pub fn from_notes(terms: &[String], contents: &[&str]) -> Self {
        let bodies: Vec<String> = contents
            .iter()
            .map(|content| body_of(content).to_lowercase())
            .collect();
        let n = bodies.len() as f64;
        let idf = terms
            .iter()
            .map(|term| {
                let term = term.to_lowercase();
                let df = bodies.iter().filter(|body| body.contains(&term)).count() as f64;
                (1.0 + (n - df + 0.5) / (df + 0.5)).ln()
            })
            .collect();
        let total: usize = bodies.iter().map(|body| body.chars().count()).sum();
        let avg_len = (!bodies.is_empty()).then(|| (total as f64 / n).max(1.0));
        Self { idf, avg_len }
    }

    /// `name`（已转小写）里出现过的词不再计分。
    fn ignoring(&self, terms: &[String], name: &str) -> Self {
        let mut stats = self.clone();
        for (idf, term) in stats.idf.iter_mut().zip(terms) {
            if name.contains(&term.to_lowercase()) {
                *idf = 0.0;
            }
        }
        stats
    }

    fn weight(&self, index: usize, term: &str) -> f64 {
        term_weight(term) * self.idf.get(index).copied().unwrap_or(1.0)
    }

    fn bm25(&self, terms: &[String], tf: &[usize], len: usize) -> f64 {
        let norm = self
            .avg_len
            .map_or(1.0, |avg| 1.0 - BM25_B + BM25_B * len as f64 / avg);
        terms
            .iter()
            .zip(tf)
            .enumerate()
            .filter(|(_, (_, &tf))| tf > 0)
            .map(|(i, (term, &tf))| {
                let tf = tf as f64;
                self.weight(i, term) * tf * (BM25_K1 + 1.0) / (tf + BM25_K1 * norm)
            })
            .sum()
    }
}

/// 给一篇笔记打分（BM25 + 标题加权 + 成熟度降权）；`None` = 一个计分词都没命中。
///
/// 此前整篇分 = 各行命中分之和，篇幅越长分越高：两字词探测把满篇「项目」「预算」的长周报
/// 带进候选后，它们稳压专讲这件事的短笔记（万篇合成库复现，评审 2026-12-08）。改为业界通行
/// 的 BM25：候选里篇篇都有的词 idf 趋零，词频饱和，按篇长归一。
///
/// `content` 是**此刻磁盘上的完整文件内容**（含 frontmatter）。
#[must_use]
pub fn note_score(
    title: &str,
    stage: NoteStage,
    content: &str,
    terms: &[String],
    stats: &TermStats,
) -> Option<f64> {
    let body = body_of(content);
    let title_lower = title.to_lowercase();
    let mut score = 0.0f64;
    for (i, term) in terms.iter().enumerate() {
        if title_lower.contains(&term.to_lowercase()) {
            score += TITLE_HIT_WEIGHT * stats.weight(i, term);
        }
    }
    let lines: Vec<&str> = body.split('\n').map(strip_cr).collect();
    let (line_scores, tf) = line_hits(&lines, terms, stats);
    score += stats.bm25(terms, &tf, body.chars().count());
    (score > 0.0 || line_scores.iter().any(|s| *s > 0.0)).then(|| score * stage_weight(stage))
}

/// 逐行命中分（= 命中词权重之和）与各词的总词频。
fn line_hits(lines: &[&str], terms: &[String], stats: &TermStats) -> (Vec<f64>, Vec<usize>) {
    let mut tf = vec![0usize; terms.len()];
    let scores = lines
        .iter()
        .map(|line| {
            let searchable = SearchableLine::new(line, false);
            let mut score = 0.0;
            for (i, term) in terms.iter().enumerate() {
                let hits = searchable.find_all(term).count();
                if hits > 0 {
                    tf[i] += hits;
                    // 同一行内重复命中收益递减：一行说十遍不比说一遍更相关。
                    score += stats.weight(i, term) * (1.0 + (hits as f64 - 1.0) * 0.25);
                }
            }
            score
        })
        .collect();
    (scores, tf)
}

/// 单段摘录的上限跟着总预算收窄：4K 窗的本机模型也得放得下四五段，不能让一篇占满。
#[must_use]
pub fn passage_limit(char_budget: usize) -> usize {
    (char_budget / 5).clamp(MIN_PASSAGE_CHARS, MAX_PASSAGE_CHARS)
}

/// 一篇里要给模型看的一段：正文行下标 `[start, end)`，`focus` 是锚点钉住的那一行。
#[derive(Clone, Copy, Debug)]
struct Window {
    start: usize,
    end: usize,
    focus: usize,
}

/// 从一篇已入选的笔记里取摘录，最相关的在前。
///
/// 整篇不超过 `limit` 就整篇给；否则以命中处为中心取所在小节，小节太长再往两头各取一截，
/// 同一篇至多 [`MAX_PASSAGES_PER_NOTE`] 段，挨着的并成一段。命中处有两个来源：计分词所在的行，
/// 与 `semantic_lines`（语义命中分片的起始行，相对整篇文件）——后者存在的理由正是找到
/// 字面上一个词都没命中的笔记，不能再拿词命中去卡它。两者都没有时从正文开头给起。
#[must_use]
pub fn note_passages(
    seed: &Passage,
    content: &str,
    terms: &[String],
    stats: &TermStats,
    semantic_lines: &[u32],
    limit: usize,
) -> Vec<Passage> {
    let body = body_of(content);
    let base_line = crate::frontmatter::body_base_line(content);
    let lines: Vec<&str> = body.split('\n').map(strip_cr).collect();
    let ranked_by = |stats: &TermStats| {
        let (scores, _) = line_hits(&lines, terms, stats);
        let mut ranked: Vec<usize> = (0..lines.len()).filter(|i| scores[*i] > 0.0).collect();
        ranked.sort_by(|a, b| {
            scores[*b]
                .partial_cmp(&scores[*a])
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let best = ranked.first().map_or(0.0, |i| scores[*i]);
        ranked.retain(|i| scores[*i] >= best * SECONDARY_HIT_FLOOR);
        ranked
    };
    // 篇名里的词说的是哪一篇，不是哪一段：先按其余的词排，整句都算的排在后面补位。只看整句的话，
    // 「某项目的滞纳金怎么定」里项目名占了大半个问题，开头的标题行总是赢，讲滞纳金的那一节进不来。
    let heading = lines.iter().find_map(|line| parse_heading(line));
    let name = format!(
        "{}\n{}",
        seed.title,
        heading.map_or(String::new(), |(_, text)| text)
    );
    let mut ranked = ranked_by(&stats.ignoring(terms, &name.to_lowercase()));
    ranked.extend(ranked_by(stats));
    // 分片行号来自建索引那一刻；笔记之后被改短是常态，钳回正文范围。
    let semantic: Vec<usize> = semantic_lines
        .iter()
        .map(|line| {
            (*line as usize)
                .saturating_sub(base_line + 1)
                .min(lines.len().saturating_sub(1))
        })
        .collect();
    let first = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(0);

    let mut windows: Vec<Window> = Vec::new();
    if readable(&lines).chars().count() <= limit {
        let focus = ranked
            .first()
            .or(semantic.first())
            .copied()
            .unwrap_or(first);
        windows.push(Window {
            start: 0,
            end: lines.len(),
            focus,
        });
    } else {
        let rounds = ranked.len().max(semantic.len()).max(1);
        let hits = (0..rounds).flat_map(|i| {
            [
                ranked.get(i).map(|line| (*line, false)),
                semantic.get(i).map(|line| (*line, true)),
            ]
        });
        let mut hits: Vec<(usize, bool)> = hits.flatten().collect();
        if hits.is_empty() {
            hits.push((first, true));
        }
        for (line, downward) in hits {
            if windows.len() >= MAX_PASSAGES_PER_NOTE {
                break;
            }
            if windows.iter().any(|w| (w.start..w.end).contains(&line)) {
                continue;
            }
            let window = window_around(&lines, line, downward, limit, &windows);
            // 紧挨着的两段合起来仍放得下就并成一段：断成两条出处只会让读的人多跳一次。
            let near = windows.iter_mut().find(|w| {
                (w.end == window.start || window.end == w.start)
                    && readable(&lines[w.start.min(window.start)..w.end.max(window.end)])
                        .chars()
                        .count()
                        <= limit
            });
            match near {
                Some(near) => {
                    near.start = near.start.min(window.start);
                    near.end = near.end.max(window.end);
                }
                None => windows.push(window),
            }
        }
    }
    let paged = is_pdf(content);
    windows
        .into_iter()
        .flat_map(|window| by_page(&lines, window, paged))
        .filter_map(|part| passage_of(seed, &lines, part, base_line, body, terms, limit))
        .collect()
}

/// 导入自 PDF 的文档笔记：只有它的 `#page=` 行是页标，别的笔记里那是用户自己写的链接。
fn is_pdf(content: &str) -> bool {
    crate::read_luna(content)
        .original
        .is_some_and(|original| original.format == "pdf")
}

/// 把一截按页标切成每页一截：一条出处只说得出一个页码。含命中行的那页在前；只有标题或没有字的不要。
/// 没有页标就原样一截。
fn by_page(lines: &[&str], window: Window, paged: bool) -> Vec<(Option<u32>, Window)> {
    // 每页从页标的下一行开始；页标之前是标题与导入提示，不属于哪一页。
    let mut pages = vec![(None, 0)];
    if paged {
        pages.extend((0..window.end).filter_map(|line| {
            let page = crate::quote::page_mark(lines[line])?;
            Some((Some(page), line + 1))
        }));
    }
    if pages.len() == 1 {
        return vec![(None, window)];
    }
    let is_text =
        |line: &usize| !lines[*line].trim().is_empty() && parse_heading(lines[*line]).is_none();
    let mut parts = Vec::new();
    for (at, (page, first)) in pages.iter().enumerate() {
        let next = pages.get(at + 1).map_or(window.end, |(_, next)| next - 1);
        let (start, end) = (window.start.max(*first), window.end.min(next));
        let Some(opening) = (start..end).find(is_text) else {
            continue;
        };
        let hit = (first.saturating_sub(1)..next).contains(&window.focus);
        let focus = if hit && is_text(&window.focus) && window.focus >= start {
            window.focus
        } else {
            opening
        };
        let part = (*page, Window { start, end, focus });
        if hit {
            parts.insert(0, part);
        } else {
            parts.push(part);
        }
    }
    parts
}

/// 点名的那一篇（PRD-16-009）：放得下就给全文，放不下给标题提纲加最相关的几节；问题里没有
/// 可找的词（「总结这篇」）时各节开头平均分。
#[must_use]
pub fn named_note_passages(
    seed: &Passage,
    content: &str,
    terms: &[String],
    stats: &TermStats,
    semantic_lines: &[u32],
    budget: usize,
) -> Vec<Passage> {
    let body = body_of(content);
    let base_line = crate::frontmatter::body_base_line(content);
    let lines: Vec<&str> = body.split('\n').map(strip_cr).collect();
    if readable(&lines).chars().count() <= budget {
        return note_passages(seed, content, terms, stats, semantic_lines, budget);
    }
    let mut out = Vec::new();
    let headings: Vec<usize> = (0..lines.len())
        .filter(|i| parse_heading(lines[*i]).is_some())
        .collect();
    if headings.len() > 1 {
        let outline: Vec<&str> = headings.iter().map(|i| lines[*i].trim()).collect();
        out.push(Passage {
            text: truncate_chars(&outline.join("\n"), budget / 5),
            anchor: capture_anchor(&lines, headings[0], base_line, body),
            ..seed.clone()
        });
    }
    let outlined = out.len();
    let limit = passage_limit(budget);
    if !semantic_lines.is_empty() || line_hits(&lines, terms, stats).1.iter().any(|n| *n > 0) {
        out.extend(note_passages(
            seed,
            content,
            terms,
            stats,
            semantic_lines,
            limit,
        ));
    }
    // 余下的地方铺开：先保证最上层的每一节都有一截（一节里塞了几十条日记，也不能把别的节挤掉），
    // 多出来的名额再从其余分片里隔着取。
    let used: usize = out.iter().map(|p| p.text.chars().count()).sum();
    let room = budget.saturating_sub(used);
    let level = |i: &usize| parse_heading(lines[*i]).map(|(level, _)| level);
    let mut sections: Vec<usize> = (1..=6)
        .map(|top| {
            headings
                .iter()
                .copied()
                .filter(|i| level(i) == Some(top))
                .collect()
        })
        .find(|at: &Vec<usize>| at.len() > 1)
        .unwrap_or_default();
    let opening = sections.first().copied().unwrap_or(0);
    let rest: Vec<usize> = crate::chunk::chunk_note(content, crate::chunk::BGE_M3_CHUNK_POLICY)
        .iter()
        .map(|chunk| (chunk.line_start as usize).saturating_sub(base_line + 1))
        .map(|line| line.min(lines.len() - 1))
        .filter(|line| *line >= opening && !sections.contains(line))
        .collect();
    if lines[..opening]
        .iter()
        .any(|line| !line.trim().is_empty() && parse_heading(line).is_none())
    {
        sections.insert(0, 0);
    }
    let slots = (room / MIN_PASSAGE_CHARS).min(sections.len() + rest.len());
    let mut starts = spread(&sections, slots);
    starts.extend(spread(&rest, slots - starts.len()));
    starts.sort_unstable();
    let taken = out.len();
    let paged = is_pdf(content);
    for start in starts {
        let each = (room / slots).min(limit);
        let window = window_around(&lines, start, true, each, &[]);
        let parts = by_page(&lines, window, paged).into_iter();
        for passage in
            parts.filter_map(|part| passage_of(seed, &lines, part, base_line, body, terms, each))
        {
            // 开头几十字一样才算已经给过：只比标题行，几节同名的「讨论」会被当成一节。
            let head: String = passage.text.chars().take(40).collect();
            if !out[outlined..taken].iter().any(|p| p.text.contains(&head)) {
                out.push(passage);
            }
        }
    }
    out
}

/// 从 `items` 里隔着取至多 `count` 个，保持先后。
fn spread(items: &[usize], count: usize) -> Vec<usize> {
    let count = count.min(items.len());
    (0..count).map(|i| items[i * items.len() / count]).collect()
}

/// 命中行所在的小节；小节比 `limit` 长就从命中行往外取，`downward` = 只往下（分片从这行开始）。
/// 不越过已经取走的段。
fn window_around(
    lines: &[&str],
    focus: usize,
    downward: bool,
    limit: usize,
    taken: &[Window],
) -> Window {
    let floor = taken
        .iter()
        .filter(|w| w.end <= focus)
        .map(|w| w.end)
        .max()
        .unwrap_or(0);
    let ceil = taken
        .iter()
        .filter(|w| w.start > focus)
        .map(|w| w.start)
        .min()
        .unwrap_or(lines.len());
    let heading = |i: &usize| parse_heading(lines[*i]).is_some();
    let section_start = (floor..=focus).rev().find(heading).unwrap_or(floor);
    // 命中的是一行光秃秃的标题时，一直取到它下面有正文的那一节为止。
    let text_from = (section_start..ceil)
        .find(|i| !lines[*i].trim().is_empty() && !heading(i))
        .unwrap_or(ceil);
    let section_end = (text_from.max(focus) + 1..ceil)
        .find(heading)
        .unwrap_or(ceil);
    let size = |start: usize, end: usize| readable(&lines[start..end]).chars().count();
    if size(section_start, section_end) <= limit {
        return Window {
            start: section_start,
            end: section_end,
            focus,
        };
    }
    // 标题下面那一段再长也要带上（由调用方截断）：只给一行标题等于没给。
    let mut start = focus;
    let mut end = if heading(&focus) {
        (text_from + 1).min(section_end)
    } else {
        focus + 1
    };
    loop {
        let down = end < section_end && size(start, end + 1) <= limit;
        if down {
            end += 1;
        }
        let up = !downward && start > section_start && size(start - 1, end) <= limit;
        if up {
            start -= 1;
        }
        if !down && !up {
            return Window { start, end, focus };
        }
    }
}

fn passage_of(
    seed: &Passage,
    lines: &[&str],
    (page, window): (Option<u32>, Window),
    base_line: usize,
    body: &str,
    terms: &[String],
    limit: usize,
) -> Option<Passage> {
    let text = readable(&lines[window.start..window.end]);
    if text.is_empty() {
        return None;
    }
    // 从标题行开始的段自己就写着小节名，段头只补它的上级。
    let first = (window.start..window.end).find(|i| !lines[*i].trim().is_empty());
    let mut section = heading_path_at(lines, window.start);
    if window.start == 0 {
        section.clear();
    } else if first.is_some_and(|i| parse_heading(lines[i]).is_some()) {
        section = heading_path_at(lines, first.unwrap_or(window.start));
        section.pop();
    }
    section.retain(|heading| heading != &seed.title);
    Some(Passage {
        section,
        page,
        text: clip_around_hit(&text, terms, limit),
        anchor: capture_anchor(lines, window.focus, base_line, body),
        ..seed.clone()
    })
}

/// 一行就超长（口述的速记常常整篇一段）时，取命中词前后那一截，而不是永远只给开头。
fn clip_around_hit(text: &str, terms: &[String], limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_owned();
    }
    let hit = terms
        .iter()
        .filter_map(|term| text.find(term.as_str()))
        .next()
        .map_or(0, |at| text[..at].chars().count());
    let start = hit.saturating_sub(limit / 3).min(total - limit);
    let cut: String = text.chars().skip(start).take(limit).collect();
    if start == 0 {
        format!("{cut}…")
    } else {
        format!("…{cut}…")
    }
}

/// 词权重：长词更具体故更值钱（一个廉价但有效的 IDF 代理——库内词频统计要多扫一遍库，
/// 而检索是交互路径上的操作，这点准确度不值那次扫描）。
fn term_weight(term: &str) -> f64 {
    let len = term.chars().count() as f64;
    1.0 + (len - 1.0) * 0.5
}

fn strip_cr(line: &str) -> &str {
    line.strip_suffix('\r').unwrap_or(line)
}

/// 给模型读的文本：跳过脚手架行、声明块的边界注释与前导空行，剥掉时间码。
///
/// 摘录**是给人读的**，锚点**是给跳转用的**——两者刻意解耦（见 [`capture_anchor`]）：
/// 摘录可以从上文的标题开始（读起来有语境），锚点却必须钉在命中那一行。
fn readable(lines: &[&str]) -> String {
    let mut out = String::new();
    for line in lines {
        let trimmed = line.trim();
        if luna_sync_core::scaffold::is_scaffold_line(line)
            || trimmed.starts_with("<!-- luna:claim:")
            || trimmed == "<!-- /luna:claim -->"
        {
            continue;
        }
        let cleaned = strip_timecodes(line);
        if cleaned.trim().is_empty() && (out.is_empty() || out.ends_with("\n\n")) {
            continue;
        }
        out.push_str(cleaned.trim_end());
        out.push('\n');
    }
    out.trim().to_owned()
}

/// 剥掉行内时间码标记（与索引侧 `clean_for_fts` 同源判定，两处一个口径）。
fn strip_timecodes(line: &str) -> String {
    let spans = timecode_spans(line);
    if spans.is_empty() {
        return line.to_string();
    }
    let mut out = String::with_capacity(line.len());
    let mut cursor = 0usize;
    for (start, end) in spans {
        out.push_str(&line[cursor..start]);
        cursor = end;
    }
    out.push_str(&line[cursor..]);
    out
}

impl Anchor {
    /// 这篇的正文是否还是取锚点那时的样子。
    #[must_use]
    pub fn is_current(&self, content: &str) -> bool {
        self.source_hash == body_hash(body_of(content))
    }
}

fn body_hash(body: &str) -> String {
    luna_sync_core::hashing::ContentHash::of(body.as_bytes()).to_string()
}

/// 按行号（1-based，相对整篇文件）取锚点；行号越界时钳回正文范围。
pub(crate) fn anchor_at_line(content: &str, line: u32) -> Anchor {
    let body = body_of(content);
    let base_line = crate::frontmatter::body_base_line(content);
    let lines: Vec<&str> = body.split('\n').map(strip_cr).collect();
    let focus = (line as usize)
        .saturating_sub(base_line + 1)
        .min(lines.len() - 1);
    capture_anchor(&lines, focus, base_line, body)
}

/// 捕获复合锚：标题路径 + 引文 ± 前后文 + 行提示。
///
/// **引文取的是命中行，不是摘录首行**。初版取摘录首行，于是命中点上方恰好是标题时，
/// 引文会变成 `# 标题` 这种三五个字符的短串——短到过不了 [`MIN_QUOTE_CHARS`] 的模糊匹配
/// 门槛，锚点当场退化成「只知道在哪一节」。锚点要钉在**最有内容的那一行**才立得住。
///
/// 命中行就是小节标题时（语义命中落在分片开头），往下取这一节的第一行正文。
fn capture_anchor(lines: &[&str], hit: usize, base_line: usize, body: &str) -> Anchor {
    let heading = |line: &str| parse_heading(line).is_some();
    let focus = (hit..lines.len())
        .find(|i| !lines[*i].trim().is_empty() && (*i != hit || !heading(lines[*i])))
        .filter(|i| !heading(lines[*i]))
        .unwrap_or(hit);
    let quote = strip_timecodes(lines.get(focus).copied().unwrap_or_default())
        .trim()
        .to_string();
    let prefix = lines[..focus]
        .iter()
        .rev()
        .find(|l| !l.trim().is_empty() && !luna_sync_core::scaffold::is_scaffold_line(l))
        .map(|l| tail_chars(strip_timecodes(l).trim(), ANCHOR_CONTEXT_CHARS))
        .unwrap_or_default();
    let suffix = lines
        .get(focus + 1..)
        .unwrap_or_default()
        .iter()
        .find(|l| !l.trim().is_empty() && !luna_sync_core::scaffold::is_scaffold_line(l))
        .map(|l| truncate_chars(strip_timecodes(l).trim(), ANCHOR_CONTEXT_CHARS))
        .unwrap_or_default();
    Anchor {
        heading_path: heading_path_at(lines, focus),
        quote,
        prefix,
        suffix,
        line_hint: (base_line + focus + 1) as u32,
        source_hash: body_hash(body),
    }
}

/// 该行所处的标题路径（按 `#` 级别维护栈）。
fn heading_path_at(lines: &[&str], target: usize) -> Vec<String> {
    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in lines.iter().take(target + 1) {
        let Some((level, title)) = parse_heading(line) else {
            continue;
        };
        while stack.last().is_some_and(|(l, _)| *l >= level) {
            stack.pop();
        }
        stack.push((level, title));
    }
    stack.into_iter().map(|(_, title)| title).collect()
}

fn parse_heading(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?.trim();
    (!rest.is_empty()).then(|| (hashes, rest.to_string()))
}

/// 按锚点在**此刻的文件内容**里定位（ADR-026 ⑥：标题路径 → 引文模糊匹配 → 行提示）。
///
/// 解析顺序是刻意的：引文最能代表「用户当初读到的那句话」，标题次之，行号最不可靠。
/// 但引文若太短则跳过模糊匹配（短串在长文里会撞出假命中，跳错比说不知道更糟）。
#[must_use]
pub fn resolve_anchor(content: &str, anchor: &Anchor) -> AnchorHit {
    let body = body_of(content);
    let base_line = crate::frontmatter::body_base_line(content);
    if anchor.source_hash == body_hash(body) {
        return AnchorHit::Exact(anchor.line_hint); // 整篇没动过，再短的引文也还在原处
    }
    let lines: Vec<&str> = body.split('\n').map(strip_cr).collect();

    let quote = anchor.quote.trim();
    if quote.chars().count() >= MIN_QUOTE_CHARS {
        let mut candidates: Vec<usize> = Vec::new();
        for (idx, line) in lines.iter().enumerate() {
            if strip_timecodes(line).contains(quote) {
                candidates.push(idx);
            }
        }
        if !candidates.is_empty() {
            // 多处命中时用前后文消歧，再退行提示就近。
            let best = candidates
                .iter()
                .copied()
                .max_by_key(|idx| context_match_score(&lines, *idx, anchor))
                .unwrap_or(candidates[0]);
            let line = (base_line + best + 1) as u32;
            return if line == anchor.line_hint {
                AnchorHit::Exact(line)
            } else {
                AnchorHit::Moved(line)
            };
        }
    }

    // 引文没了 → 退标题路径（末级标题仍在即可定位到那一节）。
    if let Some(title) = anchor.heading_path.last() {
        for (idx, line) in lines.iter().enumerate() {
            if parse_heading(line).is_some_and(|(_, t)| &t == title) {
                return AnchorHit::Heading((base_line + idx + 1) as u32);
            }
        }
    }
    AnchorHit::Lost
}

/// 前后文吻合度（0..=2）：用于同一引文多处出现时选出最像原处的那一个。
fn context_match_score(lines: &[&str], idx: usize, anchor: &Anchor) -> u8 {
    let mut score = 0;
    if !anchor.prefix.is_empty()
        && idx > 0
        && lines[..idx]
            .iter()
            .rev()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.contains(anchor.prefix.trim()))
    {
        score += 1;
    }
    if !anchor.suffix.is_empty()
        && lines
            .get(idx + 1..)
            .unwrap_or_default()
            .iter()
            .find(|l| !l.trim().is_empty())
            .is_some_and(|l| l.contains(anchor.suffix.trim()))
    {
        score += 1;
    }
    score
}

/// 按预算装箱。`notes` 已按相关度排好，每篇一组、组内最相关的在前：先让每篇各进一段，再依次补
/// 第二、第三段——「出处覆盖几篇」先于「某一篇给几段」。放不下的跳过，后面更短的仍有机会；
/// 一段都放不下时也要给第一段（给不出上下文的「检索成功」是自欺）。
/// 产出按笔记归拢、篇内按原文先后排，读起来是连着的。
#[must_use]
pub fn pack_passages(notes: Vec<Vec<Passage>>, char_budget: usize) -> Vec<Passage> {
    let mut kept: Vec<Vec<Passage>> = vec![Vec::new(); notes.len()];
    let mut used = 0usize;
    let rounds = notes.iter().map(Vec::len).max().unwrap_or(0);
    for round in 0..rounds {
        for (note, group) in notes.iter().zip(&mut kept) {
            let Some(passage) = note.get(round) else {
                continue;
            };
            let heading = passage.page.map_or(0, |_| PAGE_HEADING_CHARS);
            let cost = passage.text.chars().count() + heading;
            if used > 0 && used + cost > char_budget {
                continue;
            }
            used += cost;
            group.push(passage.clone());
        }
    }
    for group in &mut kept {
        group.sort_by_key(|p| p.anchor.line_hint);
    }
    kept.into_iter().flatten().collect()
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn tail_chars(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    text.chars().skip(count - max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn score_note_with(
        path: &str,
        title: &str,
        note_type: NoteType,
        stage: NoteStage,
        content: &str,
        terms: &[String],
        stats: &TermStats,
    ) -> Option<Passage> {
        let score = note_score(title, stage, content, terms, stats)?;
        let seed = Passage::ranked(path, title, note_type, stage, score);
        note_passages(&seed, content, terms, stats, &[], MAX_PASSAGE_CHARS)
            .into_iter()
            .next()
    }

    fn score_note(
        path: &str,
        title: &str,
        note_type: NoteType,
        stage: NoteStage,
        content: &str,
        terms: &[String],
    ) -> Option<Passage> {
        let stats = TermStats::neutral(terms.len());
        score_note_with(path, title, note_type, stage, content, terms, &stats)
    }

    /// `@` 范围判定的边界（PRD-16-009）：文件夹**认目录不认前缀**，标签认子标签。
    #[test]
    fn scope_matches_folders_by_path_segment_not_by_prefix() {
        let tags = vec!["项目/luna".to_string()];
        // 空范围 = 全库（既有行为不变）。
        assert!(in_scope("任意/甲.md", &[], &[]));

        let folder = [RetrieveScope::Folder("工作".into())];
        assert!(in_scope("工作/甲.md", &tags, &folder));
        assert!(in_scope("工作/子/乙.md", &tags, &folder), "含子孙");
        // `工作坊/` 不是 `工作/` 的子目录——裸前缀比较会把它错收进来，
        // 而用户 `@工作` 时脑子里指的是那个文件夹，不是所有以这两个字开头的文件夹。
        assert!(!in_scope("工作坊/丙.md", &tags, &folder));
        assert!(
            !in_scope("工作.md", &tags, &folder),
            "同名文件不是那个文件夹"
        );

        let tag = [RetrieveScope::Tag("项目".into())];
        assert!(in_scope("任意/甲.md", &tags, &tag), "父标签覆盖子标签");
        assert!(in_scope("任意/甲.md", &["项目".to_string()], &tag));
        assert!(
            !in_scope("任意/甲.md", &["项目管理".to_string()], &tag),
            "不是子标签"
        );
        assert!(!in_scope("任意/甲.md", &[], &tag));

        // 标签长度落在别的标签的半个汉字上：不命中，也不能崩。
        let ascii = [RetrieveScope::Tag("ai".into())];
        assert!(!in_scope("任意/甲.md", &["项目".to_string()], &ascii));
        assert!(in_scope("任意/甲.md", &["AI/模型".to_string()], &ascii));

        let note = [RetrieveScope::Note("工作/甲.md".into())];
        assert!(in_scope("工作/甲.md", &[], &note));
        assert!(!in_scope("工作/乙.md", &[], &note));
    }

    #[test]
    fn splits_cjk_and_latin_and_drops_stop_chars() {
        let terms = question_terms("上周关于项目X的进展和风险是什么？");
        for expected in ["上周", "项目", "进展", "风险"] {
            assert!(
                terms.score.iter().any(|t| t == expected),
                "实词 {expected} 必须在场：{:?}",
                terms.score
            );
        }
        // 「上周」是这条测试的要害：`上` 在功能字表里，若拿功能字去**切断**长句，
        // 它会被切成孤字丢掉。功能字只许用于过滤全功能字窗，不许切词。
        assert!(
            terms.score.iter().any(|t| t == "目X"),
            "中英混排标识符不切开：{:?}",
            terms.score
        );
        // 全功能字的窗（`是什`/`什么`）是噪声，丢掉只减噪不减召回。
        assert!(
            !terms.score.iter().any(|t| t == "什么"),
            "{:?}",
            terms.score
        );
        // 短于 3 字符的探测词走 LIKE 全表扫描，故至多 MAX_BIGRAM_PROBES 个。
        assert!(
            terms.probe.iter().filter(|t| t.chars().count() < 3).count() <= MAX_BIGRAM_PROBES,
            "{:?}",
            terms.probe
        );
    }

    /// 评审 2026-12-08 复现：两字实词只靠三字窗探测时零召回。
    #[test]
    fn follow_up_keeps_the_current_turn_first_and_borrows_the_previous_subject() {
        let current = question_terms("那它什么时候上线");
        let earlier = ["北极星项目的预算是多少".to_owned()];
        let merged = question_terms(&retrieval_query("那它什么时候上线", &earlier));
        assert!(merged.probe.len() <= MAX_PROBE_TERMS);
        assert_eq!(merged.probe[0], current.probe[0], "本轮的词排在前面");
        assert!(
            merged.probe.iter().any(|t| t.contains("北极")),
            "「它」指的东西来自上一问：{:?}",
            merged.probe
        );
        assert!(merged.score.iter().any(|t| t.contains("北极")));
        // 单问不受影响。
        assert_eq!(retrieval_query("那它什么时候上线", &[]), "那它什么时候上线");
    }

    #[test]
    fn two_char_words_become_probes() {
        let terms = question_terms("预算是多少");
        assert!(terms.probe.iter().any(|t| t == "预算"), "{:?}", terms.probe);
        // 单独一个两字词也能探测（此前探测词为空）。
        let terms = question_terms("合同");
        assert_eq!(terms.probe, vec!["合同".to_string()]);
    }

    /// 「年会」含功能字、「P2」不到三个字符：没有语义检索时，靠它们才找得到那一篇。
    #[test]
    fn short_words_are_probed_even_with_a_function_char_or_in_latin() {
        for (question, word) in [
            ("年会在哪儿办？", "年会"),
            ("上线要谁批准？", "上线"),
            ("P2 故障要在多久之内响应？", "p2"),
        ] {
            let probe = question_terms(question).probe;
            assert!(probe.iter().any(|t| t == word), "{question} {probe:?}");
            assert!(probe.iter().filter(|t| t.chars().count() < 3).count() <= MAX_BIGRAM_PROBES);
        }
        // 句子中间跨词的窗（「么时」）不占名额。
        let probe = question_terms("那它什么时候上线").probe;
        assert!(!probe.iter().any(|t| t == "么时"), "{probe:?}");
    }

    /// 评审 2026-12-08 复现：长句截断按码点排序，留下跨词窗、丢掉实词窗。
    #[test]
    fn long_questions_keep_windows_inside_words() {
        let terms = question_terms("我上周和张三讨论的那个项目预算最后定了多少");
        assert!(terms.probe.len() <= MAX_PROBE_TERMS);
        assert!(
            terms.probe.iter().any(|t| t == "项目预" || t == "目预算"),
            "{:?}",
            terms.probe
        );
        // 含功能字的跨词窗排在不含的之后。
        let pos = |w: &str| terms.probe.iter().position(|t| t == w);
        if let (Some(clean), Some(dirty)) = (pos("项目预"), pos("上周和")) {
            assert!(clean < dirty, "{:?}", terms.probe);
        }
    }

    #[test]
    fn drops_latin_stop_words_and_lowercases() {
        let terms = question_terms("What is the Redis max_memory setting?");
        assert!(terms.score.iter().any(|t| t == "redis"));
        assert!(terms.score.iter().any(|t| t == "max_memory"));
        assert!(!terms.score.iter().any(|t| t == "the" || t == "is"));
    }

    #[test]
    fn empty_question_yields_no_terms() {
        assert!(question_terms("   ？！，。  ").is_empty());
        assert!(question_terms("").is_empty());
    }

    #[test]
    fn caps_term_counts_keeping_the_most_specific() {
        let long = "人工智能与机器学习的模型训练推理部署监控评估优化流程".repeat(4);
        let terms = question_terms(&long);
        assert!(terms.probe.len() <= MAX_PROBE_TERMS);
        assert!(terms.score.len() <= MAX_SCORE_TERMS);
        // 截断时先丢最泛的：留下的首项不短于末项。
        let first = terms.score.first().unwrap().chars().count();
        let last = terms.score.last().unwrap().chars().count();
        assert!(first >= last);
    }

    #[test]
    fn bm25_prefers_the_specific_short_note_over_long_notes_full_of_common_words() {
        // 万篇合成库复现：长周报满篇「项目」「预算」，短笔记只一句但含罕见词。
        let terms = vec!["项目".to_string(), "预算".to_string(), "目预".to_string()];
        let long = format!(
            "---\nluna:\n  schema: 1\n---\n{}",
            "项目周会，预算排期，项目评审，预算复盘。\n".repeat(12)
        );
        let short = "---\nluna:\n  schema: 1\n---\n项目预算最终定为 120 万元。\n";
        let stats = TermStats::from_notes(&terms, &[long.as_str(), short]);
        let score = |content: &str| {
            score_note_with(
                "x.md",
                "笔记",
                NoteType::Note,
                NoteStage::Knowledge,
                content,
                &terms,
                &stats,
            )
            .unwrap()
            .score
        };
        assert!(score(short) > score(&long));
        // 反向：不带集合统计（旧的逐行累加口径近似）时长篇占优——这正是要修的。
        let plain = |content: &str| {
            score_note(
                "x.md",
                "笔记",
                NoteType::Note,
                NoteStage::Knowledge,
                content,
                &terms,
            )
            .unwrap()
            .score
        };
        assert!(plain(&long) > plain(short));
    }

    #[test]
    fn scores_title_hits_higher_than_body_hits() {
        let terms = vec!["项目".to_string()];
        let body_only = score_note(
            "a.md",
            "无关标题",
            NoteType::Note,
            NoteStage::Knowledge,
            "---\nluna:\n  schema: 1\n---\n项目进展良好\n",
            &terms,
        )
        .unwrap();
        let with_title = score_note(
            "b.md",
            "项目周报",
            NoteType::Note,
            NoteStage::Knowledge,
            "---\nluna:\n  schema: 1\n---\n项目进展良好\n",
            &terms,
        )
        .unwrap();
        assert!(with_title.score > body_only.score);
    }

    #[test]
    fn source_material_is_down_ranked_not_excluded() {
        let terms = vec!["项目".to_string()];
        let content = "---\nluna:\n  schema: 1\n---\n项目进展良好\n";
        let note = score_note(
            "a.md",
            "标题",
            NoteType::Note,
            NoteStage::Knowledge,
            content,
            &terms,
        )
        .unwrap();
        let transcript = score_note(
            "b.md",
            "标题",
            NoteType::Transcript,
            NoteStage::SourceMaterial,
            content,
            &terms,
        )
        .unwrap();
        assert!(transcript.score < note.score, "资料降权");
        assert!(transcript.score > 0.0, "但绝不排除——转写可查是核心价值");
    }

    /// 记录态同为「降权不排除」（PRD-16-041），且惩罚**轻于**资料
    /// （ADR-086 ③：记录态介于资料与知识之间）。反向验证：把 `DRAFT_WEIGHT` 改回 1.0，
    /// 第一条断言即红；改成排除（返回 `None`），第三条即红。
    #[test]
    fn drafts_are_down_ranked_less_than_material_and_never_excluded() {
        let terms = vec!["项目".to_string()];
        let content = "---\nluna:\n  schema: 1\n---\n项目进展良好\n";
        let knowledge = score_note(
            "a.md",
            "标题",
            NoteType::Note,
            NoteStage::Knowledge,
            content,
            &terms,
        )
        .unwrap();
        let draft = score_note(
            "b.md",
            "标题",
            NoteType::Note,
            NoteStage::Draft,
            content,
            &terms,
        )
        .unwrap();
        let material = score_note(
            "c.md",
            "标题",
            NoteType::Transcript,
            NoteStage::SourceMaterial,
            content,
            &terms,
        )
        .unwrap();
        assert!(draft.score < knowledge.score, "记录态让位于知识态");
        assert!(draft.score > material.score, "但比资料轻");
        assert!(draft.score > 0.0, "降权不排除——记录是用户之言");
        assert!(draft.draft, "命中须随身带上「来自记录」这个事实");
        assert!(!knowledge.draft && !material.draft);
    }

    #[test]
    fn skips_scaffold_lines_and_strips_timecodes_in_passages() {
        let terms = vec!["部署".to_string()];
        let content = "---\nluna:\n  schema: 1\n---\n## Assistant\n[00:01:02] 部署流程如下\n";
        let passage = score_note(
            "a.md",
            "标题",
            NoteType::Note,
            NoteStage::Knowledge,
            content,
            &terms,
        )
        .unwrap();
        assert!(!passage.text.contains("## Assistant"), "{}", passage.text);
        assert!(!passage.text.contains("00:01:02"), "{}", passage.text);
        assert!(passage.text.contains("部署流程如下"));
    }

    #[test]
    fn no_hit_yields_none() {
        let terms = vec!["完全不存在的词".to_string()];
        assert!(score_note(
            "a.md",
            "标题",
            NoteType::Note,
            NoteStage::Knowledge,
            "---\nluna:\n  schema: 1\n---\n正文\n",
            &terms
        )
        .is_none());
    }

    #[test]
    fn line_hint_counts_frontmatter_lines() {
        let terms = vec!["目标".to_string()];
        let content = "---\nluna:\n  schema: 1\n---\n\n第一段\n目标在这里\n";
        let passage = score_note(
            "a.md",
            "t",
            NoteType::Note,
            NoteStage::Knowledge,
            content,
            &terms,
        )
        .unwrap();
        // frontmatter 占 1–4 行、空行第 5、「第一段」第 6，命中行「目标在这里」是第 7。
        assert_eq!(passage.anchor.line_hint, 7, "{:?}", passage.anchor);
        // 摘录仍带上文语境（读得懂），锚却钉在命中行（跳得准）——两者刻意解耦。
        assert!(passage.text.contains("第一段"), "{}", passage.text);
    }

    #[test]
    fn anchor_captures_heading_path() {
        let terms = vec!["细节".to_string()];
        let content = "---\nluna:\n  schema: 1\n---\n# 项目 X\n## 本周进展\n### 交付物\n细节在此\n## 风险\n其它\n";
        let passage = score_note(
            "a.md",
            "t",
            NoteType::Note,
            NoteStage::Knowledge,
            content,
            &terms,
        )
        .unwrap();
        assert_eq!(
            passage.anchor.heading_path,
            vec!["项目 X", "本周进展", "交付物"],
            "标题路径按级别维护栈"
        );
        // 引文钉在命中行本身（而非摘录首行，那里可能是标题）。
        assert_eq!(passage.anchor.quote, "细节在此");
    }

    #[test]
    fn resolve_anchor_survives_line_drift() {
        let terms = vec!["关键结论在这里".to_string()];
        let original = "---\nluna:\n  schema: 1\n---\n# 标题\n关键结论在这里的正文\n";
        let passage = score_note(
            "a.md",
            "t",
            NoteType::Note,
            NoteStage::Knowledge,
            original,
            &terms,
        )
        .unwrap();

        // 用户在上方插入了三行 → 行号漂移，但引文还在。
        assert_eq!(passage.anchor.line_hint, 6, "锚钉在命中行而非摘录首行");
        let edited =
            "---\nluna:\n  schema: 1\n---\n# 标题\n新增一\n新增二\n新增三\n关键结论在这里的正文\n";
        let hit = resolve_anchor(edited, &passage.anchor);
        assert!(matches!(hit, AnchorHit::Moved(_)), "{hit:?}");
        assert!(hit.is_exact(), "找到了引文就是准确跳转");
        assert_eq!(hit.line(), Some(9));
    }

    #[test]
    fn resolve_anchor_degrades_to_heading_then_lost() {
        let terms = vec!["关键结论在这里".to_string()];
        let original = "---\nluna:\n  schema: 1\n---\n## 本周进展\n关键结论在这里的正文\n";
        let passage = score_note(
            "a.md",
            "t",
            NoteType::Note,
            NoteStage::Knowledge,
            original,
            &terms,
        )
        .unwrap();

        // 引文被删，标题还在 → 退到标题，且**必须**标记为不精确。
        let heading_only = "---\nluna:\n  schema: 1\n---\n## 本周进展\n完全换了内容\n";
        let hit = resolve_anchor(heading_only, &passage.anchor);
        assert_eq!(hit, AnchorHit::Heading(5));
        assert!(!hit.is_exact(), "退化命中必须如实告知原文已改动");

        // 标题也没了 → Lost，绝不猜一个行号。
        let gone = "---\nluna:\n  schema: 1\n---\n毫不相干\n";
        assert_eq!(resolve_anchor(gone, &passage.anchor), AnchorHit::Lost);
        assert_eq!(resolve_anchor(gone, &passage.anchor).line(), None);
    }

    #[test]
    fn resolve_anchor_disambiguates_by_context() {
        let anchor = Anchor {
            heading_path: vec![],
            quote: "重复出现的一句话".to_string(),
            prefix: "第二处之前".to_string(),
            suffix: String::new(),
            line_hint: 99,
            source_hash: String::new(),
        };
        let content = "---\nluna:\n  schema: 1\n---\n第一处之前\n重复出现的一句话\n第二处之前\n重复出现的一句话\n";
        // 前后文指向第二处，故不能被行提示或先到先得带偏。
        assert_eq!(resolve_anchor(content, &anchor).line(), Some(8));
    }

    #[test]
    fn short_quote_never_fuzzy_matches() {
        // 短引文在长文里必然撞车，宁可退化也不跳错（跳错比说不知道更糟）。
        let anchor = Anchor {
            heading_path: vec![],
            quote: "的".to_string(),
            prefix: String::new(),
            suffix: String::new(),
            line_hint: 5,
            source_hash: String::new(),
        };
        let content = "---\nluna:\n  schema: 1\n---\n他的书\n";
        assert_eq!(resolve_anchor(content, &anchor), AnchorHit::Lost);
    }

    #[test]
    fn chat_notes_are_excluded_unless_explicitly_included() {
        let default = RetrieveOptions::default();
        let with_chat = RetrieveOptions {
            include_chat: true,
            ..RetrieveOptions::default()
        };
        // 反投毒（ADR-026 ②b）：对话笔记默认不作事实源。
        assert!(!allows_grounding(
            NoteType::Chat,
            NoteStage::SourceMaterial,
            &default
        ));
        // 但排除可翻转——硬排除会把「默认不信」实现成「永远搜不到」。
        assert!(allows_grounding(
            NoteType::Chat,
            NoteStage::SourceMaterial,
            &with_chat
        ));
        // 资料层必须在：它们才是原文。
        for (t, stage) in [
            (NoteType::Note, NoteStage::Knowledge),
            (NoteType::QuickNote, NoteStage::Draft),
            (NoteType::Recording, NoteStage::SourceMaterial),
            (NoteType::Transcript, NoteStage::SourceMaterial),
        ] {
            assert!(allows_grounding(t, stage, &default), "{t:?} 必须参与检索");
        }
    }

    /// 记录态**默认参与**（PRD-16-041：它们是用户之言，不是自证闭环），只有透明行上
    /// 那次显式「排除记录并重答」才整组退场——一次查询有效、不改设置。
    #[test]
    fn drafts_participate_unless_the_user_excludes_the_whole_group() {
        let default = RetrieveOptions::default();
        assert!(allows_grounding(NoteType::Note, NoteStage::Draft, &default));
        let excluded = RetrieveOptions {
            exclude_drafts: true,
            ..RetrieveOptions::default()
        };
        assert!(!allows_grounding(
            NoteType::Note,
            NoteStage::Draft,
            &excluded
        ));
        // 翻转只针对记录态：知识与资料不受影响。
        assert!(allows_grounding(
            NoteType::Note,
            NoteStage::Knowledge,
            &excluded
        ));
        assert!(allows_grounding(
            NoteType::Transcript,
            NoteStage::SourceMaterial,
            &excluded
        ));
    }

    fn passage_with(path: &str, chars: usize) -> Passage {
        Passage {
            text: "内".repeat(chars),
            ..Passage::ranked(path, path, NoteType::Note, NoteStage::Knowledge, 1.0)
        }
    }

    /// 幻灯片导出的 PDF 一页只有几个字：段头也占地方，不能切成上百段把材料撑到几倍大。
    #[test]
    fn many_tiny_pages_stay_within_the_budget() {
        let pages: Vec<Passage> = (1..=200)
            .map(|page| Passage {
                page: Some(page),
                ..passage_with("a.md", 10)
            })
            .collect();
        let kept = pack_passages(vec![pages], 1_000);
        assert_eq!(kept.len(), 1_000 / (10 + PAGE_HEADING_CHARS));
    }

    #[test]
    fn packing_covers_more_notes_before_adding_second_passages() {
        let notes = vec![
            vec![passage_with("a.md", 40), passage_with("a.md", 40)],
            vec![passage_with("b.md", 40)],
        ];
        let paths = |budget| -> Vec<String> {
            pack_passages(notes.clone(), budget)
                .into_iter()
                .map(|p| p.path)
                .collect()
        };
        assert_eq!(paths(80), ["a.md", "b.md"], "先铺开篇数，再补第二段");
        assert_eq!(paths(120), ["a.md", "a.md", "b.md"], "同一篇的段归在一起");
        // 单段就超预算时也要给一段——给不出上下文的"检索成功"是自欺。
        assert_eq!(paths(5), ["a.md"]);
    }

    fn passages(content: &str, terms: &[&str], semantic: &[u32], limit: usize) -> Vec<Passage> {
        let terms: Vec<String> = terms.iter().map(|t| (*t).to_owned()).collect();
        let seed = Passage::ranked(
            "a.md",
            "立项说明",
            NoteType::Note,
            NoteStage::Knowledge,
            1.0,
        );
        note_passages(
            &seed,
            content,
            &terms,
            &TermStats::neutral(terms.len()),
            semantic,
            limit,
        )
    }

    #[test]
    fn a_short_note_is_given_whole_and_a_long_one_by_section() {
        let content = "# 立项说明\n\n## 预算\n\n总预算 48 万，分三块：\n\n- 开发 30 万\n- 设计 8 万\n- 推广 10 万\n\n## 分工\n\n- 开发：陆沉\n";
        let whole = passages(content, &["预算"], &[], 1_200);
        assert_eq!(whole.len(), 1);
        assert!(whole[0].text.contains("推广 10 万") && whole[0].text.contains("陆沉"));
        assert!(whole[0].section.is_empty(), "给的是整篇，不挂小节名");

        // 放不下整篇：给命中的那一整节，不再只给命中行上下两行。
        let long = format!("{content}\n## 背景\n\n{}\n", "说明。".repeat(200));
        let cut = passages(&long, &["预算"], &[], 300);
        assert_eq!(cut.len(), 1);
        assert!(cut[0].text.contains("推广 10 万"), "{}", cut[0].text);
        assert!(!cut[0].text.contains("陆沉"));
    }

    #[test]
    fn one_note_can_answer_from_several_places() {
        let filler = "闲聊几句。\n".repeat(80);
        let content = format!("我是卢晴，由我对接。\n{filler}三月底前交付。\n{filler}");
        let found = passages(&content, &["对接", "交付"], &[], 300);
        let text: String = found.iter().map(|p| p.text.as_str()).collect();
        assert!(text.contains("卢晴") && text.contains("三月底前交付"));
        assert!(found.len() <= MAX_PASSAGES_PER_NOTE);
        // 语义命中的那一处一个词都没对上，也照样给。
        let found = passages(&content, &["对接"], &[82], 300);
        assert!(found.iter().any(|p| p.text.contains("三月底前交付")));
    }

    #[test]
    fn a_single_long_line_is_cut_around_the_hit() {
        let content = format!("{}押金两个月{}", "前面。".repeat(300), "后面。".repeat(300));
        let found = passages(&content, &["押金"], &[], 300);
        assert!(found[0].text.contains("押金两个月"));
        assert!(found[0].text.chars().count() <= 302);
    }

    #[test]
    fn a_named_note_is_given_whole_or_as_outline_plus_spread() {
        let seed = Passage::ranked("a.md", "a", NoteType::Note, NoteStage::Knowledge, 1.0);
        let section =
            |n: usize| format!("## 第 {n} 节\n\n第 {n} 节的内容。{}\n\n", "字".repeat(700));
        let content: String = (1..=8).map(section).collect();
        let stats = TermStats::neutral(0);
        let whole = named_note_passages(&seed, &content, &[], &stats, &[], 8_000);
        assert_eq!(whole.len(), 1);
        assert!(whole[0].text.contains("第 8 节的内容"));

        let spread = named_note_passages(&seed, &content, &[], &stats, &[], 3_000);
        assert!(spread[0].text.contains("第 1 节") && spread[0].text.contains("第 8 节"));
        let text: String = spread[1..].iter().map(|p| p.text.as_str()).collect();
        assert!(
            text.contains("第 1 节的内容") && text.contains("第 8 节的内容"),
            "{:?}",
            spread
                .iter()
                .map(|p| p.text.chars().take(24).collect::<String>())
                .collect::<Vec<_>>()
        );
        let total: usize = spread.iter().map(|p| p.text.chars().count()).sum();
        assert!(total <= 3_100, "{total}");
    }

    /// 导入的 PDF：每页一行页标。`format` 换成别的就是一篇写了同样链接的普通笔记。
    fn paged_note(format: &str, pages: &[&str]) -> String {
        let body: String = (1..)
            .zip(pages)
            .map(|(n, text)| format!("[第 {n} 页](assets/a%20b.pdf#page={n})\n\n{text}\n\n"))
            .collect();
        format!("---\nluna:\n  type: document\n  original:\n    path: assets/a b.pdf\n    sha256: x\n    format: {format}\n---\n# 年度报告\n\n{body}")
    }

    /// 每段的页码、锚点与正文说的是同一页，页标行不进正文。
    fn assert_pages_agree(content: &str, found: &[Passage]) {
        for passage in found {
            let line = passage.anchor.line_hint;
            assert_eq!(
                passage.page,
                crate::quote::page_at_line(content, line),
                "{passage:#?}"
            );
            assert_eq!(
                resolve_anchor(content, &passage.anchor),
                AnchorHit::Exact(line)
            );
            assert!(!passage.text.contains("#page="), "{}", passage.text);
        }
    }

    #[test]
    fn a_pdf_excerpt_belongs_to_one_page() {
        let pages = [
            "营收三百万。",
            "",
            "成本两百万，\n其中房租占一半。",
            "明年开两家店。",
        ];
        let content = paged_note("pdf", &pages);
        let found = passages(&content, &["房租"], &[], 2_000);
        // 问到的那一页在前；只有标题的开头、没有字的页都不单独成段。
        assert_eq!(
            found.iter().map(|p| p.page).collect::<Vec<_>>(),
            [Some(3), Some(1), Some(4)]
        );
        assert_eq!(found[0].text, pages[2]);
        assert_eq!(found[0].anchor.quote, "其中房租占一半。");
        assert_eq!(found[1].text, pages[0]);
        assert_eq!(found[2].text, pages[3]);
        assert_pages_agree(&content, &found);

        // 语义命中的分片从页标那一行开始：算那一页的。
        let marker = content.lines().position(|l| l.contains("#page=4")).unwrap();
        let line = u32::try_from(marker + 1).unwrap();
        let found = passages(&content, &[], &[line], 2_000);
        assert_eq!(found[0].page, Some(4));
        assert_eq!(found[0].anchor.quote, pages[3]);

        // 别的格式、手写的同样链接都不算页标：整篇一段，一个字不动。
        let plain = passages(&paged_note("docx", &pages), &["房租"], &[], 2_000);
        assert_eq!(plain.len(), 1);
        assert_eq!(plain[0].page, None);
        assert!(plain[0].text.contains("[第 3 页](assets/a%20b.pdf#page=3)"));
        // 页标被删光的 PDF 照旧整篇一段。
        let unmarked = content.replace("[第", "第");
        let found = passages(&unmarked, &["房租"], &[], 2_000);
        assert_eq!((found.len(), found[0].page), (1, None));
    }

    /// 长 PDF：从一页中间取的一截知道自己在第几页，跨页的那一截分成两段；点名整篇时铺开的每一段也是。
    #[test]
    fn long_pdf_excerpts_know_their_page() {
        let page = |n: usize| {
            let line = |k: usize| format!("第 {n} 页第 {k} 行，{}\n", "字".repeat(60));
            (1..=12).map(line).collect::<String>()
        };
        let mut pages: Vec<String> = (1..=9).map(page).collect();
        pages[6] = pages[6].replace("第 6 行", "押金两个月");
        let refs: Vec<&str> = pages.iter().map(|text| text.trim()).collect();
        let content = paged_note("pdf", &refs);
        let found = passages(&content, &["押金"], &[], 1_200);
        assert_eq!(found[0].page, Some(7));
        assert!(found[0].text.contains("押金两个月"));
        assert_pages_agree(&content, &found);

        let seed = Passage::ranked("a.md", "a", NoteType::Document, NoteStage::Knowledge, 1.0);
        let stats = TermStats::neutral(0);
        let spread = named_note_passages(&seed, &content, &[], &stats, &[], 3_000);
        assert_pages_agree(&content, &spread);
        let seen: std::collections::BTreeSet<_> = spread.iter().map(|p| p.page).collect();
        assert!(seen.len() >= 4, "{seen:?}");
        for passage in &spread {
            let n = passage.page.unwrap();
            let others = (1..=9).filter(|other| *other != n);
            for other in others {
                assert!(!passage.text.contains(&format!("第 {other} 页第")));
            }
        }
    }

    /// 语义命中落在分片开头，常常正好是小节标题。标题太短，匹配不了引文：笔记一个字没动，
    /// 点出处却说「原句已改动」。
    #[test]
    fn an_anchor_on_a_heading_line_quotes_the_text_below_it() {
        let content = "# 总记录\n\n## 滞纳金\n\n讨论后改成暂停预约七天。\n\n## 设备\n\n两把。\n";
        let anchor = anchor_at_line(content, 3);
        assert_eq!(anchor.quote, "讨论后改成暂停预约七天。");
        assert_eq!(anchor.heading_path, ["总记录", "滞纳金"]);
        assert_eq!(resolve_anchor(content, &anchor), AnchorHit::Exact(5));
        let edited = content.replace("# 总记录\n", "# 总记录\n\n新加一行。\n");
        assert_eq!(resolve_anchor(&edited, &anchor), AnchorHit::Moved(7));
        // 只有短句的小节：整篇没动过就是原句还在，动过才退回小节标题。
        let short = anchor_at_line(content, 7);
        assert_eq!(resolve_anchor(content, &short), AnchorHit::Exact(9));
        assert_eq!(resolve_anchor(&edited, &short), AnchorHit::Heading(9));
    }

    /// 问题里带着项目全名时，笔记开头那行标题命中的词最多。它说的是哪一篇，不是哪一段：
    /// 真正在问的那一节再短也要进来。
    #[test]
    fn the_note_name_in_a_question_does_not_drown_the_section_asked_about() {
        let filler = |n: usize| format!("## 第 {n} 节\n\n{}\n\n", "别的事情。".repeat(60));
        let content = format!(
            "# 灯塔借阅小程序 总记录\n\n{}## 滞纳金\n\n改成暂停预约 10 天。\n\n{}",
            (1..=4).map(filler).collect::<String>(),
            (5..=8).map(filler).collect::<String>(),
        );
        let terms = question_terms("灯塔借阅小程序的滞纳金最后怎么定的？").score;
        let others = ["灯塔的近况。", "另一个小程序。"];
        let stats = TermStats::from_notes(&terms, &[&content, others[0], others[1]]);
        let seed = Passage::ranked(
            "项目/灯塔总记录.md",
            "灯塔总记录",
            NoteType::Note,
            NoteStage::Knowledge,
            1.0,
        );
        let found = note_passages(&seed, &content, &terms, &stats, &[], 1_200);
        assert!(found[0].text.contains("改成暂停预约 10 天"), "{found:#?}");

        // 整个问题就是篇名时，照旧从标题给起。
        let terms = question_terms("灯塔借阅小程序").score;
        let stats = TermStats::neutral(terms.len());
        let found = note_passages(&seed, &content, &terms, &stats, &[], 1_200);
        assert!(found[0].text.starts_with("# 灯塔借阅小程序"));
    }

    /// 某一节塞了几十条日记，也不能把别的节挤出去；标题前的开场白照样要有。
    #[test]
    fn every_top_level_section_of_a_named_note_gets_a_share() {
        let seed = Passage::ranked("a.md", "a", NoteType::Note, NoteStage::Knowledge, 1.0);
        let section = |n: usize| format!("## 讨论\n\n第 {n} 节的结论。{}\n\n", "字".repeat(200));
        let diary: String = (1..=30)
            .map(|n| format!("### {n} 日\n\n第 {n} 天的记录。{}\n\n", "字".repeat(80)))
            .collect();
        let content = format!(
            "# 总记录\n\n开场白在这里。\n\n{}## 日志\n\n{diary}{}",
            (1..=5).map(section).collect::<String>(),
            (6..=7).map(section).collect::<String>(),
        );
        let stats = TermStats::neutral(0);
        let found = named_note_passages(&seed, &content, &[], &stats, &[], 4_000);
        let text: String = found[1..].iter().map(|p| p.text.as_str()).collect();
        assert!(text.contains("开场白在这里"), "{text}");
        for n in 1..=7 {
            assert!(
                text.contains(&format!("第 {n} 节的结论")),
                "第 {n} 节：{text}"
            );
        }
        assert!(
            text.matches("天的记录").count() > 1,
            "余下的名额仍铺进长的那一节"
        );
        assert!(text.chars().count() <= 4_100);
    }

    #[test]
    fn only_questions_without_content_words_borrow_the_previous_one() {
        for vague in ["为什么？", "它有多大？", "那是几个？", "Why is that?"] {
            assert!(!has_content_words(vague), "{vague}");
        }
        for concrete in [
            "那设计占多少？",
            "押金呢？",
            "沈砚呢？",
            "What about pricing?",
        ] {
            assert!(has_content_words(concrete), "{concrete}");
        }
        let earlier = ["咖啡角选了哪处铺面？".to_owned()];
        assert_eq!(
            retrieval_query("那设计占多少？", &earlier),
            "那设计占多少？"
        );
        assert!(retrieval_query("它有多大？", &earlier).contains("铺面"));
    }

    #[test]
    fn places_are_named_by_folder_or_title() {
        let paths = [
            "项目/青苔/立项说明.md",
            "项目/青苔/访谈/李槐.md",
            "项目/渡口官网/周会.md",
            "主题/青苔浇水.md",
            "会议/澄江文旅客户会议.md",
            "会议/茶山试验.md",
        ];
        let folder = |dir: &str| RetrieveScope::Folder(dir.into());
        let note = |path: &str| RetrieveScope::Note(path.into());
        // 「项目」下面没有直接放笔记，不算一个地方；主题页跟着同一个名字走。
        assert_eq!(
            named_places("青苔项目的推广预算是多少？", &paths),
            [folder("项目/青苔"), note("主题/青苔浇水.md")]
        );
        assert_eq!(
            named_places("澄江文旅主要谈了什么？", &paths),
            [note("会议/澄江文旅客户会议.md")]
        );
        assert!(named_places("第七天留存呢？", &paths).is_empty());
        assert!(named_places("为什么？", &paths).is_empty());
    }
}
