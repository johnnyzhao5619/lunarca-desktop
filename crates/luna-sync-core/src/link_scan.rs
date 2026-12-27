//! 正文里的链接扫描（纯逻辑）：桌面的链接索引、改名重构、附件检测与网页版改名用的是这同一份。

use std::ops::Range;

/// 一条链接是哪种写法。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    /// `[[目标]]`；`embed` = 前缀 `!` 的嵌入 `![[目标]]`。
    Wiki { embed: bool },
    /// `[文字](路径)` 与图片 `![文字](路径)`。
    Markdown,
}

/// 正文里的一条链接：只记**指向谁**那一段的字节区间，片段（`#标题`）、别名（`|显示`）、
/// md 链接的标题（`"说明"`）与尖括号都在区间之外——改写时只换这一段，其余原样留着。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkRef {
    pub kind: LinkKind,
    /// 目标文字在原文里的字节区间（wikilink：`|` 与 `#` 之前、去掉首尾空白；md：路径部分）。
    pub target: Range<usize>,
    /// md 链接的目标写在 `<…>` 里（可含空格，改写时不转义）。
    pub angle: bool,
}

/// 正文里 HTML 媒体标签的 `src`（`<img>` / `<video>` / `<audio>` / `<source>`）。Markdown
/// 链接扫描不认这一种，而从别处粘来的笔记常这么引图——孤儿附件检测漏掉它就会把在用的图
/// 当孤儿（PRD-06-012 ②）。只认带引号的值；宁可多认（代码块里的示例也算），不可漏认。
pub fn html_media_sources(content: &str) -> Vec<&str> {
    let lower = content.to_ascii_lowercase();
    let mut out = Vec::new();
    for tag in ["<img", "<video", "<audio", "<source"] {
        let mut from = 0;
        while let Some(found) = lower[from..].find(tag) {
            let start = from + found;
            let end = lower[start..]
                .find('>')
                .map_or(lower.len(), |offset| start + offset);
            from = start + tag.len();
            let Some(attr) = lower[start..end].find("src=") else {
                continue;
            };
            let value_start = start + attr + 4;
            let Some(quote) = content[value_start..]
                .chars()
                .next()
                .filter(|c| *c == '"' || *c == '\'')
            else {
                continue;
            };
            let inner = value_start + 1;
            if let Some(close) = content[inner..end].find(quote) {
                let value = content[inner..inner + close].trim();
                if !value.is_empty() {
                    out.push(value);
                }
            }
        }
    }
    out
}

/// 全文的链接扫描——建 `links` 边与改名重构**共用这一份**（TDD-06 §3 改名重构 ③）。
///
/// 两边各认一套的代价是真实的：改名器此前只认行首 ```，`~~~` 围栏与行内代码里的示例
/// 链接会被改写；md 链接的 `#片段` 没剥，`[t](a.md#节)` 改名后不更新。这里跳过：
/// ``` / `~~~` 围栏（闭合需同字符且不短于开头）、缩进代码块（空行之后缩进 ≥4，列表里的
/// 缩进不算）、行内代码（同长度反引号配对）。外链（带 `://`、`mailto:`）与纯锚点不收。
#[must_use]
pub fn scan_links(content: &str) -> Vec<LinkRef> {
    let mut out = Vec::new();
    let mut offset = 0usize;
    let mut fence: Option<(u8, usize)> = None;
    let mut prev_blank = true;
    let mut in_indented_code = false;
    let mut in_list = false;
    for raw in content.split_inclusive('\n') {
        let line_start = offset;
        offset += raw.len();
        let line = raw.trim_end_matches(['\n', '\r']);
        let indent = line
            .bytes()
            .take_while(|b| *b == b' ' || *b == b'\t')
            .map(|b| if b == b'\t' { 4 } else { 1 })
            .sum::<usize>();
        let trimmed = line.trim_start_matches([' ', '\t']);
        if let Some((ch, len)) = fence {
            let run = trimmed.bytes().take_while(|b| *b == ch).count();
            if indent <= 3 && run >= len && trimmed[run..].trim().is_empty() {
                fence = None;
            }
            continue;
        }
        if indent <= 3 {
            let first = trimmed.bytes().next();
            if let Some(ch @ (b'`' | b'~')) = first {
                let run = trimmed.bytes().take_while(|b| *b == ch).count();
                if run >= 3 {
                    fence = Some((ch, run));
                    continue;
                }
            }
        }
        if trimmed.is_empty() {
            prev_blank = true;
            continue;
        }
        if indent >= 4 && !in_list && (prev_blank || in_indented_code) {
            in_indented_code = true;
            prev_blank = false;
            continue;
        }
        in_indented_code = false;
        if starts_list_item(trimmed) {
            in_list = true;
        } else if indent == 0 && prev_blank {
            in_list = false;
        }
        prev_blank = false;
        scan_line_links(line, line_start, &mut out);
    }
    out
}

