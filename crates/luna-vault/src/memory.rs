//! 记忆页（ADR-185，TDD-06 §3.10）：每个库一页「关于我」，解析成可注入的条目。
//!
//! 页面文件是唯一事实源；本模块只做**纯解析**（零 IO），结果由索引投影进 `memory_items`。
//! 格式坏的声明块整块跳过并记下行号——不当成空页，也不让半截条目混进注入。

use crate::frontmatter::{body_of, LunaMeta};
use crate::knowledge_evidence::{citation_source_path, marker_id, unescape_markdown_text};
use luna_sync_core::hashing::ContentHash;

const OPEN: &str = "<!-- luna:claim:";
const CLOSE: &str = "<!-- /luna:claim -->";
const FORGOTTEN: &str = "<!-- luna:forgotten ";
/// 条目行尾的「只在本机处理」标记（ADR-042 ①）：出处删了、合并后没有出处，都还认得。
const LOCAL_ONLY: &str = "<!-- luna:local -->";

/// 这一页是不是记忆页：标了 `luna.memory`，且不是主题页或知识地图（三者互斥）。
#[must_use]
pub fn is_memory_page(meta: &LunaMeta) -> bool {
    meta.memory && !meta.topic && !meta.knowledge_map
}

/// 这一页是不是实体页（ADR-185 ⑩ D6）：标了 `luna.entity`，且不是主题页、知识地图或记忆页。
#[must_use]
pub fn is_entity_page(meta: &LunaMeta) -> bool {
    meta.entity && !meta.topic && !meta.knowledge_map && !meta.memory
}

/// 记忆页的四节。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemorySection {
    Preference,
    About,
    People,
    History,
}

impl MemorySection {
    pub const ALL: [Self; 4] = [Self::Preference, Self::About, Self::People, Self::History];

    /// 派生表 `section` 列的取值。
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Preference => "preference",
            Self::About => "about",
            Self::People => "people",
            Self::History => "history",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// 每轮常驻带上的节（ADR-185 ⑥）：「偏好」「关于我」。「人与项目」只在检索命中时作出处，
    /// 「历史」不带。
    #[must_use]
    pub fn is_resident(self) -> bool {
        matches!(self, Self::Preference | Self::About)
    }

    /// 二级标题文字 → 节。只认中英两套精确标题，其余标题下的内容不是条目。
    #[must_use]
    pub fn from_heading(text: &str) -> Option<Self> {
        match text.trim() {
            "偏好" | "Preferences" => Some(Self::Preference),
            "关于我" | "About me" => Some(Self::About),
            "人与项目" | "People & projects" => Some(Self::People),
            "历史" | "History" => Some(Self::History),
            _ => None,
        }
    }
}

/// 一条记忆。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryItem {
    /// 声明块的 UUID；手写条目为 `节键 + 规范化正文` 的哈希（改字即换 id）。
    pub id: String,
    pub section: MemorySection,
    /// 条目正文（去掉出处链接、边界与注释）。
    pub text: String,
    /// 出处笔记的库内路径；手写条目为 `None`。
    pub source_path: Option<String>,
    /// 引文注释里的原话（出处核对用，ADR-185 ⑪）；没有引文注释为 `None`。
    pub source_quote: Option<String>,
    /// 最近确认时刻（毫秒）：声明块取 UUIDv7 时间戳，历史节里的取忘掉时刻；手写为 `None`
    /// （由投影方以页面修改时间补上）。
    pub confirmed_ms: Option<i64>,
    /// 条目自己带着「只在本机处理」标记。
    pub local_only: bool,
    /// 条目所在行（1 起，按整个文件计）。
    pub line: u32,
}

/// 派生表 `memory_items` 里的一行（注入与检索去重的读取面）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryRow {
    pub id: String,
    pub section: MemorySection,
    pub text: String,
    pub source_path: Option<String>,
    /// 最近确认时刻（毫秒）；手写条目为页面修改时间。
    pub confirmed_ms: i64,
    /// 条目自己带着「只在本机处理」标记。
    pub local_only: bool,
}

/// 这条 id 是不是用户在页面里手写的条目（不是经「记住」写进的声明块）：声明块的 id 是 UUID，
/// 手写条目的 id 是内容哈希（[`parse_memory_page`]）。
#[must_use]
pub fn is_handwritten_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_err()
}

/// 一页的解析结果。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryPage {
    pub items: Vec<MemoryItem>,
    /// 被整块跳过的坏声明块的起始行（1 起，按整个文件计）。
    pub malformed_lines: Vec<u32>,
}

/// 解析记忆页正文。`rel` 是这一页的库内路径（解析相对出处链接用）。
#[must_use]
pub fn parse_memory_page(rel: &str, content: &str) -> MemoryPage {
    let body = body_of(content);
    let first_line = content[..content.len() - body.len()].matches('\n').count() as u32 + 1;
    let mut page = MemoryPage::default();
    let mut seen = std::collections::HashSet::new();
    let mut section: Option<MemorySection> = None;
    // 正在读的声明块：(id, 起始行, 块内非空行)；id 为 `None` = 开头边界拼错的坏块。
    let mut open: Option<(Option<String>, u32, Vec<&str>)> = None;
    let lines: Vec<&str> = body.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_end_matches('\r');
        let line_no = first_line + i as u32;
        i += 1;
        if line.starts_with("<!-- luna:claim") {
            if let Some((_, start, _)) = open.replace((marker_id(line, OPEN), line_no, Vec::new()))
            {
                page.malformed_lines.push(start); // 嵌套或缺收尾：外层整块作废
            }
            continue;
        }
        if line.starts_with("<!-- /luna:claim") {
            let Some((id, start, inner)) = open.take() else {
                page.malformed_lines.push(line_no);
                continue;
            };
            // 块内恰好一条列表项；其后的缩进行是它的续行。
            let item = match (line == CLOSE, &id, inner.as_slice()) {
                (true, Some(id), [first, rest @ ..])
                    if !seen.contains(id)
                        && rest.iter().all(|next| next.starts_with([' ', '\t'])) =>
                {
                    list_item(first)
                }
                _ => None,
            };
            let (Some(id), Some(raw)) = (id, item) else {
                // 拼错的边界、重复 id、块内不是恰好一条列表项：整块跳过，块内文字也不能
                // 退化成手写条目。
                page.malformed_lines.push(start);
                continue;
            };
            seen.insert(id.clone());
            let Some(section) = section else { continue };
            let (text, source_path) = claimed_text(rel, raw);
            let source_quote = source_path.as_ref().and_then(|_| quote_of(raw));
            if text.is_empty() {
                page.malformed_lines.push(start);
                continue;
            }
            let forgotten = lines
                .get(i)
                .and_then(|next| next.trim_end().strip_prefix(FORGOTTEN))
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
                .map(|at| at.timestamp_millis());
            page.items.push(MemoryItem {
                confirmed_ms: forgotten.or_else(|| uuid_ms(&id)),
                id,
                section,
                text,
                source_path,
                source_quote,
                local_only: raw.contains(LOCAL_ONLY),
                line: start + 1,
            });
            continue;
        }
        if let Some((_, _, inner)) = open.as_mut() {
            if !line.trim().is_empty() {
                inner.push(line);
            }
            continue;
        }
        if let Some(heading) = line.strip_prefix("## ") {
            section = MemorySection::from_heading(heading);
            continue;
        }
        if line.starts_with("# ") {
            section = None;
            continue;
        }
        let (Some(section), Some(raw)) = (section, list_item(line)) else {
            continue;
        };
        let text = strip_comments(raw).trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let id = ContentHash::of(format!("{}\n{}", section.key(), text).as_bytes())
            .as_str()
            .to_owned();
        if !seen.insert(id.clone()) {
            continue;
        }
        page.items.push(MemoryItem {
            id,
            section,
            text,
            source_path: None,
            source_quote: None,
            confirmed_ms: None,
            local_only: raw.contains(LOCAL_ONLY),
            line: line_no,
        });
    }
    if let Some((_, start, _)) = open {
        page.malformed_lines.push(start);
    }
    page.malformed_lines.sort_unstable();
    page
}

