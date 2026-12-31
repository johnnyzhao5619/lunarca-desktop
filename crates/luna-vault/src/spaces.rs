//! 库内空间（PRD-06-066、ADR-195）：用户指定的顶层文件夹，把「工作」「个人」的内容分开放。
//!
//! 归属只看路径的第一级文件夹，笔记里不写标记；名单存于 `.luna/spaces.json`（meta store），
//! 改名、移动、撤销时与书签一起改写路径（`Vault::remap_path_lists`）。读取时只认此刻还在库顶层的，
//! 于是移进别的文件夹或删掉就不再是空间，撤销或还原后自己恢复。

use luna_sync_core::path::nfc;

use crate::vault::Vault;
use crate::{Result, VaultError};

pub(crate) const SPACES_META: &str = "spaces";
/// 只照资料答的空间（ADR-199）；同一种名单，只认此刻还是空间的。
pub(crate) const STRICT_META: &str = "strict_spaces";

/// `rel` 属于哪个空间：第一级文件夹整段相等才算（`工作2/` 不属于「工作」）。
#[must_use]
pub fn space_of<'a>(spaces: &'a [String], rel: &str) -> Option<&'a str> {
    let top = nfc(rel.split('/').next()?);
    spaces
        .iter()
        .map(String::as_str)
        .find(|space| nfc(space) == top)
}

/// 出处在另一个空间里。没有出处、出处不在任何空间的（对话记录就是）判不出归属，不算（ADR-195 ⑦）。
#[must_use]
pub fn is_from_elsewhere(spaces: &[String], source: Option<&str>, here: &str) -> bool {
    source
        .and_then(|source| space_of(spaces, source))
        .is_some_and(|home| home != here)
}

/// 两个出处分属两个空间；有一个判不出归属就不算。
#[must_use]
pub fn in_different_spaces(spaces: &[String], a: Option<&str>, b: Option<&str>) -> bool {
    b.and_then(|b| space_of(spaces, b))
        .is_some_and(|here| is_from_elsewhere(spaces, a, here))
}

/// 「不采用」的主题建议：裸标签管整个库（没分空间时记下的），`工作/#项目` 只管那个空间，
/// `/#项目` 只管不在任何空间的那一组。
#[must_use]
pub fn is_topic_ignored(ignored: &[String], tag: &str, space: Option<&str>) -> bool {
    ignored.iter().any(|entry| match entry.split_once("/#") {
        Some((folder, of)) => {
            nfc(folder) == nfc(space.unwrap_or_default()) && of.eq_ignore_ascii_case(tag)
        }
        None => entry.eq_ignore_ascii_case(tag),
    })
}

impl Vault {
    /// 此刻的空间（按指定的先后），名字照文件夹在磁盘上的写法：笔记路径都从那里来，检索按路径开头比对。
    ///
    /// # Errors
    /// 名单文件损坏或读不了。
    pub fn spaces(&self) -> Result<Vec<String>> {
        let listed = crate::meta::read_meta::<String>(self.root(), SPACES_META)?;
        if listed.is_empty() {
            return Ok(listed);
        }
        let on_disk: Vec<String> = std::fs::read_dir(self.root())?
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .filter(|name| self.is_top_level_folder(name))
            .collect();
        Ok(listed
            .iter()
            .filter_map(|folder| {
                on_disk
                    .iter()
                    .find(|name| nfc(name) == nfc(folder))
                    .cloned()
            })
            .collect())
    }

    /// 指定 / 取消一个空间，返回更新后的名单（同 [`Self::spaces`]）。不动任何文件。
    ///
    /// # Errors
    /// 要指定的不是此刻存在的顶层文件夹，或写入失败。
    pub fn set_space(&self, folder: &str, on: bool) -> Result<Vec<String>> {
        let folder = Self::validate_scope_folder(folder)?;
        if on && !self.is_top_level_folder(&folder) {
            return Err(VaultError::NotFound(folder.into()));
        }
        let mut spaces = self.spaces()?;
        if !on {
            self.set_strict_space(&folder, false)?;
            spaces.retain(|space| space != &folder);
        } else if !spaces.contains(&folder) {
            spaces.push(folder);
        }
        crate::meta::write_meta(self.root(), SPACES_META, &spaces)?;
        Ok(spaces)
    }

