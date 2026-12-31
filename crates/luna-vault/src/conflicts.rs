//! 同步盘与 git 留下的冲突副本（TDD-06 §4.1「同步盘痕迹」①；笔记库对标轮 V3b）。
//!
//! 两台设备同时改了同一篇，同步盘不会合并，而是多出一份「副本」；git 合并冲突则把两边的
//! 内容连同 `<<<<<<<` 标记一起写进正文。用户常常根本没发现——副本静静躺在文件夹里，
//! 搜索时出现两篇几乎一样的笔记。
//!
//! 这里只**认出来**：确定性的按文件名（Lunarca 自己的「(说明 日期)」、Syncthing `.sync-conflict-`、
//! Dropbox「conflicted copy」/「冲突副本」）与正文标记（git）；iCloud 的「名字 2.md」可能就是用户自己起的名字，只在
//! 「同目录有原名、两份修改时间相近、内容高度相似」三条同时成立时才算。**不自动合并、不自动
//! 删除**：由用户对比之后选保留哪份（[`Vault::resolve_conflict_copy`]）。

use crate::{DeleteMode, Result, Vault};
use std::path::Path;

/// 冲突副本从哪来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictKind {
    /// Lunarca 自己的同步（桌面与网页版）。
    Lunarca,
    Syncthing,
    Dropbox,
    ICloud,
    /// 正文里有未解决的 git 合并冲突标记（不是另一份文件）。
    GitMarkers,
}

/// 一份冲突副本。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictCopy {
    pub path: String,
    pub kind: ConflictKind,
    /// 它是哪一篇的副本（同目录的原文路径）；git 冲突标记在原文自己身上，为 `None`。
    pub original: Option<String>,
}

/// iCloud 副本与原文的修改时间相差不超过这么久才算「相近」（毫秒）。
const ICLOUD_MTIME_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// iCloud 副本与原文至少这么多行相同才算「高度相似」。
const ICLOUD_SIMILARITY: f64 = 0.5;

/// Lunarca 自己起的副本名里的说明：桌面中英、网页版中英。名字留在库里不随界面语言变，故四种都认。
const OWN_LABELS: [&str; 4] = ["冲突副本", "conflict copy", "冲突 网页", "conflict web"];

/// 括号里是不是「说明 YYYY-MM-DD[ 序号]」（`luna_sync_core::naming::conflict_copy_path` 的写法）。
/// Dropbox 的说明前面带着人名、后面同样跟日期，所以要从头比到尾。
fn is_own_copy(inner: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    OWN_LABELS
        .iter()
        .find_map(|label| inner.strip_prefix(label)?.strip_prefix(' '))
        .is_some_and(|tail| {
            let (date, attempt) = tail.split_once(' ').unwrap_or((tail, "2"));
            let parts: Vec<&str> = date.split('-').collect();
            digits(attempt)
                && parts.iter().all(|part| digits(part))
                && parts.iter().map(|part| part.len()).eq([4, 2, 2])
        })
}

fn split_dir(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(at) => (&path[..=at], &path[at + 1..]),
        None => ("", path),
    }
}

/// 库里 Lunarca 自己留的冲突副本（排好序），附件也算。只看文件名：不打开库、不占库锁；原文已经
/// 不在的不算，`.luna/` 里的也不算——用户看不到它们。
///
/// # Errors
/// 库根读不了。
pub fn own_conflict_copies(root: &Path) -> Result<Vec<String>> {
    let is_copy = |path: &str| {
        let (dir, file) = split_dir(path);
        let (stem, ext) = match file.rfind('.') {
            Some(at) if at > 0 => file.split_at(at),
            _ => (file, ""),
        };
        stem.strip_suffix(')')
            .and_then(|rest| rest.rsplit_once(" ("))
            .is_some_and(|(base, inner)| {
                is_own_copy(inner) && root.join(format!("{dir}{base}{ext}")).is_file()
            })
    };
    Ok(crate::sync_scope_files(root)?
        .into_iter()
        .map(|file| file.rel)
        .filter(|path| !path.starts_with(".luna/") && is_copy(path))
        .collect())
}