/// 列首（列 0）的无序列表项正文；缩进行是上一条的续行，不是新条目。
fn list_item(line: &str) -> Option<&str> {
    ["- ", "* ", "+ "]
        .into_iter()
        .find_map(|marker| line.strip_prefix(marker))
}

/// 声明块条目：去掉注释，拆出末尾「（出处链接）」，正文反转义。
fn claimed_text(rel: &str, raw: &str) -> (String, Option<String>) {
    let cleaned = strip_comments(raw);
    let cleaned = cleaned.trim();
    let (body, source) = match cleaned
        .strip_suffix('）')
        .and_then(|rest| rest.rfind("（[").map(|at| (&rest[..at], &rest[at..])))
    {
        Some((body, links)) => (
            body,
            crate::parse::extract_link_occurrences(links)
                .first()
                .and_then(|link| citation_source_path(rel, link)),
        ),
        None => (cleaned, None),
    };
    (unescape_markdown_text(body).trim().to_owned(), source)
}

/// 引文注释 `<!-- luna:quote:v1:<十六进制> -->` 里的原话；编码坏了就当没有。
fn quote_of(raw: &str) -> Option<String> {
    let hex = raw.split_once(QUOTE_PREFIX)?.1.split_once(" -->")?.0;
    if !hex.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(hex.get(at..at + 2)?, 16).ok())
        .collect::<Option<Vec<u8>>>()?;
    let payload: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    payload.get("quote")?.as_str().map(str::to_owned)
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("<!--") {
        out.push_str(&rest[..at]);
        match rest[at..].find("-->") {
            Some(end) => rest = &rest[at + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn uuid_ms(id: &str) -> Option<i64> {
    let (secs, nanos) = uuid::Uuid::parse_str(id).ok()?.get_timestamp()?.to_unix();
    Some(secs as i64 * 1000 + i64::from(nanos / 1_000_000))
}

/// 常驻消息里每条记忆的行首。
pub const RESIDENT_LINE_PREFIX: &str = "- ";

/// 常驻条数上限（ADR-185 ⑫）：请求落在本机且设备档位为 Low 时 12 条，其余情况 30 条（都还受 10% 预算约束）。
pub const RESIDENT_MAX_ITEMS: usize = 30;
pub const RESIDENT_MAX_ITEMS_LOW_LOCAL: usize = 12;

/// 常驻条目多久没被带上算「长期没用到」（ADR-185 ⑬）。
pub const RESIDENT_UNUSED_AFTER_MS: i64 = 90 * 24 * 60 * 60 * 1000;

/// 一条记忆的用量信号（ADR-185 ⑬，派生索引 `memory_usage`）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItemUsage {
    pub last_used_ms: Option<i64>,
    pub use_count: i64,
    pub last_dropped_ms: Option<i64>,
}

/// 全部用量信号。`since_ms` 为空 = 刚建或刚重建索引、还没有用量数据。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryUsage {
    pub since_ms: Option<i64>,
    pub items: std::collections::HashMap<String, ItemUsage>,
}

/// 常驻集（ADR-185 ⑥）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResidentSet {
    /// 带上的条目，最近确认的在前。
    pub items: Vec<MemoryRow>,
    /// 超出预算或条数上限没带上的条目 id。
    pub truncated: Vec<String>,
}

/// 「偏好」「关于我」两节、去掉本轮排除的条目，按最近确认时间从新到旧装入 `char_budget`
/// （按字符估，每条另计行首与换行），至多 `max_items` 条（ADR-185 ⑫）；第一条装不下的起，
/// 其后全部计入 `truncated`——留下的恒是最近确认的那几条，不拿更旧的短条目去填缝。
#[must_use]
pub fn resident_set(
    rows: &[MemoryRow],
    char_budget: usize,
    max_items: usize,
    excluded: &[String],
) -> ResidentSet {
    let mut candidates: Vec<&MemoryRow> = rows
        .iter()
        .filter(|row| row.section.is_resident())
        .filter(|row| !excluded.contains(&row.id))
        .collect();
    candidates.sort_by_key(|row| std::cmp::Reverse(row.confirmed_ms));
    let mut used = 0;
    let mut set = ResidentSet::default();
    for (i, row) in candidates.iter().enumerate() {
        let cost = RESIDENT_LINE_PREFIX.chars().count() + row.text.chars().count() + 1;
        if used + cost > char_budget || i == max_items {
            set.truncated = candidates[i..].iter().map(|row| row.id.clone()).collect();
            break;
        }
        used += cost;
        set.items.push((*row).clone());
    }
    set
}

// ── 写入（W1 记住 / W2 忘掉，TDD-06 §3.10.3）──────────────────────────────────
// 以下都是「旧页面 → 新页面」的纯文本变换；指纹核对、快照与原子写由调用方经
// `Vault::write_if_current` 完成，这里不碰 IO。

const QUOTE_PREFIX: &str = "<!-- luna:quote:v1:";

impl MemorySection {
    /// 新建页面或补节时写的二级标题。
    #[must_use]
    pub fn heading(self, zh: bool) -> &'static str {
        match (self, zh) {
            (Self::Preference, true) => "偏好",
            (Self::About, true) => "关于我",
            (Self::People, true) => "人与项目",
            (Self::History, true) => "历史",
            (Self::Preference, false) => "Preferences",
            (Self::About, false) => "About me",
            (Self::People, false) => "People & projects",
            (Self::History, false) => "History",
        }
    }
}

/// 「记住」的出处：对话笔记里用户那一轮的原话（ADR-185 ③，校验归调用方）。
#[derive(Clone, Copy, Debug)]
pub struct MemorySource<'a> {
    /// 对话笔记的库内路径。
    pub path: &'a str,
    pub title: &'a str,
    /// 用户那一轮的原话；合并留下的出处没有（[`merge`]）。
    pub quote: Option<&'a str>,
}

/// 新记忆页：frontmatter 身份 + 四节空标题。
#[must_use]
pub fn new_memory_page(zh: bool) -> String {
    let mut out = format!(
        "---\nluna:\n  memory: true\n---\n\n# {}\n",
        MemorySection::About.heading(zh)
    );
    for section in MemorySection::ALL {
        out.push_str(&format!("\n## {}\n", section.heading(zh)));
    }
    out
}

/// 在 `section` 末尾追加一条声明块（节不存在就补上）。正文压成一行并转义，出处写成
/// 「（[标题](路径)<!-- luna:quote:v1:… -->）」。
#[must_use]
pub fn remember(
    page_rel: &str,
    content: &str,
    section: MemorySection,
    text: &str,
    source: Option<MemorySource<'_>>,
    id: &str,
    zh: bool,
) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cite = source.map_or_else(String::new, |source| {
        let quote = source.quote.map_or_else(String::new, |quote| {
            let payload = serde_json::json!({ "quote": quote }).to_string();
            let hex: String = payload.bytes().map(|b| format!("{b:02x}")).collect();
            format!("{QUOTE_PREFIX}{hex} -->")
        });
        format!(
            "（{}{quote}）",
            crate::pathutil::markdown_link(
                page_rel,
                source.path,
                &crate::knowledge_evidence::escape_markdown_text(source.title)
            )
        )
    });
    let block = claim_block(
        id,
        &format!(
            "{}{cite}",
            crate::knowledge_evidence::escape_markdown_text(&text)
        ),
    );
    let mut lines = split_lines(content);
    insert_into_section(&mut lines, body_start(content), section, zh, block);
    lines.concat()
}

