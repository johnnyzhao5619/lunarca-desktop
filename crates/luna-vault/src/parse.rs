//! 笔记解析助手（派生索引的输入加工，TDD-06 §3）。零外部依赖的纯函数，便于 headless 重测。
//!
//! - [`title_of`]：标题 = 文件名 stem（去 `.md`）——**单一来源**（标题 = 文件名 = 链接锚点，§3）。
//! - [`clean_for_fts`]：FTS 入库前预清洗——剥 frontmatter（[`crate::frontmatter::body_of`]）+ 剥时间轴
//!   行标记 `[HH:MM:SS.mmm]`（§3 索引卫生命门），否则搜索会命中 YAML 键与时间码、`snippet` 被污染。
//!   时间码与结构脚手架的判定住在 `luna_sync_core::scaffold`，标签的读法住在 `luna_sync_core::tags`——
//!   网页版的 WASM 与桌面共用同一份（ADR-177 ⑥）；调用方直接从那里引用。
//! - [`extract_links`]：解析 wikilink `[[t]]`/`[[t|alias]]`/`![[embed]]` 与标准 md 相对链接
//!   `[文本](rel.md)`，建 `links` 边（§3 反链图谱统一）。

use crate::frontmatter::body_of;
use luna_sync_core::link_scan::scan_links;

/// FTS 预清洗：剥 frontmatter + 移除时间轴行标记 `[HH:MM:SS(.mmm)]` + 丢弃结构脚手架行，
/// 仅留可读正文。
///
/// 输出只用于 FTS 匹配与 snippet，**不承担偏移语义**（命中定位由 `Vault::search` 重读文件
/// 逐行完成，TDD-06 §3.1），故整行丢弃是安全的。
#[must_use]
pub fn clean_for_fts(content: &str) -> String {
    let body = body_of(content);
    let mut out = String::with_capacity(body.len());
    for line in body.split_inclusive('\n') {
        if luna_sync_core::scaffold::is_scaffold_line(line) {
            // 行内容不入索引，但保留换行——不改变行结构，snippet 不会把上下两行黏成一句。
            if line.ends_with('\n') {
                out.push('\n');
            }
            continue;
        }
        strip_timecodes_into(line, &mut out);
    }
    out
}

/// 把一行的时间轴标记剥掉后写入 `out`（其余字节原样保留）。
fn strip_timecodes_into(line: &str, out: &mut String) {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(len) = luna_sync_core::scaffold::timecode_len(&bytes[i..]) {
                i += len;
                // 跳过紧随标记的一个空格（常见 "[..] 正文"），避免行首留下孤立空格。
                if bytes.get(i) == Some(&b' ') {
                    i += 1;
                }
                continue;
            }
        }
        // 安全推进一个 UTF-8 字符（i 始终落在字符边界）。
        let ch_len = utf8_char_len(bytes[i]);
        out.push_str(&line[i..i + ch_len]);
        i += ch_len;
    }
}

fn utf8_char_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}

/// 解析正文中的链接目标（wikilink 与标准 md 相对链接），建 `links` 边（§3）。
/// 返回去重后的目标字符串列表（保留原书写，规范化交由索引层）。
#[must_use]
pub fn extract_links(content: &str) -> Vec<String> {
    extract_links_inner(content, true)
}

/// 声明出处按出现顺序编号；同一文件的两个独立引文不能被图谱用的去重规则折叠。
#[must_use]
pub fn extract_link_occurrences(content: &str) -> Vec<String> {
    extract_links_inner(content, false)
}

fn extract_links_inner(content: &str, deduplicate: bool) -> Vec<String> {
    let body = body_of(content);
    let mut out = Vec::new();
    for link in scan_links(body) {
        let target = body[link.target.clone()].to_string();
        if deduplicate {
            push_unique(&mut out, target);
        } else {
            out.push(target);
        }
    }
    out
}

/// 一行内**已是链接或代码**的字节区间（wikilink / md 链接 / 行内 code）。
///
/// 供「未链接提及」（PRD-16-013）判定改写禁区：往已有链接或行内代码里再插一层链接会
/// 毁掉它们。与 [`extract_links`] 共用同一套语法识别（此处只多返回区间、不返回目标），
/// 故两处对「什么算链接」的答案恒一致。
#[must_use]
pub fn link_spans(line: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            if let Some(close) = line[i + 1..].find('`') {
                out.push((i, i + 1 + close + 1));
                i += 1 + close + 1;
                continue;
            }
        }
        if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
            if let Some(close) = line[i + 2..].find("]]") {
                let start = i.saturating_sub(usize::from(i > 0 && bytes[i - 1] == b'!'));
                out.push((start, i + 2 + close + 2));
                i += 2 + close + 2;
                continue;
            }
        }
        if bytes[i] == b'[' {
            if let Some(rb) = line[i..].find("](") {
                let text_end = i + rb;
                if let Some(close) = line[text_end + 2..].find(')') {
                    out.push((i, text_end + 2 + close + 1));
                    i = text_end + 2 + close + 1;
                    continue;
                }
            }
        }
        i += utf8_char_len(bytes[i]);
    }
    out
}