/// 按文件名能确定的副本：（来源, 原文路径）。iCloud 的「名字 2.md」只给候选，要再验。
#[must_use]
pub fn conflict_by_name(path: &str) -> Option<(ConflictKind, String)> {
    let (dir, file) = split_dir(path);
    let stem = file.strip_suffix(".md")?;
    if let Some(at) = stem.find(".sync-conflict-") {
        let rest = &stem[at + ".sync-conflict-".len()..];
        if rest.len() >= 15 && rest.as_bytes()[..8].iter().all(u8::is_ascii_digit) {
            return Some((ConflictKind::Syncthing, format!("{dir}{}.md", &stem[..at])));
        }
    }
    if let Some((base, inner)) = stem
        .strip_suffix(')')
        .and_then(|rest| rest.rsplit_once(" ("))
    {
        if is_own_copy(inner) {
            return Some((ConflictKind::Lunarca, format!("{dir}{base}.md")));
        }
    }
    for (open, close) in [(" (", ')'), ("（", '）')] {
        if let Some(at) = stem.rfind(open) {
            let inner = &stem[at + open.len()..];
            if inner.ends_with(close)
                && (inner.contains("conflicted copy") || inner.contains("冲突副本"))
            {
                return Some((
                    ConflictKind::Dropbox,
                    format!("{dir}{}.md", stem[..at].trim_end()),
                ));
            }
        }
    }
    let (base, number) = stem.rsplit_once(' ')?;
    if !base.is_empty()
        && !number.is_empty()
        && number.len() <= 2
        && number.bytes().all(|b| b.is_ascii_digit())
        && number != "0"
        && number != "1"
    {
        return Some((ConflictKind::ICloud, format!("{dir}{base}.md")));
    }
    None
}

/// 正文里有没有完整的一组 git 冲突标记（`<<<<<<<` → `=======` → `>>>>>>>`），代码块里的不算。
#[must_use]
pub fn has_git_conflict_markers(content: &str) -> bool {
    let mut fence: Option<&str> = None;
    let mut stage = 0;
    for line in content.lines() {
        let trimmed = line.trim_start();
        if let Some(open) = fence {
            if trimmed.starts_with(open) {
                fence = None;
            }
            continue;
        }
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fence = Some(&trimmed[..3]);
            continue;
        }
        stage = match stage {
            0 if line.starts_with("<<<<<<< ") || line == "<<<<<<<" => 1,
            1 if line == "=======" => 2,
            2 if line.starts_with(">>>>>>> ") || line == ">>>>>>>" => return true,
            other => other,
        };
    }
    false
}

/// 两份正文有多少比例的行相同（按较长那份算，空行不计）。
fn line_similarity(a: &str, b: &str) -> f64 {
    let lines = |text: &str| -> Vec<String> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let (left, mut right) = (lines(a), lines(b));
    let longest = left.len().max(right.len());
    if longest == 0 {
        return 1.0;
    }
    let mut same = 0usize;
    for line in &left {
        if let Some(at) = right.iter().position(|other| other == line) {
            right.swap_remove(at);
            same += 1;
        }
    }
    same as f64 / longest as f64
}

fn mtime_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    let ms = modified
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_millis();
    i64::try_from(ms).ok()
}

impl Vault {
    /// 这一篇是不是冲突副本（含正文里的 git 冲突标记）。
    pub fn conflict_copy_of(&self, path: &str) -> Result<Option<ConflictCopy>> {
        let abs = self.root().join(path);
        let Ok(content) = std::fs::read_to_string(&abs) else {
            return Ok(None);
        };
        if let Some(copy) = self.named_conflict(path, &abs, &content) {
            return Ok(Some(copy));
        }
        Ok(has_git_conflict_markers(&content).then(|| ConflictCopy {
            path: path.to_owned(),
            kind: ConflictKind::GitMarkers,
            original: None,
        }))
    }

    fn named_conflict(&self, path: &str, abs: &Path, content: &str) -> Option<ConflictCopy> {
        let (kind, original) = conflict_by_name(path)?;
        let original_abs = self.root().join(&original);
        if !original_abs.is_file() {
            return None;
        }
        if kind == ConflictKind::ICloud {
            let close = match (mtime_ms(abs), mtime_ms(&original_abs)) {
                (Some(a), Some(b)) => (a - b).abs() <= ICLOUD_MTIME_WINDOW_MS,
                _ => false,
            };
            let original_content = std::fs::read_to_string(&original_abs).ok()?;
            if !close || line_similarity(content, &original_content) < ICLOUD_SIMILARITY {
                return None;
            }
        }
        Some(ConflictCopy {
            path: path.to_owned(),
            kind,
            original: Some(original),
        })
    }