/// 给 `pick` 选中的条目盖上「只在本机处理」标记（ADR-042 ①）；没有要盖的返回 `None`。
pub fn mark_local_only(
    page_rel: &str,
    content: &str,
    pick: impl Fn(&MemoryItem) -> bool,
) -> Option<String> {
    let mut lines = split_lines(content);
    let mut changed = false;
    for item in parse_memory_page(page_rel, content).items {
        if item.local_only || !pick(&item) {
            continue;
        }
        let line = &mut lines[item.line as usize - 1];
        let end = line.trim_end().len();
        line.insert_str(end, &format!(" {LOCAL_ONLY}"));
        changed = true;
    }
    changed.then(|| lines.concat())
}

/// 一条声明块的三行：边界、列表项（`item` 已转义）、收尾。
fn claim_block(id: &str, item: &str) -> Vec<String> {
    vec![
        format!("{OPEN}{id} -->\n"),
        format!("- {item}\n"),
        format!("{CLOSE}\n"),
    ]
}

/// 「拆成一页」新建实体页时记忆页里留下的那条名称条目（ADR-185 ⑩ D6）。
#[derive(Clone, Copy, Debug)]
pub struct EntityLink<'a> {
    pub name: &'a str,
    /// 实体页的库内路径。
    pub path: &'a str,
    /// 名称条目的声明块 id。
    pub id: &'a str,
}

/// 把「人与项目」里 `ids` 对应的生效条目原样移出记忆页（手写条目套上新边界），按页内顺序拼成
/// 一段返回，供实体页接收；`link` 非空时在「人与项目」末尾补一条名称条目「名称（[名称](实体页)）」，
/// 出处即实体页。任一 id 不是「人与项目」的生效条目、或一条都没有时返回 `None`，一个字节不改。
#[must_use]
pub fn split_out(
    page_rel: &str,
    content: &str,
    ids: &[String],
    link: Option<EntityLink<'_>>,
    zh: bool,
) -> Option<(String, String)> {
    let page = parse_memory_page("", content);
    let mut lines = split_lines(content);
    let mut picked: Vec<((usize, usize), Vec<String>)> = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            continue;
        }
        let item = page
            .items
            .iter()
            .find(|item| &item.id == id && item.section == MemorySection::People)?;
        let (span, block, _) = item_block(&lines, item)?;
        picked.push((span, block));
    }
    if picked.is_empty() {
        return None;
    }
    picked.sort_unstable_by_key(|(span, _)| *span);
    let moved: String = picked
        .iter()
        .flat_map(|(_, block)| block.iter())
        .cloned()
        .collect();
    for ((start, end), _) in picked.iter().rev() {
        lines.drain(*start..*end);
    }
    if let Some(link) = link {
        let name = crate::knowledge_evidence::escape_markdown_text(link.name);
        let cite = crate::pathutil::markdown_link(page_rel, link.path, &name);
        let block = claim_block(link.id, &format!("{name}（{cite}）"));
        insert_into_section(
            &mut lines,
            body_start(content),
            MemorySection::People,
            zh,
            block,
        );
    }
    Some((lines.concat(), moved))
}

/// 新实体页：frontmatter 身份 + 名称作一级标题 + 搬来的块。
#[must_use]
pub fn new_entity_page(name: &str, moved: &str) -> String {
    format!(
        "---\nluna:\n  entity: true\n---\n\n# {}\n\n{moved}",
        crate::knowledge_evidence::escape_markdown_text(name)
    )
}

/// 追加到已有实体页的页尾。
#[must_use]
pub fn append_to_entity_page(content: &str, moved: &str) -> String {
    let mut out = content.to_owned();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(moved);
    out
}

/// 把 `ids` 对应的生效条目原样移进「历史」，块后记下忘掉时刻与原节。手写条目没有边界，
/// 移入时套上一对新边界（id 随之换新）。返回新页面与各条在历史里的 id（与 `ids` 去重后
/// 同序）；任一 id 不是生效条目时返回 `None`，一个字节不改。
#[must_use]
pub fn forget(
    content: &str,
    ids: &[String],
    at: chrono::DateTime<chrono::FixedOffset>,
    zh: bool,
) -> Option<(String, Vec<String>)> {
    let page = parse_memory_page("", content);
    let mut lines = split_lines(content);
    let mut wanted: Vec<&String> = Vec::new();
    for id in ids {
        if !wanted.contains(&id) {
            wanted.push(id);
        }
    }
    let mut spans = Vec::new();
    let mut moved = Vec::new();
    let mut history_ids = Vec::new();
    for id in wanted {
        let item = page
            .items
            .iter()
            .find(|item| &item.id == id && item.section != MemorySection::History)?;
        let (span, mut block, history_id) = item_block(&lines, item)?;
        block.push(format!(
            "{FORGOTTEN}{} from={} -->\n",
            at.to_rfc3339(),
            item.section.key()
        ));
        spans.push(span);
        moved.extend(block);
        history_ids.push(history_id);
    }
    spans.sort_unstable_by(|a, b| b.cmp(a));
    for (start, end) in spans {
        lines.drain(start..end);
    }
    let start = body_start(content);
    insert_into_section(&mut lines, start, MemorySection::History, zh, moved);
    Some((lines.concat(), history_ids))
}

/// 一条生效条目在页里占的行段、整块原文（补齐换行）与块 id。手写条目没有边界，套上一对新边界
/// （id 随之换新）。
fn item_block(
    lines: &[String],
    item: &MemoryItem,
) -> Option<((usize, usize), Vec<String>, String)> {
    let at_line = item.line as usize - 1;
    let claimed =
        at_line > 0 && marker_id_of(&lines[at_line - 1]).is_some_and(|open| open == item.id);
    let (span, mut block, id) = if claimed {
        let span = (at_line - 1, close_after(lines, at_line)? + 1);
        (span, lines[span.0..span.1].to_vec(), item.id.clone())
    } else {
        let end = (at_line + 1..lines.len())
            .find(|&i| !lines[i].starts_with([' ', '\t']) || lines[i].trim().is_empty())
            .unwrap_or(lines.len());
        let fresh = uuid::Uuid::now_v7().to_string();
        let mut block = vec![format!("{OPEN}{fresh} -->\n")];
        block.extend(lines[at_line..end].iter().cloned());
        block.push(format!("{CLOSE}\n"));
        ((at_line, end), block, fresh)
    };
    for line in &mut block {
        if !line.ends_with('\n') {
            line.push('\n');
        }
    }
    Some((span, block, id))
}

/// 把一条生效条目原样移到 `to` 节末尾（ADR-185 ⑬ 的「移到人与项目」）。移进「历史」走 [`forget`]
/// （要记忘掉时刻）；不是生效条目或已在 `to` 节时返回 `None`，一个字节不改。
#[must_use]
pub fn move_to_section(content: &str, id: &str, to: MemorySection, zh: bool) -> Option<String> {
    if to == MemorySection::History {
        return None;
    }
    let page = parse_memory_page("", content);
    let item = page.items.iter().find(|item| {
        item.id == id && item.section != MemorySection::History && item.section != to
    })?;
    let mut lines = split_lines(content);
    let ((start, end), block, _) = item_block(&lines, item)?;
    lines.drain(start..end);
    insert_into_section(&mut lines, body_start(content), to, zh, block);
    Some(lines.concat())
}