fn starts_list_item(trimmed: &str) -> bool {
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        return true;
    }
    let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && (trimmed[digits..].starts_with(". ") || trimmed[digits..].starts_with(") "))
}

fn scan_line_links(line: &str, base: usize, out: &mut Vec<LinkRef>) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // 行内代码：同长度的反引号串才闭合；配不上的反引号按字面走。
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|b| **b == b'`').count();
            let fence = &line[i..i + run];
            let mut search = i + run;
            let mut closed = None;
            while let Some(at) = line[search..].find(fence) {
                let at = search + at;
                let len = bytes[at..].iter().take_while(|b| **b == b'`').count();
                if len == run {
                    closed = Some(at + run);
                    break;
                }
                search = at + len;
            }
            i = closed.unwrap_or(i + run);
            continue;
        }
        if bytes[i] == b'[' && bytes.get(i + 1) == Some(&b'[') {
            if let Some(close) = line[i + 2..].find("]]") {
                let inner_start = i + 2;
                let inner = &line[inner_start..inner_start + close];
                let before_alias = inner.split('|').next().unwrap_or(inner);
                let note = before_alias.split('#').next().unwrap_or(before_alias);
                let lead = note.len() - note.trim_start().len();
                let trimmed = note.trim();
                if !trimmed.is_empty() {
                    let start = base + inner_start + lead;
                    out.push(LinkRef {
                        kind: LinkKind::Wiki {
                            embed: i > 0 && bytes[i - 1] == b'!',
                        },
                        target: start..start + trimmed.len(),
                        angle: false,
                    });
                }
                i = inner_start + close + 2;
                continue;
            }
        }
        if bytes[i] == b']' && bytes.get(i + 1) == Some(&b'(') && line[..i].contains('[') {
            if let Some((link, end)) = markdown_destination(line, i + 2, base) {
                out.extend(link);
                i = end;
                continue;
            }
        }
        i += utf8_char_len(bytes[i]);
    }
}

/// `](` 之后的目标：返回（链接，`)` 之后的位置）。目标里的括号需配平；`<…>` 可含空格。
fn markdown_destination(line: &str, open: usize, base: usize) -> Option<(Option<LinkRef>, usize)> {
    let bytes = line.as_bytes();
    let mut start = open;
    while bytes.get(start) == Some(&b' ') {
        start += 1;
    }
    let (path_start, path_end, angle, mut cursor) = if bytes.get(start) == Some(&b'<') {
        let close = line[start + 1..].find('>')? + start + 1;
        (start + 1, close, true, close + 1)
    } else {
        let mut depth = 0usize;
        let mut end = start;
        while end < bytes.len() {
            match bytes[end] {
                b'(' => depth += 1,
                b')' if depth == 0 => break,
                b')' => depth -= 1,
                b' ' | b'\t' => break,
                _ => {}
            }
            end += 1;
        }
        (start, end, false, end)
    };
    // 标题（`"说明"`）与空白一直吃到收尾的 `)`。
    let mut depth = 0usize;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'(' => depth += 1,
            b')' if depth == 0 => break,
            b')' => depth -= 1,
            _ => {}
        }
        cursor += 1;
    }
    if cursor >= bytes.len() {
        return None;
    }
    // 手写的 `[x](带 空格.md)` 不合 CommonMark，但此前一直被当作链接认、建过反链：空白之后
    // 不是标题（引号或括号开头）时，整段到 `)` 都算路径，不让这些链接突然「消失」。
    let path_end = if !angle && path_end < cursor {
        let rest = line[path_end..cursor].trim_start();
        if rest.is_empty() || rest.starts_with(['"', '\'', '(']) {
            path_end
        } else {
            path_start + line[path_start..cursor].trim_end().len()
        }
    } else {
        path_end
    };
    let dest = &line[path_start..path_end];
    let path = dest.split('#').next().unwrap_or(dest);
    let link = (is_local_link(path) && !path.trim().is_empty()).then(|| LinkRef {
        kind: LinkKind::Markdown,
        target: base + path_start..base + path_start + path.len(),
        angle,
    });
    Some((link, cursor + 1))
}

fn is_local_link(dest: &str) -> bool {
    !dest.is_empty()
        && !dest.starts_with('#')
        && !dest.contains("://")
        && !dest.starts_with("mailto:")
}

fn utf8_char_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    }
}