    /// 库里全部按文件名认得出的冲突副本（文件树打标记用）。git 冲突标记要读正文，不在这里扫——
    /// 那一种在打开笔记时由 [`Vault::conflict_copy_of`] 说。
    pub fn conflict_copies(&self) -> Result<Vec<ConflictCopy>> {
        let mut out = Vec::new();
        for path in self.walk_markdown()? {
            if conflict_by_name(&path).is_none() {
                continue;
            }
            let abs = self.root().join(&path);
            let Ok(content) = std::fs::read_to_string(&abs) else {
                continue;
            };
            if let Some(copy) = self.named_conflict(&path, &abs, &content) {
                out.push(copy);
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// 选保留哪份：`keep_copy` = 用副本替换原文（原文先留一个版本，可从版本历史回滚），
    /// 否则保留原文。两种都把副本移进回收站（可还原）。
    pub fn resolve_conflict_copy(&self, path: &str, keep_copy: bool) -> Result<String> {
        let copy = self
            .conflict_copy_of(path)?
            .filter(|copy| copy.kind != ConflictKind::GitMarkers)
            .ok_or_else(|| crate::VaultError::NotFound(path.into()))?;
        let original = copy.original.unwrap_or_default();
        if keep_copy {
            let content = std::fs::read_to_string(self.root().join(path))?;
            self.write(&original, &content)?;
        }
        self.delete(path, DeleteMode::VaultTrash)?;
        Ok(original)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同步自己留的副本：附件也算；原文不在了、别家的副本、录音边车都不算。
    #[test]
    fn own_copies_include_attachments_and_need_their_original() {
        let dir = tempfile::tempdir().unwrap();
        for path in [
            "a/图.png",
            "a/图 (冲突副本 2026-10-09).png",
            "周报.md",
            "周报 (conflict copy 2026-10-09 2).md",
            "周报 (Pat's conflicted copy 2026-10-09).md",
            "孤 (冲突副本 2026-10-09).pdf",
            ".luna/sidecars/x.json",
            ".luna/sidecars/x (冲突副本 2026-10-09).json",
        ] {
            let abs = dir.path().join(path);
            std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
            std::fs::write(abs, b"x").unwrap();
        }
        assert_eq!(
            own_conflict_copies(dir.path()).unwrap(),
            [
                "a/图 (冲突副本 2026-10-09).png",
                "周报 (conflict copy 2026-10-09 2).md"
            ]
        );
    }

    #[test]
    fn names_from_each_sync_tool_point_back_to_the_original() {
        assert_eq!(
            conflict_by_name("周报.sync-conflict-20261005-101010-ABCDEF7.md"),
            Some((ConflictKind::Syncthing, "周报.md".into()))
        );
        assert_eq!(
            conflict_by_name("项目/周报 (Pat's conflicted copy 2026-10-05).md"),
            Some((ConflictKind::Dropbox, "项目/周报.md".into()))
        );
        assert_eq!(
            conflict_by_name("周报（小王的冲突副本 2026-10-05）.md"),
            Some((ConflictKind::Dropbox, "周报.md".into()))
        );
        assert_eq!(
            conflict_by_name("项目/周报 2.md"),
            Some((ConflictKind::ICloud, "项目/周报.md".into()))
        );
        assert_eq!(conflict_by_name("周报.md"), None);
        assert_eq!(
            conflict_by_name("Chapter 1.md"),
            None,
            "「第 1 章」不是副本"
        );
        assert_eq!(
            conflict_by_name("图.sync-conflict-20261005-101010-A.png"),
            None
        );
    }

    /// 桌面与网页两端、中英两种界面起的副本名（`luna_sync_core::naming::conflict_copy_path`）都认得出，
    /// 说明文字直接从两端的文案文件里取：哪一处改了字，这里就红。
    #[test]
    fn copies_lunarca_itself_leaves_behind_are_recognised() {
        let desktop = |ftl: &'static str| {
            ftl.lines()
                .find_map(|line| line.strip_prefix("sync-conflict_copy_label = "))
                .unwrap()
        };
        let web = |json: &'static str| {
            json.lines()
                .find_map(|line| line.trim().strip_prefix("\"conflictLabel\": \""))
                .and_then(|rest| rest.split('"').next())
                .unwrap()
        };
        for label in [
            desktop(include_str!("../../../src-tauri/resources/i18n/zh-CN.ftl")),
            desktop(include_str!("../../../src-tauri/resources/i18n/en-US.ftl")),
            web(include_str!(
                "../../../apps/web/src/i18n/locales/zh-CN/web.json"
            )),
            web(include_str!(
                "../../../apps/web/src/i18n/locales/en-US/web.json"
            )),
        ] {
            for tail in ["2026-10-05", "2026-10-05 2"] {
                assert_eq!(
                    conflict_by_name(&format!("项目/周报 ({label} {tail}).md")),
                    Some((ConflictKind::Lunarca, "项目/周报.md".into())),
                    "{label} {tail}"
                );
            }
        }
        // 副本的副本指回那份副本；括号里不是「说明 日期」的是用户自己起的名字。
        assert_eq!(
            conflict_by_name("周报 (冲突副本 2026-10-05) (冲突 网页 2026-10-06).md"),
            Some((
                ConflictKind::Lunarca,
                "周报 (冲突副本 2026-10-05).md".into()
            ))
        );
        assert_eq!(conflict_by_name("排期 (冲突 网页 改版).md"), None);
        assert_eq!(
            conflict_by_name("排期 (conflict web 2026-10-05 终版).md"),
            None
        );
    }

    #[test]
    fn git_markers_need_the_full_sequence_outside_code() {
        assert!(has_git_conflict_markers(
            "a\n<<<<<<< HEAD\n我的\n=======\n他的\n>>>>>>> main\nb"
        ));
        assert!(!has_git_conflict_markers("<<<<<<< HEAD\n只有开头"));
        assert!(!has_git_conflict_markers(
            "```\n<<<<<<< HEAD\nx\n=======\ny\n>>>>>>> main\n```"
        ));
    }

    /// 「名字 2.md」只有在原文就在旁边、内容几乎一样时才算 iCloud 副本；用户真的起名叫
    /// 「第 2 版」而内容不同的，不能被标成副本。
    #[test]
    fn an_icloud_duplicate_needs_a_similar_original_next_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault
            .write("周报.md", "# 周报\n\n本周进度\n下周计划\n风险")
            .unwrap();
        vault
            .write("周报 2.md", "# 周报\n\n本周进度\n下周计划\n风险\n补一句")
            .unwrap();
        vault.write("方案 2.md", "完全不同的另一份方案").unwrap();
        vault.write("方案.md", "# 方案\n\n第一版内容").unwrap();
        vault.write("孤单 2.md", "旁边没有原文").unwrap();
        let found: Vec<String> = vault
            .conflict_copies()
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        assert_eq!(found, vec!["周报 2.md".to_owned()]);
    }

    #[test]
    fn keeping_the_copy_replaces_the_original_with_a_version_to_roll_back_to() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let vault = Vault::open(root).unwrap();
        vault.write("周报.md", "原文").unwrap();
        vault
            .write("周报.sync-conflict-20261005-101010-ABCDEF7.md", "副本")
            .unwrap();
        let copy = "周报.sync-conflict-20261005-101010-ABCDEF7.md";
        assert_eq!(
            vault.conflict_copy_of(copy).unwrap().map(|c| c.kind),
            Some(ConflictKind::Syncthing)
        );
        let original = vault.resolve_conflict_copy(copy, true).unwrap();
        assert_eq!(original, "周报.md");
        assert_eq!(
            std::fs::read_to_string(root.join("周报.md")).unwrap(),
            "副本"
        );
        assert!(!root.join(copy).exists());
        assert!(!vault.snapshots("周报.md").is_empty(), "原文留了版本");
    }

    #[test]
    fn keeping_the_original_only_moves_the_copy_away() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let vault = Vault::open(root).unwrap();
        vault.write("周报.md", "原文").unwrap();
        vault
            .write("周报 (Pat's conflicted copy 2026-10-05).md", "副本")
            .unwrap();
        vault
            .resolve_conflict_copy("周报 (Pat's conflicted copy 2026-10-05).md", false)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(root.join("周报.md")).unwrap(),
            "原文"
        );
        assert!(!root
            .join("周报 (Pat's conflicted copy 2026-10-05).md")
            .exists());
    }
}