/// 把历史里的一条按 `from=` 移回原节，删掉忘掉注释。不是可恢复的历史条目时返回 `None`。
#[must_use]
pub fn restore(content: &str, id: &str, zh: bool) -> Option<String> {
    let page = parse_memory_page("", content);
    let item = page
        .items
        .iter()
        .find(|item| item.id == id && item.section == MemorySection::History)?;
    let mut lines = split_lines(content);
    let at_line = item.line as usize - 1;
    if at_line == 0 || marker_id_of(&lines[at_line - 1]).as_deref() != Some(id) {
        return None;
    }
    let close = close_after(&lines, at_line)?;
    let from = lines
        .get(close + 1)?
        .trim_end()
        .strip_prefix(FORGOTTEN)?
        .split_whitespace()
        .find_map(|token| token.strip_prefix("from="))
        .and_then(MemorySection::from_key)
        .filter(|section| *section != MemorySection::History)?;
    let mut block: Vec<String> = lines.drain(at_line - 1..close + 2).collect();
    block.pop();
    insert_into_section(&mut lines, body_start(content), from, zh, block);
    Some(lines.concat())
}

/// 「忘掉：」的候选：正文含全部关键词（忽略大小写）的条目，含历史节（调用方据节分成
/// 「可忘掉」与「可恢复」两组）。
#[must_use]
pub fn match_items<'a>(rows: &'a [MemoryRow], query: &str) -> Vec<&'a MemoryRow> {
    rows.iter()
        .filter(|row| text_matches(&row.text, query))
        .collect()
}

/// 条目正文是否含 `query` 的全部关键词（忽略大小写）；没有关键词不算命中。
#[must_use]
pub fn text_matches(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    let mut terms = query.split_whitespace().map(str::to_lowercase).peekable();
    terms.peek().is_some() && terms.all(|term| text.contains(term.as_str()))
}

/// 把同一节里意思相同的几条合成一条（ADR-185 ⑩ D4）：`text` 作为新条目写在那一节末尾（不带出处，
/// 显示为「对话中记下」；有一条带「只在本机处理」标记就一并带上；有一条属于某个空间就留着它的出处
/// 链接，否则归属随合并丢掉，ADR-195 ⑧），被合并的条目原样移进历史、可恢复。条目不足两条、有一条
/// 不是生效条目、不在同一节或分属两个空间时返回 `None`，一个字节不改。返回新页面与被合并条目在
/// 历史里的 id。
#[must_use]
#[allow(clippy::too_many_arguments)] // 纯函数，每一项都是调用方现成的一份
pub fn merge(
    spaces: &[String],
    page_rel: &str,
    content: &str,
    ids: &[String],
    text: &str,
    new_id: &str,
    at: chrono::DateTime<chrono::FixedOffset>,
    zh: bool,
) -> Option<(String, Vec<String>)> {
    let page = parse_memory_page(page_rel, content);
    let mut section = None;
    let mut home: Option<&str> = None;
    let mut distinct = 0;
    let mut local_only = false;
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            continue;
        }
        distinct += 1;
        let item = page
            .items
            .iter()
            .find(|item| &item.id == id && item.section != MemorySection::History)?;
        local_only |= item.local_only;
        if *section.get_or_insert(item.section) != item.section {
            return None;
        }
        let source = item.source_path.as_deref();
        if crate::spaces::in_different_spaces(spaces, source, home) {
            return None;
        }
        home = home.or(source.filter(|path| crate::space_of(spaces, path).is_some()));
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if distinct < 2 || text.is_empty() {
        return None;
    }
    let (forgotten, history_ids) = forget(content, ids, at, zh)?;
    let source = home.map(|path| MemorySource {
        path,
        title: std::path::Path::new(path)
            .file_stem()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or(path),
        quote: None,
    });
    let merged = remember(page_rel, &forgotten, section?, &text, source, new_id, zh);
    let merged = local_only
        .then(|| mark_local_only(page_rel, &merged, |item| item.id == new_id))
        .flatten()
        .unwrap_or(merged);
    Some((merged, history_ids))
}

/// 本机模型对一对同节条目的判定（ADR-185 ⑩ D4）。无关也记下：判过的对不再判。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PairVerdict {
    /// 说的是同一件事 → 建议合并。
    Same,
    /// 互相矛盾 → 只标分歧，由用户忘掉一条。
    Conflict,
    Unrelated,
}

impl PairVerdict {
    pub const ALL: [Self; 3] = [Self::Same, Self::Conflict, Self::Unrelated];

    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Self::Same => "same",
            Self::Conflict => "conflict",
            Self::Unrelated => "unrelated",
        }
    }

    #[must_use]
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.key() == key)
    }
}

/// bge-m3 上记忆条目对的候选余弦下限（ADR-185 ⑩ D4）。合成句基准（中英各半，23 对同义或矛盾、
/// 16 对同节无关，内部记录）：0.65 时同义与矛盾全部入选、无关只混进 1 对，交给模型筛；0.70 起
/// 开始漏矛盾（「北极星下个月上线 / 已经取消」0.676）。矛盾两句的余弦比同义低，阈值宁低勿高。
pub const MEMORY_PAIR_THRESHOLD: f32 = 0.65;

/// 每轮最多判几对（ADR-185 ⑩ D4）：余弦最高的先判，其余留到下一轮。
pub const MEMORY_PAIRS_PER_ROUND: usize = 20;

/// D4 的条目指纹：节 + 正文。改一个字或换一节就是另一条，要重新判。
#[must_use]
pub fn pair_fingerprint(section: MemorySection, text: &str) -> String {
    ContentHash::of(format!("{}\n{}", section.key(), text.trim()).as_bytes())
        .as_str()
        .chars()
        .take(16)
        .collect()
}

/// 一对的存储键：两个指纹按字典序排（无向）。
#[must_use]
pub fn pair_key(a: &str, b: &str) -> (String, String) {
    if a <= b {
        (a.to_owned(), b.to_owned())
    } else {
        (b.to_owned(), a.to_owned())
    }
}

/// 这一轮要交给模型判的候选对（`rows` 的下标）：同一节（不含历史）、不分属两个空间、指纹不同、
/// 还没判过、余弦（向量已归一化，点积即余弦）不低于 `threshold`；余弦高的在前，至多 `limit` 对。
#[must_use]
pub fn pair_candidates(
    spaces: &[String],
    rows: &[MemoryRow],
    vectors: &[Vec<f32>],
    judged: &std::collections::HashSet<(String, String)>,
    threshold: f32,
    limit: usize,
) -> Vec<(usize, usize)> {
    let prints: Vec<String> = rows
        .iter()
        .map(|row| pair_fingerprint(row.section, &row.text))
        .collect();
    let mut scored = Vec::new();
    for i in 0..rows.len().min(vectors.len()) {
        for j in i + 1..rows.len().min(vectors.len()) {
            if rows[i].section != rows[j].section
                || rows[i].section == MemorySection::History
                || prints[i] == prints[j]
                || crate::spaces::in_different_spaces(
                    spaces,
                    rows[i].source_path.as_deref(),
                    rows[j].source_path.as_deref(),
                )
                || judged.contains(&pair_key(&prints[i], &prints[j]))
            {
                continue;
            }
            let cosine = crate::dot(&vectors[i], &vectors[j]);
            if cosine >= threshold {
                scored.push((cosine, i, j));
            }
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, i, j)| (i, j))
        .collect()
}

/// 声明块列表项之后的收尾边界行。
fn close_after(lines: &[String], item_line: usize) -> Option<usize> {
    (item_line + 1..lines.len()).find(|&i| lines[i].starts_with("<!-- /luna:claim"))
}

fn marker_id_of(line: &str) -> Option<String> {
    marker_id(line.trim_end(), OPEN)
}

fn split_lines(content: &str) -> Vec<String> {
    content.split_inclusive('\n').map(str::to_owned).collect()
}

/// 正文第一行的下标（frontmatter 之后）。
fn body_start(content: &str) -> usize {
    content[..content.len() - body_of(content).len()]
        .matches('\n')
        .count()
}