fn push_unique(v: &mut Vec<String>, s: String) {
    if !v.contains(&s) {
        v.push(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use luna_sync_core::link_scan::LinkKind;
    use luna_sync_core::links::{split_wikilink_target, title_of};

    #[test]
    fn title_is_filename_stem() {
        assert_eq!(title_of("日常/会议纪要.md"), "会议纪要");
        assert_eq!(title_of("note.md"), "note");
        assert_eq!(title_of("无扩展"), "无扩展");
    }

    #[test]
    fn clean_strips_frontmatter_and_timecodes() {
        let content =
            "---\nluna:\n  type: recording\n---\n[00:00:12.480] 大家好\n[01:02:03] 第二段";
        let cleaned = clean_for_fts(content);
        assert!(!cleaned.contains("luna"), "不该含 frontmatter：{cleaned}");
        assert!(!cleaned.contains('['), "不该含时间码：{cleaned}");
        assert!(cleaned.contains("大家好"));
        assert!(cleaned.contains("第二段"));
    }

    #[test]
    fn clean_drops_scaffold_lines() {
        // 转写哨兵与对话角色标题是 Lunarca 自己写的结构脚手架，不是任何人写下的内容（ADR-024）。
        let content = "<!-- luna:transcript -->\n[00:00:01] 说了一句\n<!-- /luna:transcript -->\n";
        let cleaned = clean_for_fts(content);
        assert!(
            !cleaned.contains("luna:transcript"),
            "哨兵应剥净：{cleaned}"
        );
        assert!(cleaned.contains("说了一句"), "正文须保留：{cleaned}");

        let chat = "## User\n\n帮我看看这段代码\n\n## Assistant\n\n这里有个空指针\n";
        let cleaned = clean_for_fts(chat);
        assert!(!cleaned.contains("Assistant"), "角色标题应剥净：{cleaned}");
        assert!(!cleaned.contains("## User"), "角色标题应剥净：{cleaned}");
        assert!(cleaned.contains("帮我看看这段代码"));
        assert!(cleaned.contains("这里有个空指针"));
    }

    #[test]
    fn clean_keeps_user_written_headings_that_merely_start_with_role_words() {
        // 判据是整行精确匹配——用户自己写的标题是内容，理应可搜。
        let cleaned = clean_for_fts("## User research\n\n## Assistant 岗位职责\n");
        assert!(cleaned.contains("User research"), "{cleaned}");
        assert!(cleaned.contains("Assistant 岗位职责"), "{cleaned}");
    }

    #[test]
    fn clean_keeps_non_timecode_brackets() {
        // 普通中括号（如脚注 [1]、待办 [ ]）不应被误删。
        let cleaned = clean_for_fts("见 [1] 与 [ ] 任务");
        assert!(cleaned.contains("[1]"));
        assert!(cleaned.contains("[ ]"));
    }

    #[test]
    fn extracts_both_link_kinds() {
        let body = "见 [[会议纪要]] 与 [[项目|别名]]，嵌入 ![[图]]，外链 [文档](项目/计划.md) 与 [站](https://x.com)";
        let links = extract_links(body);
        assert!(links.contains(&"会议纪要".to_string()));
        assert!(links.contains(&"项目".to_string()));
        assert!(links.contains(&"图".to_string()));
        assert!(links.contains(&"项目/计划.md".to_string()));
        assert!(!links.iter().any(|l| l.starts_with("https")), "外链不建边");
    }

    #[test]
    fn link_scan_skips_code_and_keeps_only_the_target_part() {
        // 建边与改名重构共用这一份扫描（TDD-06 §3 改名重构 ③）。
        let content = "```\n[[围栏]]\n```\n~~~~\n[[波浪]]\n~~~~\n\n    [[缩进代码]]\n\n\
            `[[行内]]` [[真的#节|别名]] [t](a.md#节 \"标题\") ![](<带 空格.png>) [u](手写 空格.md) [w](https://x.com)\n";
        assert_eq!(
            extract_links(content),
            vec!["真的", "a.md", "带 空格.png", "手写 空格.md"]
        );
        let spans = scan_links(content);
        let embed_or_md: Vec<_> = spans.iter().map(|l| (l.kind, l.angle)).collect();
        assert_eq!(
            embed_or_md,
            vec![
                (LinkKind::Wiki { embed: false }, false),
                (LinkKind::Markdown, false),
                (LinkKind::Markdown, true),
                (LinkKind::Markdown, false),
            ]
        );
        // 双反引号包住单反引号也是一整段代码。
        assert!(extract_links("``a ` [[x]]`` 外").is_empty());
    }

    #[test]
    fn wikilink_fragment_is_not_part_of_the_target() {
        assert_eq!(
            split_wikilink_target(" 周报 # 下周计划 "),
            ("周报", Some("下周计划"))
        );
        assert_eq!(split_wikilink_target("周报#"), ("周报", None));
        assert_eq!(split_wikilink_target("周报"), ("周报", None));
        let links = extract_links("见 [[周报#计划]]、[[周报#^k1|块]] 与 [[#本页标题]]");
        assert_eq!(links, vec!["周报".to_string()]);
    }
}

/// 正文里的待办统计（PRD-06-058 G）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TodoStats {
    /// 还没勾的条数。
    pub open: u32,
    /// 总条数（`0` = 这篇没有待办）。
    pub total: u32,
}

/// 数一段正文里的 Markdown 复选框。
///
/// 判定在这里而不在前端（ADR-003）：待办既可能来自 AI 提炼（PRD-06-058 C′ 写的
/// `- [ ] …`），也可能是用户自己敲的——两种都是同一种正文事实，只该有一个人认识它。
///
/// 口径刻意收得很紧：**行首（可缩进）的列表标记 + 方括号 + 单个空格**。放宽会把正文里
/// 谈论待办的句子（「我写了 - [x] 这种东西」）也数进去，而列表上那个数字一旦不可信，
/// 用户就再也不看它了。
///
/// 围栏代码块内的复选框不算——那是代码示例，不是这篇笔记的待办。
#[must_use]
pub fn todo_stats(body: &str) -> TodoStats {
    let mut stats = TodoStats::default();
    let mut in_fence = false;
    for line in body.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        else {
            continue;
        };
        let rest = rest.trim_start();
        let done = match rest.get(..4) {
            Some("[ ] ") => false,
            Some("[x] ") | Some("[X] ") => true,
            // `- [ ]` 后面什么都没有（空待办）也算一条：用户敲了框就是打算填。
            _ => match rest.trim_end() {
                "[ ]" => false,
                "[x]" | "[X]" => true,
                _ => continue,
            },
        };
        stats.total += 1;
        if !done {
            stats.open += 1;
        }
    }
    stats
}

