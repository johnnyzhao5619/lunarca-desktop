//! `luna:` 块里几样机读字段的读与就地改写（纯逻辑）：改名之后 frontmatter 里记的库内路径跟着换、AI 维护页的
//! 正文指纹跟着新正文登记。只换那一个标量，其余字节不动；桌面改写整块时走它自己的写入器。

use serde::Deserialize;
use serde_yaml_ng::Value;

use crate::frontmatter::{find_frontmatter, frontmatter_inner_range, line_at, trim_cr};
use crate::hashing::ContentHash;
use crate::path::LUNA_SYNCED_DIR;
use crate::tags::frontmatter_value;

/// 新证据主题页的元数据版本；不认识的版本原样保留、不改写。
pub const KNOWLEDGE_SCHEMA: u32 = 1;

/// 从媒体相对路径派生边车存储路径（`.luna/sidecars/<hash8>.segments.json`）。
///
/// hash8 = `ContentHash::of(media_rel.as_bytes())` 前 8 字符，避免同 stem 不同目录碰撞。
#[must_use]
pub fn sidecar_path_for(media_rel: &str) -> String {
    let hash: String = ContentHash::of(media_rel.as_bytes())
        .as_str()
        .chars()
        .take(8)
        .collect();
    format!("{LUNA_SYNCED_DIR}/{hash}.segments.json")
}

/// `luna.compute` 唯一有含义的取值：只在本机处理（ADR-042 ①）。
pub const COMPUTE_LOCAL: &str = "local";

/// 这份原文标了「只在本机处理」吗（ADR-042 ①）。桌面每个把笔记交给模型的入口与网页版笔记 AI 共用这一条
/// （TDD-17 §5.8）。
///
/// 别的键写坏时桌面的严格读取（`read_luna_checked`）整块失败，标记不能跟着静默失效；所以严格读不了就逐行找，
/// 宁可多拦。说明里写的就是 `luna.compute: local`，照着写成一行的也算。正文不算；开头是 `---` 却没闭合时
/// 整份都当作 frontmatter。
#[must_use]
pub fn content_local_only(content: &str) -> bool {
    let (region, strict) = match find_frontmatter(content) {
        Some(span) => {
            let inner = &content[span.inner_start..span.inner_end];
            (inner, strict_luna(inner))
        }
        None if trim_cr(line_at(content, 0).0) == "---" => (content, None),
        None => return false,
    };
    let marked = strict
        .as_ref()
        .and_then(|luna| luna.compute.as_ref()?.as_str())
        .is_some_and(|raw| raw.trim().eq_ignore_ascii_case(COMPUTE_LOCAL));
    marked
        || region.lines().any(|line| {
            let key = line.trim_start_matches(['"', '\'']);
            key.strip_prefix("luna.").is_some_and(line_marks_local)
                || (strict.is_none() && line_marks_local(line))
        })
}

/// 与桌面严格读取同一判据：YAML 解析得了、顶层是映射、`luna` 缺席或按 [`LunaShape`] 解得出来。
fn strict_luna(inner: &str) -> Option<LunaShape> {
    let value = serde_yaml_ng::from_str::<Value>(inner).ok()?;
    if !value.is_mapping() {
        return None;
    }
    match value.get("luna") {
        None => Some(LunaShape::default()),
        Some(luna) => serde_yaml_ng::from_value(luna.clone()).ok(),
    }
}