    /// 只照资料答的空间（ADR-199）。
    ///
    /// # Errors
    /// 名单文件损坏或读不了。
    pub fn strict_spaces(&self) -> Result<Vec<String>> {
        let listed: Vec<String> = crate::meta::read_meta(self.root(), STRICT_META)?;
        if listed.is_empty() {
            return Ok(listed);
        }
        let mut spaces = self.spaces()?;
        spaces.retain(|space| listed.iter().any(|strict| nfc(strict) == nfc(space)));
        Ok(spaces)
    }

    /// 打开 / 关掉一个空间的「只照资料答」。
    ///
    /// # Errors
    /// 要打开的不是空间，或写入失败。
    pub fn set_strict_space(&self, space: &str, on: bool) -> Result<()> {
        if on && !self.spaces()?.iter().any(|existing| existing == space) {
            return Err(VaultError::NotFound(space.into()));
        }
        let mut strict = self.strict_spaces()?;
        let had = strict.iter().any(|existing| existing == space);
        if had == on {
            return Ok(());
        }
        if on {
            strict.push(space.to_owned());
        } else {
            strict.retain(|existing| existing != space);
        }
        crate::meta::write_meta(self.root(), STRICT_META, &strict)
    }

    /// 库里一个看得见的文件都没有（空文件夹、隐藏文件不算）；碰到第一个就停。
    #[must_use]
    pub fn has_no_files(&self) -> bool {
        fn none_in(dir: &std::path::Path) -> bool {
            std::fs::read_dir(dir).is_ok_and(|entries| {
                entries.flatten().all(|entry| {
                    entry.file_name().to_string_lossy().starts_with('.')
                        || (entry.file_type().is_ok_and(|kind| kind.is_dir())
                            && none_in(&entry.path()))
                })
            })
        }
        none_in(self.root())
    }

    /// `paths` 里与 `page` 同在一处的：同一个空间，或都不在任何空间（ADR-195 ⑧）。
    pub(crate) fn sharing_space_with(
        &self,
        page: &str,
        mut paths: Vec<String>,
    ) -> Result<Vec<String>> {
        let spaces = self.spaces()?;
        let home = space_of(&spaces, page);
        paths.retain(|path| space_of(&spaces, path) == home);
        Ok(paths)
    }

    fn is_top_level_folder(&self, folder: &str) -> bool {
        !folder.contains('/') && !folder.starts_with('.') && self.root().join(folder).is_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NoteType, Query, RetrieveOptions};

    fn vault_with(folders: &[&str]) -> (tempfile::TempDir, Vault) {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        for folder in folders {
            vault.write(&format!("{folder}/a.md"), "正文\n").unwrap();
        }
        (dir, vault)
    }

    #[test]
    fn membership_is_the_first_folder_as_a_whole_name() {
        let spaces = vec!["工作".to_owned(), "a_b".to_owned(), "caf\u{e9}".to_owned()];
        assert_eq!(space_of(&spaces, "工作/Recordings/x.md"), Some("工作"));
        assert_eq!(space_of(&spaces, "工作"), Some("工作"));
        for outside in ["工作2/x.md", "axb/x.md", "个人/工作/x.md", "x.md", ""] {
            assert_eq!(space_of(&spaces, outside), None, "{outside}");
        }
        // 同一个名字的两种写法（组合 / 分解）是同一个文件夹。
        assert_eq!(space_of(&spaces, "cafe\u{301}/x.md"), Some("caf\u{e9}"));
    }