/// 把 `block` 插到 `section` 最后一个非空行之后；没有这一节就补一节（历史之外的节补在
/// 「历史」之前）。
fn insert_into_section(
    lines: &mut Vec<String>,
    body_start: usize,
    section: MemorySection,
    zh: bool,
    block: Vec<String>,
) {
    let is_heading = |line: &str| line.starts_with("# ") || line.starts_with("## ");
    let heading_of = |line: &str| {
        line.trim_end()
            .strip_prefix("## ")
            .and_then(MemorySection::from_heading)
    };
    let ensure_newline = |lines: &mut Vec<String>, at: usize| {
        if let Some(line) = at.checked_sub(1).and_then(|i| lines.get_mut(i)) {
            if !line.ends_with('\n') {
                line.push('\n');
            }
        }
    };
    let start = body_start.min(lines.len());
    if let Some(heading) = (start..lines.len()).find(|&i| heading_of(&lines[i]) == Some(section)) {
        let end = (heading + 1..lines.len())
            .find(|&i| is_heading(&lines[i]))
            .unwrap_or(lines.len());
        let mut at = end;
        while at > heading + 1 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        ensure_newline(lines, at);
        lines.splice(at..at, block);
        return;
    }
    let history = (section != MemorySection::History)
        .then(|| {
            (start..lines.len()).find(|&i| heading_of(&lines[i]) == Some(MemorySection::History))
        })
        .flatten();
    let at = history.unwrap_or(lines.len());
    ensure_newline(lines, at);
    let mut added = vec![format!("## {}\n", section.heading(zh))];
    added.extend(block);
    if history.is_some() {
        added.push("\n".to_owned());
    } else if at > 0 && !lines[at - 1].trim().is_empty() {
        added.insert(0, "\n".to_owned());
    }
    lines.splice(at..at, added);
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID_A: &str = "019d1a08-7cf3-72d7-90fa-382ef03524ad";
    const ID_B: &str = "019d1a08-7cf3-72d7-90fa-382ef03524ae";
    const ID_C: &str = "019d1a08-7cf3-72d7-90fa-382ef03524af";

    fn page(body: &str) -> String {
        format!("---\nluna:\n  memory: true\n---\n{body}")
    }

    #[test]
    fn remembered_claims_and_handwritten_lines_are_told_apart() {
        let page = parse_memory_page(
            "关于我.md",
            "## 偏好\n<!-- luna:claim:019d1a08-7cf3-72d7-90fa-382ef03524ad -->\n- 回复用中文\n<!-- /luna:claim -->\n- 手写一条\n",
        );
        let handwritten: Vec<bool> = page
            .items
            .iter()
            .map(|item| is_handwritten_id(&item.id))
            .collect();
        assert_eq!(handwritten, vec![false, true]);
    }

    #[test]
    fn sections_claims_and_handwritten_items() {
        let content = page(&format!(
            "# 关于我\n\n## 偏好\n<!-- luna:claim:{ID_A} -->\n- 回复用中文（[对话](../Chats/c.md)<!-- luna:quote x -->）\n<!-- /luna:claim -->\n- 手写的一条\n  续行不算\n\n## 其他\n- 不是条目\n\n## About me\n* 我在做北极星\n"
        ));
        let parsed = parse_memory_page("Knowledge/关于我.md", &content);
        assert!(parsed.malformed_lines.is_empty());
        let got: Vec<_> = parsed
            .items
            .iter()
            .map(|i| (i.section, i.text.as_str(), i.source_path.as_deref()))
            .collect();
        assert_eq!(
            got,
            vec![
                (MemorySection::Preference, "回复用中文", Some("Chats/c.md")),
                (MemorySection::Preference, "手写的一条", None),
                (MemorySection::About, "我在做北极星", None),
            ]
        );
        assert_eq!(parsed.items[0].id, ID_A);
        assert!(parsed.items[0].confirmed_ms.is_some());
        assert_eq!(parsed.items[0].line, 9, "行号按整个文件计");
        assert!(parsed.items[1].confirmed_ms.is_none());
    }

    #[test]
    fn malformed_blocks_are_skipped_not_the_whole_page() {
        let content = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 没有收尾\n<!-- luna:claim:{ID_B} -->\n- 好的一条\n<!-- /luna:claim -->\n<!-- luna:claim:{ID_B} -->\n- 重复 id\n<!-- /luna:claim -->\n<!-- luna:claim:oops -->\n- 拼错边界\n<!-- /luna:claim -->\n- 手写照常\n"
        ));
        let parsed = parse_memory_page("Knowledge/关于我.md", &content);
        let texts: Vec<_> = parsed.items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts, vec!["好的一条", "手写照常"]);
        // 未收尾（6）、重复 id（11）、拼错开头的整块（14，块内文字不变成手写条目）。
        assert_eq!(parsed.malformed_lines, vec![6, 11, 14]);
    }

    #[test]
    fn block_with_two_items_is_malformed() {
        let content = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 一\n- 二\n<!-- /luna:claim -->\n"
        ));
        let parsed = parse_memory_page("Knowledge/关于我.md", &content);
        assert!(parsed.items.is_empty());
        assert_eq!(parsed.malformed_lines, vec![6]);
    }

    #[test]
    fn forgotten_items_carry_their_forget_time() {
        let content = page(&format!(
            "## 历史\n<!-- luna:claim:{ID_A} -->\n- 旧偏好\n<!-- /luna:claim -->\n<!-- luna:forgotten 2026-12-08T10:00:00+00:00 from=preference -->\n"
        ));
        let parsed = parse_memory_page("Knowledge/关于我.md", &content);
        assert_eq!(parsed.items[0].section, MemorySection::History);
        assert_eq!(parsed.items[0].confirmed_ms, Some(1_796_724_000_000));
    }

    #[test]
    fn duplicate_handwritten_lines_project_once() {
        let content = page("## 偏好\n- 一样\n- 一样\n## 关于我\n- 一样\n");
        let parsed = parse_memory_page("Knowledge/关于我.md", &content);
        assert_eq!(parsed.items.len(), 2, "同节重复只算一条，异节各算一条");
    }

    #[test]
    fn identity_excludes_topic_and_map() {
        let mut meta = LunaMeta {
            memory: true,
            ..LunaMeta::default()
        };
        assert!(is_memory_page(&meta));
        meta.topic = true;
        assert!(!is_memory_page(&meta));
        meta.topic = false;
        meta.knowledge_map = true;
        assert!(!is_memory_page(&meta));
    }

    #[test]
    fn entity_identity_excludes_other_system_pages_and_auto_tags() {
        let mut meta = LunaMeta {
            entity: true,
            ..LunaMeta::default()
        };
        assert!(is_entity_page(&meta));
        assert!(!meta.allows_auto_ai_tags());
        meta.memory = true;
        assert!(!is_entity_page(&meta));
        meta.memory = false;
        meta.topic = true;
        assert!(!is_entity_page(&meta));
    }

    /// 拆页（ADR-185 ⑩ D6）：勾选的条目连同边界与出处原样搬出（手写的套上新边界），记忆页留一条
    /// 出处是实体页的名称条目；不是「人与项目」生效条目的 id 一律拒绝。
    #[test]
    fn split_out_moves_people_items_verbatim_and_leaves_a_name_entry() {
        let content = page(&format!(
            "## 偏好\n- 回复用中文\n\n## 人与项目\n- 苏蔓负责北极星\n<!-- luna:claim:{ID_A} -->\n- 苏蔓周三休假（[会](../Chats/会.md)<!-- luna:quote:v1:7b7d -->）\n<!-- /luna:claim -->\n- 老周管火星\n\n## 历史\n"
        ));
        let rel = "Knowledge/关于我.md";
        let parsed = parse_memory_page(rel, &content);
        let handwritten = parsed.items[1].id.clone();
        let preference = parsed.items[0].id.clone();
        let ids = vec![ID_A.to_owned(), handwritten.clone(), ID_A.to_owned()];
        let link = EntityLink {
            name: "苏蔓",
            path: "Knowledge/苏蔓.md",
            id: ID_B,
        };
        let (next, moved) = split_out(rel, &content, &ids, Some(link), true).unwrap();
        assert!(
            parse_memory_page(rel, &next).malformed_lines.is_empty(),
            "{next}"
        );
        assert_eq!(
            items(&next),
            [
                (MemorySection::Preference, "回复用中文".to_owned()),
                (MemorySection::People, "老周管火星".to_owned()),
                (MemorySection::People, "苏蔓".to_owned()),
            ]
        );
        let name = parse_memory_page(rel, &next)
            .items
            .into_iter()
            .find(|item| item.id == ID_B)
            .unwrap();
        assert_eq!(name.source_path.as_deref(), Some("Knowledge/苏蔓.md"));

        // 页内顺序；声明块整块原样（含引文注释），手写条目换上新边界。
        assert!(moved.contains(&format!(
            "<!-- luna:claim:{ID_A} -->\n- 苏蔓周三休假（[会](../Chats/会.md)<!-- luna:quote:v1:7b7d -->）\n<!-- /luna:claim -->\n"
        )));
        assert!(moved.find("苏蔓负责北极星").unwrap() < moved.find("苏蔓周三休假").unwrap());
        let entity = new_entity_page("苏蔓", &moved);
        assert!(is_entity_page(&crate::frontmatter::read_luna(&entity)));
        assert!(entity.contains("\n# 苏蔓\n"));
        assert!(entity.ends_with(&moved));
        let as_page = format!("## 人与项目\n{moved}");
        let carried = parse_memory_page("Knowledge/苏蔓.md", &as_page);
        assert!(carried.malformed_lines.is_empty(), "{entity}");
        assert_eq!(carried.items.len(), 2);
        assert_eq!(carried.items[1].source_path.as_deref(), Some("Chats/会.md"));

        // 追加：不再补名称条目，块接在页尾。
        let (again, _) = split_out(rel, &content, &[ID_A.to_owned()], None, true).unwrap();
        assert!(!again.contains(ID_B));
        assert_eq!(
            append_to_entity_page("# 苏蔓\n- 已有", "- 新块\n"),
            "# 苏蔓\n- 已有\n- 新块\n"
        );

        assert!(split_out(rel, &content, &[preference], None, true).is_none());
        assert!(split_out(rel, &content, &["nope".to_owned()], None, true).is_none());
        assert!(split_out(rel, &content, &[], None, true).is_none());
    }

    #[test]
    fn resident_set_keeps_the_newest_preferences_and_facts_within_budget() {
        let row = |id: &str, section, text: &str, confirmed_ms| MemoryRow {
            id: id.to_owned(),
            section,
            text: text.to_owned(),
            source_path: None,
            confirmed_ms,
            local_only: false,
        };
        let rows = vec![
            row("old", MemorySection::Preference, "旧偏好", 1),
            row("people", MemorySection::People, "张三是设计师", 9),
            row("gone", MemorySection::History, "已忘掉的", 9),
            row("new", MemorySection::About, "我在做北极星项目", 5),
            row("skip", MemorySection::Preference, "这次不用", 8),
        ];
        let ids = |set: &ResidentSet| set.items.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
        let excluded = vec!["skip".to_owned()];

        let all = resident_set(&rows, 1_000, RESIDENT_MAX_ITEMS, &excluded);
        assert_eq!(ids(&all), ["new", "old"]);
        assert!(all.truncated.is_empty());

        // 只装得下一条：留最近确认的那条，旧的计入截掉。
        let one = resident_set(
            &rows,
            "- 我在做北极星项目\n".chars().count(),
            RESIDENT_MAX_ITEMS,
            &excluded,
        );
        assert_eq!(ids(&one), ["new"]);
        assert_eq!(one.truncated, ["old"]);

        let none = resident_set(&rows, 0, RESIDENT_MAX_ITEMS, &excluded);
        assert!(none.items.is_empty());
        assert_eq!(none.truncated, ["new", "old"]);
    }

    /// 条数上限（ADR-185 ⑫）：预算再宽也只装 `max_items` 条，留最近确认的，其余记作截掉。
    #[test]
    fn resident_set_stops_at_the_item_cap() {
        let rows: Vec<MemoryRow> = (0..31)
            .map(|i| MemoryRow {
                id: format!("p{i}"),
                section: MemorySection::Preference,
                text: format!("偏好{i}"),
                source_path: None,
                confirmed_ms: i,
                local_only: false,
            })
            .collect();
        for (cap, kept) in [(RESIDENT_MAX_ITEMS_LOW_LOCAL, 12), (RESIDENT_MAX_ITEMS, 30)] {
            let set = resident_set(&rows, 100_000, cap, &[]);
            assert_eq!(set.items.len(), kept);
            assert_eq!(set.truncated.len(), 31 - kept);
            assert_eq!(set.items[0].id, "p30", "最近确认的在前");
            assert!(set.truncated.contains(&"p0".to_owned()), "最旧的被截掉");
        }
        let exact = resident_set(&rows[..12], 100_000, RESIDENT_MAX_ITEMS_LOW_LOCAL, &[]);
        assert_eq!(exact.items.len(), 12, "恰好 12 条不截");
        assert!(exact.truncated.is_empty());
    }

    fn at() -> chrono::DateTime<chrono::FixedOffset> {
        chrono::DateTime::parse_from_rfc3339("2026-12-09T10:00:00+08:00").unwrap()
    }

    fn items(content: &str) -> Vec<(MemorySection, String)> {
        parse_memory_page("Knowledge/关于我.md", content)
            .items
            .into_iter()
            .map(|item| (item.section, item.text))
            .collect()
    }

    #[test]
    fn remember_appends_a_claim_with_its_quoted_source_to_the_section() {
        let content = page("# 关于我\n\n## 偏好\n- 手写的一条\n\n## 关于我\n- 我在做北极星\n");
        let source = MemorySource {
            path: "Chats/会话 [1].md",
            title: "会话 [1]",
            quote: Some("以后回复都用中文 -->，谢谢"),
        };
        let next = remember(
            "Knowledge/关于我.md",
            &content,
            MemorySection::Preference,
            "回复用中文\n（*简洁*）",
            Some(source),
            ID_A,
            true,
        );
        let parsed = parse_memory_page("Knowledge/关于我.md", &next);
        assert!(parsed.malformed_lines.is_empty(), "{next}");
        let added = parsed.items.iter().find(|item| item.id == ID_A).unwrap();
        assert_eq!(added.section, MemorySection::Preference);
        assert_eq!(
            added.text, "回复用中文 （*简洁*）",
            "压成一行、转义后读回原文"
        );
        assert_eq!(added.source_path.as_deref(), Some("Chats/会话 [1].md"));
        assert_eq!(
            added.source_quote.as_deref(),
            Some("以后回复都用中文 -->，谢谢"),
            "出处核对要拿回原话：引文注释解码后逐字一致"
        );
        assert!(
            !next.contains("以后回复"),
            "引文只以编码形态落盘，不会被当成正文或注释边界"
        );
        assert_eq!(
            items(&next)[..2],
            [
                (MemorySection::Preference, "手写的一条".to_owned()),
                (
                    MemorySection::Preference,
                    "回复用中文 （*简洁*）".to_owned()
                ),
            ],
            "追加在本节末尾、下一节之前"
        );
    }

    #[test]
    fn remember_creates_missing_sections_before_history() {
        let fresh = new_memory_page(true);
        assert!(is_memory_page(&crate::frontmatter::read_luna(&fresh)));
        let next = remember(
            "Knowledge/关于我.md",
            &fresh,
            MemorySection::People,
            "张三是设计师",
            None,
            ID_A,
            true,
        );
        assert_eq!(
            items(&next),
            [(MemorySection::People, "张三是设计师".to_owned())]
        );

        let without = page("## 历史\n");
        let next = remember(
            "Knowledge/关于我.md",
            &without,
            MemorySection::About,
            "我在做北极星",
            None,
            ID_B,
            false,
        );
        assert_eq!(
            items(&next),
            [(MemorySection::About, "我在做北极星".to_owned())]
        );
        assert!(next.find("## About me").unwrap() < next.find("## 历史").unwrap());
    }

    /// 「只在本机处理」标记盖在条目自己身上（ADR-042 ①）：正文、id 与出处不变，忘掉、恢复、
    /// 合并都带着走。
    #[test]
    fn the_local_only_mark_travels_with_the_item() {
        let rel = "Knowledge/关于我.md";
        let content = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 预算 120 万（[会](../Chats/会.md)<!-- luna:quote:v1:7b7d -->）\n<!-- /luna:claim -->\n- 手写的一条\n- 不相干\n"
        ));
        let plain = parse_memory_page(rel, &content).items;
        let marked = mark_local_only(rel, &content, |item| item.text != "不相干").unwrap();
        let mut now = parse_memory_page(rel, &marked).items;
        assert_eq!(
            now.iter().map(|item| item.local_only).collect::<Vec<_>>(),
            [true, true, false]
        );
        now.iter_mut().for_each(|item| item.local_only = false);
        assert_eq!(now, plain, "除了标记什么都没变");
        assert!(mark_local_only(rel, &marked, |item| item.text != "不相干").is_none());

        let at = chrono::DateTime::parse_from_rfc3339("2026-12-17T10:00:00+08:00").unwrap();
        let local = |content: &str, text: &str| {
            parse_memory_page(rel, content)
                .items
                .into_iter()
                .find(|item| item.text == text)
                .unwrap()
                .local_only
        };
        let (forgotten, _) = forget(&marked, &[ID_A.to_owned()], at, true).unwrap();
        assert!(local(&forgotten, "预算 120 万"));
        let restored = restore(&forgotten, ID_A, true).unwrap();
        assert!(local(&restored, "预算 120 万"));

        let other = plain[2].id.clone();
        for (page, expected) in [(&marked, true), (&content, false)] {
            let ids = [ID_A.to_owned(), other.clone()];
            let (merged, _) = merge(&[], rel, page, &ids, "预算和别的", ID_B, at, true).unwrap();
            assert_eq!(local(&merged, "预算和别的"), expected);
        }
    }

    #[test]
    fn forget_moves_items_into_history_and_restore_moves_them_back() {
        let content = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 回复用中文\n<!-- /luna:claim -->\n- 手写的一条\n  续行跟着走\n- 留下的\n\n## 关于我\n- 我在做北极星\n"
        ));
        let handwritten = items(&content)
            .iter()
            .position(|(_, text)| text == "手写的一条")
            .map(|at| parse_memory_page("", &content).items[at].id.clone())
            .unwrap();
        let (next, history_ids) = forget(
            &content,
            &[ID_A.to_owned(), handwritten.clone(), ID_A.to_owned()],
            at(),
            true,
        )
        .unwrap();
        let parsed = parse_memory_page("", &next);
        assert!(parsed.malformed_lines.is_empty(), "{next}");
        assert_eq!(history_ids.len(), 2, "重复的 id 只移一次");
        assert_eq!(history_ids[0], ID_A);
        assert_ne!(history_ids[1], handwritten, "手写条目移入时套上新边界");
        assert_eq!(
            items(&next),
            [
                (MemorySection::Preference, "留下的".to_owned()),
                (MemorySection::About, "我在做北极星".to_owned()),
                (MemorySection::History, "回复用中文".to_owned()),
                (MemorySection::History, "手写的一条".to_owned()),
            ]
        );
        assert!(
            next.contains("  续行跟着走\n<!-- /luna:claim -->"),
            "{next}"
        );
        let gone = parsed.items.iter().find(|item| item.id == ID_A).unwrap();
        assert_eq!(gone.confirmed_ms, Some(at().timestamp_millis()));

        let back = restore(&next, &history_ids[1], true).unwrap();
        let back = restore(&back, ID_A, true).unwrap();
        assert_eq!(
            items(&back),
            [
                (MemorySection::Preference, "留下的".to_owned()),
                (MemorySection::Preference, "手写的一条".to_owned()),
                (MemorySection::Preference, "回复用中文".to_owned()),
                (MemorySection::About, "我在做北极星".to_owned()),
            ]
        );
        assert!(!back.contains("luna:forgotten"));
        assert!(
            parse_memory_page("", &back).malformed_lines.is_empty(),
            "{back}"
        );
    }

    /// 「移到人与项目」（ADR-185 ⑬）：声明块原样搬（id 与出处不变），手写条目套上边界；
    /// 历史条目、已在目标节的、移进历史的一律不动。
    #[test]
    fn move_to_section_carries_the_block_unchanged() {
        let content = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 北极星周会在周三（[会](Notes/会.md)）\n<!-- /luna:claim -->\n- 手写的一条\n\n## 人与项目\n- 张三是设计师\n"
        ));
        let next = move_to_section(&content, ID_A, MemorySection::People, true).unwrap();
        let parsed = parse_memory_page("", &next);
        assert!(parsed.malformed_lines.is_empty(), "{next}");
        let moved = parsed.items.iter().find(|item| item.id == ID_A).unwrap();
        assert_eq!(moved.section, MemorySection::People);
        assert_eq!(moved.source_path.as_deref(), Some("Notes/会.md"));
        assert_eq!(
            items(&next),
            [
                (MemorySection::Preference, "手写的一条".to_owned()),
                (MemorySection::People, "张三是设计师".to_owned()),
                (MemorySection::People, "北极星周会在周三".to_owned()),
            ]
        );
        let handwritten = parse_memory_page("", &content).items[1].id.clone();
        let next = move_to_section(&content, &handwritten, MemorySection::People, true).unwrap();
        assert!(
            parse_memory_page("", &next).malformed_lines.is_empty(),
            "{next}"
        );
        assert_eq!(
            items(&next)[2],
            (MemorySection::People, "手写的一条".to_owned())
        );
        assert!(move_to_section(&content, ID_A, MemorySection::Preference, true).is_none());
        assert!(move_to_section(&content, ID_A, MemorySection::History, true).is_none());
        assert!(move_to_section(&content, "nope", MemorySection::People, true).is_none());
    }

    /// 合并（ADR-185 ⑩ D4）：新句写在那一节末尾、不带出处；被合并的两条连同出处原样进历史、可恢复。
    #[test]
    fn merge_writes_one_unsourced_item_and_moves_the_originals_to_history() {
        let content = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 回复用中文（[会](Notes/会.md)）\n<!-- /luna:claim -->\n- 请用中文回答\n- 别的一条\n\n## 历史\n"
        ));
        let handwritten = parse_memory_page("", &content).items[1].id.clone();
        let ids = [ID_A.to_owned(), handwritten.clone()];
        let new_id = "019d1a08-7cf3-72d7-90fa-382ef03524af";
        let (next, moved) = merge(
            &[],
            "Knowledge/关于我.md",
            &content,
            &ids,
            " 回复一律用中文 ",
            new_id,
            at(),
            true,
        )
        .unwrap();
        let parsed = parse_memory_page("", &next);
        assert!(parsed.malformed_lines.is_empty(), "{next}");
        assert_eq!(
            items(&next),
            [
                (MemorySection::Preference, "别的一条".to_owned()),
                (MemorySection::Preference, "回复一律用中文".to_owned()),
                (MemorySection::History, "回复用中文".to_owned()),
                (MemorySection::History, "请用中文回答".to_owned()),
            ]
        );
        let merged = parsed.items.iter().find(|item| item.id == new_id).unwrap();
        assert_eq!(merged.source_path, None, "合并出的新条目不带出处");
        let kept = parsed.items.iter().find(|item| item.id == ID_A).unwrap();
        assert_eq!(kept.source_path.as_deref(), Some("Notes/会.md"));
        assert_eq!(moved.len(), 2);
        assert!(
            restore(&next, &moved[1], true).is_some(),
            "历史里的原条目可恢复"
        );

        assert!(merge(
            &[],
            "",
            &content,
            &[ID_A.to_owned()],
            "x",
            new_id,
            at(),
            true
        )
        .is_none());
        assert!(
            merge(
                &[],
                "",
                &content,
                &[ID_A.to_owned(), ID_A.to_owned()],
                "x",
                new_id,
                at(),
                true
            )
            .is_none(),
            "同一条算一条"
        );
        assert!(merge(&[], "", &content, &ids, "  ", new_id, at(), true).is_none());
        let cross = page(&format!(
            "## 偏好\n<!-- luna:claim:{ID_A} -->\n- 一条\n<!-- /luna:claim -->\n## 人与项目\n<!-- luna:claim:{ID_B} -->\n- 另一条\n<!-- /luna:claim -->\n"
        ));
        assert!(
            merge(
                &[],
                "",
                &cross,
                &[ID_A.to_owned(), ID_B.to_owned()],
                "x",
                new_id,
                at(),
                true
            )
            .is_none(),
            "不同节不合并"
        );
    }

    /// 候选对（ADR-185 ⑩ D4）：只取同一节、还没判过、余弦够高的，高的在前、到上限即止。
    #[test]
    fn pair_candidates_are_same_section_unjudged_and_ranked() {
        let row = |id: &str, section, text: &str| MemoryRow {
            id: id.into(),
            section,
            text: text.into(),
            source_path: None,
            confirmed_ms: 0,
            local_only: false,
        };
        let rows = [
            row("a", MemorySection::Preference, "甲"),
            row("b", MemorySection::Preference, "乙"),
            row("c", MemorySection::Preference, "丙"),
            row("d", MemorySection::About, "丁"),
            row("h", MemorySection::History, "戊"),
            row("h2", MemorySection::History, "己"),
        ];
        let unit = |degrees: f32| vec![degrees.to_radians().cos(), degrees.to_radians().sin()];
        // 两两余弦：a·b = cos10° ≈ 0.985，b·c = cos20° ≈ 0.940，a·c = cos30° ≈ 0.866。
        let vectors = [
            unit(0.0),
            unit(10.0),
            unit(30.0),
            unit(0.0),
            unit(0.0),
            unit(0.0),
        ];
        let none = std::collections::HashSet::new();
        assert_eq!(
            pair_candidates(&[], &rows, &vectors, &none, 0.8, 10),
            [(0, 1), (1, 2), (0, 2)]
        );
        assert_eq!(
            pair_candidates(&[], &rows, &vectors, &none, 0.8, 1),
            [(0, 1)]
        );
        let fp = |r: &MemoryRow| pair_fingerprint(r.section, &r.text);
        let judged: std::collections::HashSet<_> = [pair_key(&fp(&rows[1]), &fp(&rows[0]))]
            .into_iter()
            .collect();
        assert_eq!(
            pair_candidates(&[], &rows, &vectors, &judged, 0.8, 10),
            [(1, 2), (0, 2)],
            "判过的对不再判（键与顺序无关）"
        );
        assert_eq!(
            pair_candidates(&[], &rows, &vectors, &none, 0.95, 10),
            [(0, 1)]
        );

        // 甲、乙分属两个空间就不拿来比；丙的出处不在任何空间，和谁都比（ADR-195 ⑧）。
        let spaces = ["工作".to_owned(), "个人".to_owned()];
        let mut rows = rows;
        for (row, source) in rows
            .iter_mut()
            .zip(["工作/a.md", "个人/b.md", "Chats/c.md"])
        {
            row.source_path = Some(source.into());
        }
        assert_eq!(
            pair_candidates(&spaces, &rows, &vectors, &none, 0.8, 10),
            [(1, 2), (0, 2)]
        );
    }

    /// 合并留着空间的归属：出处链接跟着走、不带原话；分属两个空间的不合（ADR-195 ⑧）。
    #[test]
    fn merging_keeps_the_space_the_items_came_from() {
        const REL: &str = "Knowledge/关于我.md";
        let mut content = new_memory_page(true);
        for (path, id) in [
            ("Chats/c.md", ID_A),
            ("工作/[一] 组/周会.md", ID_B),
            ("个人/日记.md", ID_C),
        ] {
            let source = MemorySource {
                path,
                title: "题",
                quote: Some("原话"),
            };
            let section = MemorySection::People;
            content = remember(REL, &content, section, "预算", Some(source), id, true);
        }
        let spaces = ["工作".to_owned(), "个人".to_owned()];
        let new_id = "019d1a08-7cf3-72d7-90fa-382ef03524ff";
        let merged = |spaces: &[String], ids: [&str; 2]| {
            let ids = ids.map(str::to_owned);
            let (next, _) = merge(spaces, REL, &content, &ids, "预算", new_id, at(), true)?;
            let page = parse_memory_page(REL, &next);
            page.items.into_iter().find(|item| item.id == new_id)
        };
        let item = merged(&spaces, [ID_A, ID_B]).unwrap();
        assert_eq!(item.source_path.as_deref(), Some("工作/[一] 组/周会.md"));
        assert_eq!((item.text.as_str(), item.source_quote), ("预算", None));
        assert!(merged(&spaces, [ID_B, ID_C]).is_none());
        for ids in [[ID_A, ID_B], [ID_B, ID_C]] {
            let item = merged(&[], ids).unwrap();
            assert_eq!(item.source_path, None, "没分空间照旧不带出处");
        }
    }

    /// 候选阈值只在标定过的 profile 上有（ADR-185 ⑩ D4）：其他嵌入模型整项跳过，不拿别人的阈值凑合。
    #[test]
    fn only_the_calibrated_embedding_profile_judges_memory_pairs() {
        for model in [
            "bge-m3",
            "qwen3-embedding:0.6b",
            "qwen3-embedding:4b",
            "qwen3-embedding:8b",
        ] {
            let threshold = crate::embedding_profile(model)
                .unwrap()
                .memory_pair_threshold;
            let expected = (model == "bge-m3").then_some(MEMORY_PAIR_THRESHOLD);
            assert_eq!(threshold, expected, "{model}");
        }
    }

    #[test]
    fn forget_and_restore_refuse_ids_they_cannot_move() {
        let content = page(&format!(
            "## 偏好\n- 留下的\n## 历史\n<!-- luna:claim:{ID_B} -->\n- 旧的\n<!-- /luna:claim -->\n- 手写进历史的\n"
        ));
        assert!(forget(&content, &["nope".to_owned()], at(), true).is_none());
        assert!(
            forget(&content, &[ID_B.to_owned()], at(), true).is_none(),
            "历史条目不能再忘一次"
        );
        assert!(
            restore(&content, ID_B, true).is_none(),
            "没有忘掉注释就不知道原节"
        );
        let active = parse_memory_page("", &content).items[0].id.clone();
        assert!(
            restore(&content, &active, true).is_none(),
            "生效条目不能恢复"
        );
    }

    #[test]
    fn forget_candidates_match_every_keyword() {
        let row = |id: &str, section, text: &str| MemoryRow {
            id: id.to_owned(),
            section,
            text: text.to_owned(),
            source_path: None,
            confirmed_ms: 0,
            local_only: false,
        };
        let rows = vec![
            row("a", MemorySection::Preference, "回复用中文 Chinese"),
            row("b", MemorySection::About, "我在做北极星项目"),
            row("c", MemorySection::History, "回复用中文"),
        ];
        let ids = |query| {
            match_items(&rows, query)
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids("中文"), ["a", "c"]);
        assert_eq!(ids("中文 chinese"), ["a"]);
        assert!(ids("中文 北极星").is_empty());
        assert!(ids("  ").is_empty());
    }
}