/// 一篇速记的到期状态（`luna.dates` 相对于「今天」）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DueState {
    /// 没有日期线索。
    #[default]
    None,
    /// 最早的那个日期就是今天。
    Today,
    /// 最早的那个日期已经过去了。
    Overdue,
    /// 都在将来。
    Upcoming,
}

/// 判定一组 ISO 日期相对于今天的状态（取**最早**的那一个说话）。
///
/// `today` 与列表里的日期都是 `YYYY-MM-DD`：同为定长的 ISO 形状，字典序即时间序，
/// 不必解析成日期类型再比一次。非法形状（模型偶尔回一个别的东西）直接跳过——
/// 提炼那一侧已经用 ResultSchema 校验过形状，这里是第二道，不该因为一个坏值就整篇失声。
#[must_use]
pub fn due_state(dates: &[String], today: &str) -> DueState {
    let mut earliest: Option<&str> = None;
    for date in dates {
        let d = date.trim();
        if d.len() != 10
            || !d.as_bytes().iter().enumerate().all(|(i, b)| {
                if i == 4 || i == 7 {
                    *b == b'-'
                } else {
                    b.is_ascii_digit()
                }
            })
        {
            continue;
        }
        if earliest.is_none_or(|e| d < e) {
            earliest = Some(d);
        }
    }
    match earliest {
        None => DueState::None,
        Some(d) if d < today => DueState::Overdue,
        Some(d) if d == today => DueState::Today,
        Some(_) => DueState::Upcoming,
    }
}

#[cfg(test)]
mod todo_tests {
    use super::*;

    #[test]
    fn todo_stats_counts_checkboxes_and_ignores_prose_and_code() {
        let body = "\
# 周会
- [ ] 发周报
- [x] 订会议室
* [ ] 星号也算
+ [X] 加号也算

普通一行 - [x] 谈论待办的句子不算（不在行首）

```
- [ ] 代码示例里的不算
```
- 不是待办的普通列表项
";
        let stats = todo_stats(body);
        assert_eq!(stats.total, 4, "四个真待办");
        assert_eq!(stats.open, 2, "两个没勾");
    }

    #[test]
    fn todo_stats_is_zero_when_there_is_nothing_to_do() {
        assert_eq!(todo_stats("就是一段话\n"), TodoStats::default());
        // 列表上那个数字一旦把散文也数进去就不可信了，而不可信的数字用户再也不看。
        assert_eq!(todo_stats("聊到 [x] 这种写法\n"), TodoStats::default());
    }

    #[test]
    fn due_state_speaks_for_the_earliest_date() {
        let today = "2026-09-09";
        assert_eq!(due_state(&[], today), DueState::None);
        assert_eq!(
            due_state(&["2026-09-20".into(), "2026-09-01".into()], today),
            DueState::Overdue,
            "最早的那个已经过去了，就该按它说话"
        );
        assert_eq!(due_state(&["2026-09-09".into()], today), DueState::Today);
        assert_eq!(due_state(&["2026-12-01".into()], today), DueState::Upcoming);
    }

    #[test]
    fn due_state_skips_malformed_dates_instead_of_going_silent() {
        // 模型偶尔回一个别的形状；因为一个坏值就让整篇失声，比忽略它更糟。
        let today = "2026-09-09";
        assert_eq!(
            due_state(&["下周三".into(), "2026-09-01".into()], today),
            DueState::Overdue
        );
        assert_eq!(due_state(&["下周三".into()], today), DueState::None);
    }
}