/// `luna:` 块的类型形状：字段名与类型逐一对应桌面的 `LunaMeta`（luna-vault），只用来判「严格读取会不会失败」——
/// 网页版编不进 luna-vault。两边一致由 luna-vault 的 `the_shared_rule_falls_back_exactly_when_the_strict_read_fails` 逐字段钉住。
#[derive(Default, Deserialize)]
#[serde(default)]
#[allow(dead_code, reason = "只看解不解得出来，字段不读")]
struct LunaShape {
    schema: u32,
    #[serde(rename = "type")]
    note_type: NoteTypeShape,
    // `stage` / `compute` / `project_stage`（与它的 baseline）在桌面是宽容读取：任何值都收下。
    stage: Option<Value>,
    compute: Option<Value>,
    project_stage: Option<Value>,
    project_stage_baseline: Option<Value>,
    created: Option<String>,
    meeting_id: Option<String>,
    refined_at: Option<String>,
    adopted: Option<String>,
    dates: Vec<String>,
    project_channels: Vec<String>,
    project_publish_date: Option<String>,
    project_archived: bool,
    word_goal: Option<u32>,
    desktop_note: Option<DesktopNoteShape>,
    media: Vec<MediaShape>,
    bookmarks: Vec<u64>,
    speakers: std::collections::BTreeMap<String, String>,
    ai_tags: Vec<String>,
    ai_tags_src: Option<String>,
    source_url: Option<String>,
    original: Option<OriginalShape>,
    clip: Option<ClipShape>,
    distill_note: Option<String>,
    distill_source: Option<String>,
    distill_src: Option<String>,
    distill_body: Option<String>,
    distill_template: Option<String>,
    distill_full_text: Option<bool>,
    distill_output_truncated: Option<String>,
    topic: bool,
    knowledge_map: bool,
    memory: bool,
    entity: bool,
    topic_src: Option<String>,
    knowledge: Option<Value>,
    synth_body: Option<String>,
    transcript_authoritative: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum NoteTypeShape {
    #[default]
    Note,
    QuickNote,
    Recording,
    Transcript,
    Chat,
    Document,
    VideoProject,
    Script,
    Swipe,
}

#[derive(Default, Deserialize)]
#[serde(default)]
#[allow(dead_code, reason = "只看解不解得出来，字段不读")]
struct DesktopNoteShape {
    x: Option<i32>,
    y: Option<i32>,
    w: Option<u32>,
    h: Option<u32>,
    color: Option<String>,
    pinned: bool,
}

#[derive(Deserialize)]
#[allow(dead_code, reason = "只看解不解得出来，字段不读")]
struct MediaShape {
    path: String,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    transcript: bool,
    #[serde(default)]
    translation: bool,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    lang: Option<String>,
    #[serde(default)]
    segments: Option<String>,
    #[serde(default)]
    part_start_ms: Option<u64>,
    #[serde(default)]
    part_end_ms: Option<u64>,
    #[serde(default)]
    tracks: Option<String>,
}

#[derive(Deserialize)]
#[allow(dead_code, reason = "只看解不解得出来，字段不读")]
struct OriginalShape {
    path: String,
    sha256: String,
    format: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
#[allow(dead_code, reason = "只看解不解得出来，字段不读")]
struct ClipShape {
    author: Option<String>,
    published: Option<String>,
    site: Option<String>,
}

/// 一行里写着 `compute: local`（容许缩进、引号、大小写、流式写法与行尾注释；整行注释不算）。
fn line_marks_local(line: &str) -> bool {
    const QUOTES: [char; 2] = ['"', '\''];
    let line = line.trim().to_ascii_lowercase();
    if line.starts_with('#') {
        return false;
    }
    line.match_indices("compute").any(|(at, key)| {
        let boundary = |c: char| c.is_whitespace() || QUOTES.contains(&c) || "{},#".contains(c);
        line[..at].chars().next_back().is_none_or(boundary)
            && line[at + key.len()..]
                .trim_start_matches(QUOTES)
                .trim_start()
                .strip_prefix([':', '：'])
                .and_then(|value| {
                    value
                        .trim_start()
                        .trim_start_matches(QUOTES)
                        .trim_start()
                        .strip_prefix(COMPUTE_LOCAL)
                })
                .is_some_and(|rest| rest.chars().next().is_none_or(boundary))
    })
}

fn luna(content: &str) -> Option<Value> {
    frontmatter_value(content)?.get("luna").cloned()
}

/// `luna.media[].path`：这篇笔记的录音与视频。
#[must_use]
pub fn media_paths(content: &str) -> Vec<String> {
    luna(content)
        .as_ref()
        .and_then(|luna| luna.get("media"))
        .and_then(Value::as_sequence)
        .into_iter()
        .flatten()
        .filter_map(|media| media.get("path")?.as_str().map(str::to_owned))
        .collect()
}

/// 改名重构能不能改这一篇：证据元数据的版本不认识、或带证据声明而 frontmatter 已坏的页原样保留。
#[must_use]
pub fn relink_allowed(content: &str) -> bool {
    match frontmatter_value(content) {
        Some(value) => value
            .get("luna")
            .and_then(|luna| luna.get("knowledge"))
            .is_none_or(|knowledge| {
                knowledge.get("schema").and_then(Value::as_u64) == Some(u64::from(KNOWLEDGE_SCHEMA))
            }),
        None => !content.contains("<!-- luna:claim:"),
    }
}

/// 逐行走 `luna:` 块，把 `edit` 认下的单行标量换掉。`knowledge:` 子树是证据契约，整段跳过。
fn edit_scalars(
    content: &str,
    mut edit: impl FnMut(&str, &str) -> Option<String>,
) -> Option<String> {
    let range = frontmatter_inner_range(content)?;
    let mut out = String::with_capacity(content.len());
    out.push_str(&content[..range.start]);
    let (mut in_luna, mut skip_deeper_than) = (false, None::<usize>);
    let mut changed = false;
    let mut cursor = range.start;
    while cursor < range.end {
        let (raw, after) = line_at(content, cursor);
        let line = trim_cr(raw);
        let text = line.trim_start_matches(' ');
        let indent = line.len() - text.len();
        let replaced = (|| {
            if text.is_empty() {
                return None;
            }
            if indent == 0 && !text.starts_with('-') {
                in_luna = text.trim_end() == "luna:";
                skip_deeper_than = None;
                return None;
            }
            if !in_luna || skip_deeper_than.is_some_and(|depth| indent > depth) {
                return None;
            }
            skip_deeper_than = None;
            let body = text.trim_start_matches(['-', ' ']);
            let (key, value) = body.split_once(':')?;
            if key == "knowledge" {
                skip_deeper_than = Some(indent);
                return None;
            }
            let value = value.trim();
            let current: String = serde_yaml_ng::from_str(value).ok()?;
            let next = edit(key, &current)?;
            let rendered = serde_yaml_ng::to_string(&next).ok()?;
            let start = line.len() - body.len() + key.len() + 1;
            Some(format!("{} {}", &line[..start], rendered.trim_end()))
        })();
        match replaced {
            Some(next) => {
                changed = true;
                out.push_str(&next);
                out.push_str(&content[cursor + line.len()..after]);
            }
            None => out.push_str(&content[cursor..after]),
        }
        cursor = after;
    }
    out.push_str(&content[range.end..]);
    changed.then_some(out)
}

/// 记着库内路径的字段（`media[].path` / `media[].segments`、`original.path`、蒸馏的两个指针）跟着一批移动
/// 换成新路径；没有要换的为 `None`。
#[must_use]
pub fn remap_paths(content: &str, forward: impl Fn(&str) -> Option<String>) -> Option<String> {
    edit_scalars(content, |key, value| {
        matches!(key, "path" | "segments" | "distill_note" | "distill_source")
            .then(|| forward(value))
            .flatten()
            .filter(|next| next != value)
    })
}

/// 系统改写了正文之后补上底版指纹（`luna.synth_body`，ADR-026 ①）：改写前仍与底版一致的 AI 维护页把新正文登记为
/// 新底版，否则一次纯路径改动就会让它永久进入人工复核；被人改过的页保留旧指纹。
#[must_use]
pub fn refresh_synth_body(before: &str, updated: String) -> String {
    let hash = |content: &str| {
        let start = find_frontmatter(content).map_or(0, |span| span.body_start);
        ContentHash::of(&content.as_bytes()[start..]).to_string()
    };
    let recorded = luna(before).filter(|luna| {
        ["topic", "knowledge_map"]
            .iter()
            .any(|key| luna.get(*key).and_then(Value::as_bool) == Some(true))
    });
    let untouched = recorded
        .as_ref()
        .and_then(|luna| luna.get("synth_body")?.as_str())
        == Some(hash(before).as_str());
    if !untouched {
        return updated;
    }
    let next = hash(&updated);
    edit_scalars(&updated, |key, _| {
        (key == "synth_body").then(|| next.clone())
    })
    .unwrap_or(updated)
}

/// 复制一份笔记时的正文：去掉 `luna.desktop_note`——钉在桌面上的是那一篇，不是它的副本；其余字节不动。
#[must_use]
pub fn without_desktop_note(content: &str) -> String {
    let Some(range) = frontmatter_inner_range(content) else {
        return content.to_owned();
    };
    let mut out = String::with_capacity(content.len());
    out.push_str(&content[..range.start]);
    let (mut in_luna, mut dropping) = (false, None::<usize>);
    let mut cursor = range.start;
    while cursor < range.end {
        let (raw, after) = line_at(content, cursor);
        let line = trim_cr(raw);
        let text = line.trim_start_matches(' ');
        let indent = line.len() - text.len();
        if dropping.is_some_and(|depth| !text.is_empty() && indent <= depth) {
            dropping = None;
        }
        if indent == 0 && !text.is_empty() && !text.starts_with('-') {
            in_luna = text.trim_end() == "luna:";
        } else if in_luna && text.starts_with("desktop_note:") {
            dropping = Some(indent);
        }
        if dropping.is_none() {
            out.push_str(&content[cursor..after]);
        }
        cursor = after;
    }
    out.push_str(&content[range.end..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECORDING: &str = "---\ntitle: 路径\npath: 录音/a.wav\nluna:\n  type: meeting\n  media:\n  - path: 录音/a.wav\n    duration: 3.5\n    segments: .luna/sidecars/1.json\n  distill_note: '知识/a: 纪要.md'\n  knowledge:\n    schema: 1\n    path: 录音/a.wav\ntags: [x]\n---\n正文 path: 录音/a.wav\n";

    #[test]
    fn paths_follow_the_move_and_nothing_else_changes() {
        let out = remap_paths(RECORDING, |old| match old {
            "录音/a.wav" => Some("归档/a: 1.wav".to_owned()),
            "知识/a: 纪要.md" => Some("归档/纪要.md".to_owned()),
            _ => None,
        })
        .unwrap();
        assert_eq!(media_paths(&out), vec!["归档/a: 1.wav"]);
        assert_eq!(
            out,
            RECORDING
                .replacen("  - path: 录音/a.wav", "  - path: '归档/a: 1.wav'", 1)
                .replace("'知识/a: 纪要.md'", "归档/纪要.md")
        );
        assert_eq!(remap_paths(RECORDING, |_| None), None);
        assert_eq!(remap_paths("没有 frontmatter", |_| Some("x".into())), None);
    }

    #[test]
    fn only_an_untouched_ai_page_gets_its_new_body_registered() {
        let page = |body: &str, recorded: &str| {
            format!("---\nluna:\n  topic: true\n  synth_body: {recorded}\n---\n{body}")
        };
        let hash = |body: &str| ContentHash::of(body.as_bytes()).to_string();
        let before = page("见 [[a]]", &hash("见 [[a]]"));
        assert_eq!(
            refresh_synth_body(&before, page("见 [[b]]", &hash("见 [[a]]"))),
            page("见 [[b]]", &hash("见 [[b]]"))
        );
        let edited = page("人改过 [[a]]", &hash("见 [[a]]"));
        let updated = page("人改过 [[b]]", &hash("见 [[a]]"));
        assert_eq!(refresh_synth_body(&edited, updated.clone()), updated);
    }

    #[test]
    fn a_copy_is_not_pinned_to_the_desktop() {
        let pinned =
            "---\nluna:\n  type: note\n  desktop_note:\n    x: 1\n    color: blue\n  word_goal: 5\ntags: [a]\n---\n正文\n";
        assert_eq!(
            without_desktop_note(pinned),
            "---\nluna:\n  type: note\n  word_goal: 5\ntags: [a]\n---\n正文\n"
        );
        assert_eq!(without_desktop_note("desktop_note: x"), "desktop_note: x");
    }

    /// 完整的取值与写法矩阵在 `luna-vault` 的 `only_local_means_local` / `a_broken_block_still_counts_as_local`
    /// （那里还核对了桌面严格读取确实失败）；这里钉住网页版会碰到的几种。
    #[test]
    fn only_a_local_compute_marks_a_note_local() {
        assert!(content_local_only(
            "---\nluna:\n  compute: Local\n---\n正文\n"
        ));
        assert!(content_local_only("---\nluna.compute: local\n---\n"));
        assert!(content_local_only(
            "---\ntitle: 会议: 周一\nluna:\n  compute: local\n---\n"
        ));
        assert!(
            content_local_only("---\nluna:\n  compute: local\n"),
            "未闭合"
        );
        assert!(!content_local_only("---\nluna:\n  compute: cloud\n---\n"));
        assert!(
            !content_local_only("---\ntitle: a\n---\ncompute: local\n"),
            "正文不算"
        );
        assert!(!content_local_only("compute: local\n"));
    }

    /// `luna` 块按桌面的类型读不出来（这里是 `schema` 不是数）时，顶层那行 `compute: local` 也算；桌面读得出来
    /// （`luna: ~` 读成缺省值）时不算。
    #[test]
    fn a_luna_block_the_desktop_cannot_read_falls_back_to_the_line_scan() {
        assert!(content_local_only(
            "---\nluna:\n  schema: x\ncompute: local\n---\n"
        ));
        assert!(!content_local_only("---\nluna: ~\ncompute: local\n---\n"));
        assert!(!content_local_only(
            "---\nluna:\n  schema: 1\ncompute: local\n---\n"
        ));
        assert!(!content_local_only("---\ncompute: local\n---\n"));
    }

    #[test]
    fn unknown_evidence_pages_are_left_alone() {
        assert!(relink_allowed(RECORDING));
        assert!(relink_allowed("普通笔记"));
        assert!(!relink_allowed(
            "---\nluna:\n  knowledge:\n    schema: 9\n---\n"
        ));
        assert!(!relink_allowed("---\n: [坏\n---\n<!-- luna:claim:x -->"));
    }
}
