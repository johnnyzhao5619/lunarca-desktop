//! 创建副本（PRD-06-006，笔记库对标轮 V5a）：在原文件旁边复制一份。
//!
//! 命名见 [`luna_sync_core::naming::duplicate_name`]（网页版同一份）。
//!
//! 笔记走 [`Vault::write`]（留快照、进索引），并去掉 `luna.desktop_note`——钉在桌面上的是那一篇，
//! 不是它的副本，照抄会钉出两张一样的便签；附件按字节复制。文件夹不支持。

use std::path::Path;

use crate::vault::Vault;
use crate::{Result, VaultError};
use luna_sync_core::naming::duplicate_name;

impl Vault {
    /// 在原文件旁边复制一份，返回副本的库相对路径。
    ///
    /// # Errors
    /// 原文件不存在、是文件夹或读写失败。
    pub fn duplicate(&self, rel: &str, suffix: &str) -> Result<String> {
        let rel = crate::vault::normalize_rel(rel);
        let source = self.root().join(&rel);
        if !source.is_file() {
            return Err(VaultError::NotFound(rel.into()));
        }
        let target = duplicate_name(&rel, suffix, |candidate| {
            self.root().join(Path::new(candidate)).exists()
        });
        if rel.to_lowercase().ends_with(".md") {
            let content = self.read(&rel)?.content;
            let content = if crate::frontmatter::read_luna(&content)
                .desktop_note
                .is_some()
            {
                let mut meta = crate::frontmatter::read_luna(&content);
                meta.desktop_note = None;
                crate::frontmatter::update_luna(&content, &meta)?
            } else {
                content
            };
            self.write(&target, &content)?;
        } else {
            std::fs::copy(&source, self.root().join(&target))?;
        }
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duplicate_is_indexed_but_not_pinned_to_the_desktop() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault.write("便签.md", "正文\n").unwrap();
        vault
            .set_desktop_note("便签.md", Some(serde_json::from_str("{}").unwrap()))
            .unwrap();
        let copy = vault.duplicate("便签.md", "副本").unwrap();
        assert_eq!(copy, "便签 副本.md");
        assert!(crate::conflicts::conflict_by_name("便签 副本2.md").is_none());
        let content = vault.read(&copy).unwrap().content;
        assert!(content.contains("正文"));
        assert!(crate::frontmatter::read_luna(&content)
            .desktop_note
            .is_none());
        assert!(
            crate::frontmatter::read_luna(&vault.read("便签.md").unwrap().content)
                .desktop_note
                .is_some()
        );
        assert!(vault.duplicate("没有.md", "副本").is_err());
        std::fs::create_dir(dir.path().join("夹")).unwrap();
        assert!(vault.duplicate("夹", "副本").is_err());
    }
}