    /// 清单只列一个空间时，同一份条件在整个库还有几条没列也数得出来；名字相近的文件夹不混。
    #[test]
    fn a_list_limited_to_one_space_says_how_many_it_leaves_out() {
        let (_dir, vault) = vault_with(&["工作", "个人"]);
        for rel in [
            "工作/Recordings/会.md",
            "工作/子/a_b.md",
            "工作2/会.md",
            "个人/Recordings/会.md",
            "Recordings/会.md",
        ] {
            vault
                .create(rel, NoteType::Recording, &crate::TemplateVars::default())
                .unwrap();
        }
        let list = |space: Option<&str>| {
            let query = Query {
                note_types: vec![NoteType::Recording],
                space: space.map(str::to_owned),
                page: Some(crate::ListPage::default()),
                ..Default::default()
            };
            let mut paths: Vec<_> = vault
                .search(&query)
                .unwrap()
                .into_iter()
                .map(|hit| hit.path)
                .collect();
            paths.sort();
            (paths, vault.count_outside_space(&query).unwrap())
        };
        assert_eq!(
            list(Some("工作")),
            (
                vec!["工作/Recordings/会.md".into(), "工作/子/a_b.md".into()],
                3
            )
        );
        assert_eq!(
            list(Some("没有录音")),
            (vec![], 5),
            "一条都没有也说得出别处有几条"
        );
        let (all, outside) = list(None);
        assert_eq!((all.len(), outside), (5, 0));
    }

    #[test]
    fn only_existing_top_level_folders_can_be_spaces() {
        let (_dir, vault) = vault_with(&["工作/子", "个人"]);
        assert!(vault.spaces().unwrap().is_empty(), "没指定过就没有空间");
        vault.set_space("工作", true).unwrap();
        vault.set_space("工作", true).unwrap();
        assert_eq!(vault.set_space("个人/", true).unwrap(), ["工作", "个人"]);
        for refused in ["工作/子", "没有", "个人/a.md", ".luna", "", "../外面"] {
            assert!(vault.set_space(refused, true).is_err(), "{refused}");
        }
        assert_eq!(vault.set_space("工作", false).unwrap(), ["个人"]);
        assert!(vault.root().join("工作/子/a.md").is_file(), "取消不动文件");
    }

    #[test]
    fn spaces_follow_renames_and_come_back_after_an_undo() {
        let (_dir, vault) = vault_with(&["工作", "个人", "归档"]);
        vault.set_space("工作", true).unwrap();
        vault.set_space("个人", true).unwrap();
        vault.move_("工作", "公司").unwrap();
        assert_eq!(vault.spaces().unwrap(), ["公司", "个人"]);
        // 移进别的文件夹就不是顶层了；移回来又是。
        vault.move_("个人", "归档/个人").unwrap();
        assert_eq!(vault.spaces().unwrap(), ["公司"]);
        vault.move_("归档/个人", "个人").unwrap();
        assert_eq!(vault.spaces().unwrap(), ["公司", "个人"]);
    }

    fn ask(vault: &Vault, question: &str, options: RetrieveOptions) -> crate::Retrieval {
        vault.retrieve(question, &options).unwrap()
    }

    fn within(space: &str) -> RetrieveOptions {
        RetrieveOptions {
            space: Some(space.to_owned()),
            memory: true,
            ..RetrieveOptions::default()
        }
    }

    fn paths(found: &crate::Retrieval) -> Vec<&str> {
        found.passages.iter().map(|p| p.path.as_str()).collect()
    }

    fn text(found: &crate::Retrieval) -> String {
        let texts: Vec<&str> = found.passages.iter().map(|p| p.text.as_str()).collect();
        texts.join("\n")
    }

    fn hit(path: &str, score: f32) -> crate::SemanticHit {
        crate::SemanticHit {
            path: path.to_owned(),
            chunk_seq: 0,
            line_start: 1,
            score,
        }
    }

    /// 名字只差一点的、带通配符的、大小写不同的文件夹，以及别处的同名子文件夹，都不算这个空间。
    #[test]
    fn a_question_stays_in_its_space_and_out_of_look_alike_folders() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let folders = [
            "工作",
            "工作2",
            "a_b",
            "axb",
            "50%",
            "50x",
            "It's",
            "我的 空间",
        ];
        for folder in folders {
            for at in [folder.to_owned(), format!("归档/{folder}")] {
                let body = "# 会议\n\n年度预算审批流程由各部门负责人确认。\n";
                vault.write(&format!("{at}/会议.md"), body).unwrap();
            }
        }
        for folder in folders {
            // 三字以上走全文索引，两字走逐篇比对，两条路都要限住。
            for question in ["年度预算审批流程", "预算"] {
                let found = ask(&vault, question, within(folder));
                assert_eq!(paths(&found), [format!("{folder}/会议.md")], "{question}");
                assert_eq!(found.scanned, 1, "别的空间没读过，也不报读过");
            }
        }
    }

    /// 先限定空间再取候选：别的空间里再多更相关的，也占不掉这里的名额。
    #[test]
    fn a_crowded_neighbour_does_not_push_out_the_answer() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault
            .write("个人/装修.md", "# 装修\n\n厨房改造预算最后定为三万二。\n")
            .unwrap();
        for i in 0..=crate::retrieve::MAX_CANDIDATES {
            let body = format!("# 改造预算 {i}\n\n改造预算、改造预算，第 {i} 版。\n");
            vault.write(&format!("工作/预算{i}.md"), &body).unwrap();
        }
        for question in ["厨房改造预算是多少", "预算"] {
            let found = ask(&vault, question, within("个人"));
            assert_eq!(paths(&found), ["个人/装修.md"], "{question}");
            assert!(!found.truncated);
        }
    }

    /// 不经关键词候选进来的几条路：语义命中、知识地图与主题页的扩展、主题页引的原句、「人与项目」。
    #[test]
    fn every_other_way_in_respects_the_space() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        vault
            .write("工作/会.md", "# 会\n\n北极星项目的负责人换成了林岚。\n")
            .unwrap();
        vault
            .write("个人/家.md", "# 家\n\n北极星项目的门票在抽屉里。\n")
            .unwrap();
        let entry = |id: char, text: &str, source: &str| {
            format!(
                "<!-- luna:claim:019d1a08-7cf3-72d7-90fa-382ef03524a{id} -->\n- {text}（[来源]({source})）\n<!-- /luna:claim -->\n"
            )
        };
        let about = format!(
            "---\nluna:\n  memory: true\n---\n## 人与项目\n- 北极星项目周会在周三\n{}{}{}",
            entry('d', "北极星项目负责人是林岚", "工作/会.md"),
            entry('e', "北极星项目门票在抽屉", "个人/家.md"),
            entry('f', "北极星项目预算由我批", "Chats/聊.md"),
        );
        vault.write("关于我.md", &about).unwrap();
        // 「个人」里的主题页引了「工作」里的一句原话。
        let hash = vault.body_fingerprint("工作/会.md").unwrap();
        let sources = [crate::ClaimSource {
            path: "工作/会.md",
            title: "会",
            source_hash: &hash,
            locator: crate::EvidenceLocator {
                heading_path: vec!["会".into()],
                quote: "负责人换成了林岚".into(),
                context: String::new(),
                line_hint: Some(3),
                time_start_ms: None,
                time_end_ms: None,
            },
            complete_input: true,
        }];
        let claim = crate::NewClaim {
            id: uuid::Uuid::now_v7(),
            text: "北极星项目换过负责人",
            kind: crate::ClaimKind::Synthesis,
            sources: &sources,
        };
        let topic = "个人/北极星.md";
        let scope = crate::TopicScope::from_tag("北极星");
        let page = vault
            .scoped_topic_content(topic, Some("北极星"), scope, &[claim])
            .unwrap();
        vault.publish_scoped_topic(topic, &page).unwrap();
        // 「工作」里的地图指着「个人」里的主题页。
        let map = vault.knowledge_map_body("工作/地图.md", true).unwrap();
        vault.write_knowledge_map("工作/地图.md", &map).unwrap();

        for space in ["工作", "个人"] {
            vault.set_space(space, true).unwrap();
        }

        let question = "北极星项目负责人是谁";
        let everywhere = RetrieveOptions {
            memory: true,
            ..RetrieveOptions::default()
        };
        let whole = text(&ask(&vault, question, everywhere));
        for part in [
            "会：负责人换成了林岚",
            "门票在抽屉",
            "负责人是林岚",
            "由我批",
        ] {
            assert!(whole.contains(part), "不分空间时都在：{part}\n{whole}");
        }

        let semantic = vec![
            hit("个人/家.md", 0.9),
            hit("工作/地图.md", 0.9),
            hit("工作/会.md", 0.8),
        ];
        for hits in [Vec::new(), semantic] {
            let work = ask(
                &vault,
                question,
                RetrieveOptions {
                    semantic: hits.clone(),
                    ..within("工作")
                },
            );
            // 出处在别的空间的条目不带；没有出处、出处不在任何空间的照带。
            let mut found = paths(&work);
            found.sort_unstable();
            assert_eq!(found, ["关于我.md", "工作/会.md"], "{hits:?}");
            let said = text(&work);
            assert!(!said.contains("门票"), "{said}");
            for kept in ["周会在周三", "负责人是林岚", "由我批"] {
                assert!(said.contains(kept), "{kept}：{said}");
            }

            let home = ask(
                &vault,
                question,
                RetrieveOptions {
                    semantic: hits,
                    ..within("个人")
                },
            );
            assert!(paths(&home).contains(&topic), "{:?}", paths(&home));
            assert!(!paths(&home).contains(&"工作/会.md"));
            assert!(!text(&home).contains("林岚"), "{}", text(&home));
            assert!(home.passages.iter().all(|p| p.quoted.is_empty()));
        }
    }

    /// 追问认「正在聊的地方」时也只在这个空间里认；对话里点过名的别处笔记照样参与，它的邻居不跟着来。
    #[test]
    fn follow_ups_keep_to_the_space_and_to_what_was_pointed_at() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        for (path, body) in [
            ("工作/青苔/立项.md", "总预算 48 万，设计 8 万。\n"),
            ("工作/咖啡角/计划.md", "总预算 26 万，十二月开业。\n"),
            ("个人/青苔/养护.md", "青苔缸总预算 300 元。\n"),
            ("个人/体检.md", "血压 118/76，总预算没有。\n"),
            ("个人/体检 去年.md", "血压 125/80。\n"),
        ] {
            vault.write(path, body).unwrap();
        }
        let follow = RetrieveOptions {
            earlier: vec!["青苔的进度怎么样".into()],
            ..within("工作")
        };
        let found = ask(&vault, "总预算是多少？", follow);
        assert_eq!(paths(&found), ["工作/青苔/立项.md"]);

        // 上一问提到的名字正好是另一个空间里某一篇的标题：不算点过它。
        let follow = RetrieveOptions {
            earlier: vec!["体检安排好了吗".into()],
            ..within("工作")
        };
        let found = ask(&vault, "血压是多少？", follow);
        assert!(found.passages.is_empty(), "{:?}", paths(&found));

        vault
            .write(
                "关于我.md",
                "---\nluna:\n  memory: true\n---\n## 偏好\n- 血压用中文记\n",
            )
            .unwrap();
        let pointed = RetrieveOptions {
            // 材料里可能有记忆条目：带上它的路径也不把整页当笔记。
            carried: vec!["个人/体检.md".into(), "关于我.md".into()],
            semantic: vec![hit("个人/体检 去年.md", 0.9), hit("个人/体检.md", 0.9)],
            ..within("工作")
        };
        let found = ask(&vault, "血压是多少？", pointed);
        assert_eq!(paths(&found), ["个人/体检.md"]);
    }

    /// 文件夹名在磁盘上与名单里是同一个字的两种写法（组合 / 分解）时，仍是同一个空间。
    #[test]
    fn a_space_is_reported_the_way_the_folder_is_spelled_on_disk() {
        let (_dir, vault) = vault_with(&["cafe\u{301}"]);
        let spelled = |name: &str| {
            crate::meta::write_meta(vault.root(), SPACES_META, &[name.to_owned()]).unwrap();
            vault.spaces().unwrap()
        };
        let on_disk = std::fs::read_dir(vault.root())
            .unwrap()
            .filter_map(|entry| entry.unwrap().file_name().into_string().ok())
            .find(|name| nfc(name) == "caf\u{e9}")
            .unwrap();
        for name in ["cafe\u{301}", "caf\u{e9}"] {
            assert_eq!(spelled(name), std::slice::from_ref(&on_disk));
        }
        let found = ask(&vault, "正文", within(&vault.spaces().unwrap()[0]));
        assert_eq!(found.passages.len(), 1);
    }

    /// 「只照资料答」是空间的属性：跟着文件夹改名，取消空间就一并去掉，不是空间的设不上。
    #[test]
    fn a_strict_space_follows_its_folder_and_ends_with_the_space() {
        let (_dir, vault) = vault_with(&["工作", "个人"]);
        vault.set_space("工作", true).unwrap();
        vault.set_space("个人", true).unwrap();
        assert!(vault.strict_spaces().unwrap().is_empty());
        assert!(vault.set_strict_space("没有这个", true).is_err());
        vault.set_strict_space("工作", true).unwrap();
        vault.set_strict_space("工作", true).unwrap();
        assert_eq!(vault.strict_spaces().unwrap(), ["工作"]);

        vault.move_("工作", "公司").unwrap();
        assert_eq!(vault.strict_spaces().unwrap(), ["公司"]);

        vault.set_space("公司", false).unwrap();
        vault.set_space("公司", true).unwrap();
        assert!(
            vault.strict_spaces().unwrap().is_empty(),
            "重新设为空间不会自己打开"
        );

        vault.set_strict_space("个人", true).unwrap();
        vault.set_strict_space("个人", false).unwrap();
        assert!(vault.strict_spaces().unwrap().is_empty());
    }

    fn tagged(vault: &Vault, folder: &str, tag: &str, count: usize) {
        for i in 1..=count {
            let body = format!("---\ntags: [{tag}]\n---\n# {tag} {i}\n\n{folder}的第 {i} 条。\n");
            let name = tag.replace('/', "-");
            vault
                .write(&format!("{folder}/{folder}{name}{i}.md"), &body)
                .unwrap();
        }
    }

    /// 「空间 篇数」清单，方便逐条对照；顺便核对每条建议里的笔记都在它说的那个空间。
    fn suggested(vault: &Vault, tag: &str) -> Vec<(Option<String>, u32)> {
        let spaces = vault.spaces().unwrap();
        let ignored = vault.topic_suggestion_ignores().unwrap();
        let mut found: Vec<_> = vault
            .topic_suggestions(&ignored)
            .unwrap()
            .into_iter()
            .filter(|s| s.tag == tag)
            .map(|s| {
                for note in &s.notes {
                    assert_eq!(space_of(&spaces, note), s.space.as_deref(), "{note}");
                }
                (s.space, s.note_count)
            })
            .collect();
        found.sort();
        found
    }

    fn at(space: &str) -> Option<String> {
        Some(space.to_owned())
    }

    /// 够不够建一页按空间分别数；一个空间建了页，另一个空间照样建议。
    #[test]
    fn topics_are_suggested_for_each_space_on_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        tagged(&vault, "工作", "项目", 14);
        tagged(&vault, "个人", "项目", 3);
        tagged(&vault, "资料", "项目", 2);
        assert_eq!(
            suggested(&vault, "项目"),
            [(None, 19)],
            "没分空间时整个库一起数"
        );
        for space in ["工作", "个人"] {
            vault.set_space(space, true).unwrap();
        }
        assert_eq!(
            suggested(&vault, "项目"),
            [(at("个人"), 3), (at("工作"), 14)]
        );
        tagged(&vault, "资料", "项目", 3);
        assert_eq!(
            suggested(&vault, "项目"),
            [(None, 3), (at("个人"), 3), (at("工作"), 14)],
            "不在任何空间的那几篇也自成一组"
        );
        assert_eq!(
            vault
                .tag_knowledge_notes("项目", Some("工作"))
                .unwrap()
                .len(),
            12,
            "清单照旧截断，先分空间再截"
        );
        assert_eq!(vault.tag_knowledge_notes("项目", None).unwrap().len(), 3);

        let page = "工作/Knowledge/项目.md";
        vault.write_topic(page, "# 项目\n", Some("项目")).unwrap();
        assert_eq!(suggested(&vault, "项目"), [(None, 3), (at("个人"), 3)]);
        let of = |space| vault.topic_page_for_tag("项目", space).unwrap();
        assert_eq!(of(Some("工作")).as_deref(), Some(page));
        assert_eq!(of(Some("个人")), None);
        assert_eq!(of(None), None);

        // 声明范围收进来的标签也只算本空间的。
        tagged(&vault, "工作", "项目/甲", 3);
        tagged(&vault, "个人", "项目/甲", 3);
        let group = "个人/项目群.md";
        let mut scope = crate::TopicScope::from_tag("项目群");
        scope.includes.push("项目/甲".into());
        publish(&vault, group, "个人/个人项目1.md", "个人的第 1 条", scope);
        assert_eq!(suggested(&vault, "项目/甲"), [(at("工作"), 3)]);
        let covered = |space| vault.topic_page_for_tag("项目/甲", space).unwrap();
        assert_eq!(covered(Some("个人")).as_deref(), Some(group));
        assert_eq!(covered(Some("工作")), None);
    }

    /// 发布一页证据格式主题页，引 `source` 里的一句原话。
    fn publish(vault: &Vault, page: &str, source: &str, quote: &str, scope: crate::TopicScope) {
        let hash = vault.body_fingerprint(source).unwrap();
        let sources = [crate::ClaimSource {
            path: source,
            title: "来源",
            source_hash: &hash,
            locator: crate::EvidenceLocator {
                heading_path: Vec::new(),
                quote: quote.into(),
                context: String::new(),
                line_hint: None,
                time_start_ms: None,
                time_end_ms: None,
            },
            complete_input: true,
        }];
        let claim = crate::NewClaim {
            id: uuid::Uuid::now_v7(),
            text: quote,
            kind: crate::ClaimKind::Synthesis,
            sources: &sources,
        };
        let tag = scope.includes[0].clone();
        let content = vault
            .scoped_topic_content(page, Some(&tag), scope, &[claim])
            .unwrap();
        vault.publish_scoped_topic(page, &content).unwrap();
    }

    /// 「不采用」只管那一个空间，跟着文件夹改名走；没分空间时按下的仍管整个库。
    #[test]
    fn turning_a_topic_down_stays_in_its_space() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        for folder in ["工作", "个人", "资料"] {
            tagged(&vault, folder, "项目", 3);
            tagged(&vault, folder, "工作/周会", 3);
        }
        vault.ignore_topic_suggestion("工作/周会", None).unwrap();
        assert_eq!(vault.topic_suggestion_ignores().unwrap(), ["工作/周会"]);
        for space in ["工作", "个人"] {
            vault.set_space(space, true).unwrap();
        }
        assert!(
            suggested(&vault, "工作/周会").is_empty(),
            "以前关掉的管整个库"
        );

        vault.ignore_topic_suggestion("项目", Some("工作")).unwrap();
        vault.ignore_topic_suggestion("项目", Some("工作")).unwrap();
        assert_eq!(suggested(&vault, "项目"), [(None, 3), (at("个人"), 3)]);
        vault.ignore_topic_suggestion("项目", None).unwrap();
        assert_eq!(suggested(&vault, "项目"), [(at("个人"), 3)]);
        assert_eq!(vault.topic_suggestion_ignores().unwrap().len(), 3);

        vault.move_("工作", "公司").unwrap();
        assert_eq!(suggested(&vault, "项目"), [(at("个人"), 3)], "改名后仍安静");
        assert!(
            suggested(&vault, "工作/周会").is_empty(),
            "标签不是路径，文件夹改名不能把它改掉"
        );
    }

    /// 主题页、知识地图只收自己那个空间的；库顶层的只收不在任何空间的。
    #[test]
    fn a_page_takes_in_only_what_shares_its_space() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        let folders = ["工作", "个人", "资料"];
        for folder in folders {
            tagged(&vault, folder, "项目", 3);
            let quick =
                "---\ntags: [项目]\nluna:\n  schema: 1\n  type: quick-note\n---\n随手一句。\n";
            vault.write(&format!("{folder}/速记.md"), quick).unwrap();
            let talk = "---\ntags: [项目]\nluna:\n  schema: 1\n  type: recording\n  transcript_authoritative: true\n---\n\
                        <!-- luna:transcript -->\n[00:00:01.000] 说了一句。\n<!-- /luna:transcript -->\n";
            vault.write(&format!("{folder}/录音.md"), talk).unwrap();
            publish(
                &vault,
                &format!("{folder}/项目主题.md"),
                &format!("{folder}/{folder}项目1.md"),
                &format!("{folder}的第 1 条"),
                crate::TopicScope::from_tag("项目"),
            );
            let old = format!("{folder}/旧主题.md");
            vault
                .write_topic(&old, "# 旧主题\n\n旧页。\n", Some("项目"))
                .unwrap();
        }
        let candidates = |page: &str| {
            let content = vault.read(page).unwrap().content;
            let mut all = vault.topic_ingest_pending_of(page, &content).unwrap();
            all.extend(
                vault
                    .topic_transcript_candidates_of(page, &content)
                    .unwrap(),
            );
            all.extend(
                vault
                    .topic_quick_note_candidates_of(page, &content)
                    .unwrap(),
            );
            all
        };
        // 没分空间：三个文件夹里的都是候选（证据页减去已引用的那一篇，旧页不收速记）。
        assert_eq!(candidates("工作/项目主题.md").len(), 8 + 3 + 3);
        assert_eq!(candidates("工作/旧主题.md").len(), 9 + 3);
        let map = |rel: &str| vault.knowledge_map_body(rel, true).unwrap();
        assert!(
            map("工作/地图.md").contains("个人/"),
            "{}",
            map("工作/地图.md")
        );

        for space in ["工作", "个人"] {
            vault.set_space(space, true).unwrap();
        }
        for folder in folders {
            for (page, notes) in [("项目主题", 2), ("旧主题", 3)] {
                let page = format!("{folder}/{page}.md");
                let found = candidates(&page);
                let here = format!("{folder}/");
                assert!(
                    found.iter().all(|path| path.starts_with(&here)),
                    "{page}：{found:?}"
                );
                let others = if notes == 2 { 2 } else { 1 };
                assert_eq!(found.len(), notes + others, "{page}：{found:?}");
            }
            let body = map(&format!("{folder}/地图.md"));
            assert!(
                body.contains("项目主题.md") && body.contains("旧主题.md"),
                "{body}"
            );
            assert!(!body.contains("../"), "别处的页不列：{body}");
        }
        assert!(
            map("地图.md").contains("资料/项目主题.md"),
            "库顶层与没分空间的文件夹同在一处"
        );

        // 引用过的来源移去别的空间、正文又改了：不再当新版本收进来。
        vault.move_("工作/工作项目1.md", "个人/搬走.md").unwrap();
        let moved = vault.read("个人/搬走.md").unwrap().content;
        vault
            .write("个人/搬走.md", &format!("{moved}\n又一句。\n"))
            .unwrap();
        assert!(!candidates("工作/项目主题.md").contains(&"个人/搬走.md".to_owned()));
        // 名单读不了时宁可没有候选，也不把别处的收进来。
        std::fs::write(vault.root().join(".luna/spaces.json"), "坏").unwrap();
        let content = vault.read("工作/项目主题.md").unwrap().content;
        assert!(vault
            .topic_ingest_pending_of("工作/项目主题.md", &content)
            .is_err());
    }
}
