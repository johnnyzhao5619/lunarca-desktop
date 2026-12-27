//! 网页版的改名、移动与移动文件夹（PRD-21-022，TDD-17 §5.4）：桌面收到别处的改名只搬字节、不改链接，所以链接由
//! 发起改名的这一端改写。规则与桌面同一份（`luna_sync_core::relink`）：移动前解析一次、移动后再解析一次，
//! 指向变了或名字变了的才改；附件与转写边车跟着笔记走，frontmatter 里记的路径也跟着换。
//!
//! 一次移动从 [`TextIndex::begin_relocation`] 开始，记下移动之前的库；Worker 先逐个提交改名，再按
//! [`Relocation::rewrites`] 逐篇提交改写。哪个改名没成就 [`Relocation::drop_move`]，指向它的链接便不改。

use std::collections::{HashMap, HashSet};

use luna_sync_core::links::title_of;
use luna_sync_core::luna_fields;
use luna_sync_core::naming::check_vault_path;
use luna_sync_core::path::{name_key, nfc};
use luna_sync_core::relink::{exclusive_attachments, resolved_targets, LinkWorld, Moves, Relinker};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;
use wasm_bindgen::prelude::*;

use crate::search::{Index, TextIndex};
use crate::view::VaultView;
use crate::{code, parse_uuid, VaultSession};

/// 一个文件从哪到哪。
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileMove {
    pub file_id: Uuid,
    pub from: String,
    pub path: String,
}

/// 一篇要改写的笔记。
#[derive(Debug, Serialize, PartialEq)]
pub struct NoteRewrite {
    pub file_id: Uuid,
    /// 改写所基于的版本。
    pub rev: i64,
    pub path: String,
    pub text: String,
}

/// 一次移动：移动之前的库，与此刻仍算数的那批改名。
pub struct Plan {
    before: LinkWorld,
    /// 移动之前每个文件在哪。
    was: HashMap<Uuid, String>,
    moves: Vec<FileMove>,
}

impl VaultView {
    /// 把文件夹 `from` 整个搬到 `to`：子树里每个看得见的文件各到哪里。
    ///
    /// # Errors
    /// `not_found`（没有这个文件夹）/ `invalid_move`（搬进自己里面）/ `invalid_name_*` / `path_taken`（那里已有
    /// 文件夹或文件；只改大小写的改名不算）。
    pub fn folder_moves(&self, from: &str, to: &str) -> Result<Vec<(Uuid, String)>, &'static str> {
        check_vault_path(to).map_err(|err| err.code())?;
        let (from_key, to_key) = (name_key(from), name_key(to));
        if to_key.starts_with(&format!("{from_key}/")) {
            return Err("invalid_move");
        }
        let inside = |path: &str, dir: &str| path.starts_with(&format!("{dir}/"));
        if from_key != to_key
            && self.files().any(|(_, head)| {
                let key = name_key(&head.entry.path);
                key == to_key || inside(&key, &to_key)
            })
        {
            return Err("path_taken");
        }
        let moves: Vec<(Uuid, String)> = self
            .files()
            .filter_map(|(id, head)| {
                let suffix = head.entry.path.strip_prefix(from)?.strip_prefix('/')?;
                Some((*id, format!("{to}/{suffix}")))
            })
            .collect();
        if moves.is_empty() {
            return Err("not_found");
        }
        Ok(moves)
    }
}

impl Index {
    /// 规划一批移动：要搬的文件，加上跟着走的附件（单篇笔记独占的那些）与转写边车。
    ///
    /// 第三项是「上一次没得到结论时它原来的路径」：文件此刻已经在新路径上，说明那一次其实搬成了，
    /// 于是按它还在原处来规划，指向旧路径的链接照样改得到。
    ///
    /// # Errors
    /// `not_found` / `invalid_name_*` / `path_taken`（落点已被占着，或两个落到同一处）。
    pub fn plan_relocation(
        &self,
        view: &VaultView,
        wanted: &[(Uuid, String, Option<String>)],
    ) -> Result<Plan, &'static str> {
        let mut was: HashMap<Uuid, String> = view
            .files()
            .map(|(id, head)| (*id, head.entry.path.clone()))
            .collect();
        let mut landed = Vec::new();
        let mut moves = Vec::new();
        for (file_id, path, earlier) in wanted {
            let now = was.get_mut(file_id).ok_or("not_found")?;
            check_vault_path(path).map_err(|err| err.code())?;
            let path = nfc(path).into_owned();
            if let Some(earlier) = earlier.as_ref().filter(|_| *now == path) {
                landed.push((earlier.clone(), path.clone()));
                now.clone_from(earlier);
            }
            let from = now.clone();
            if path != from {
                moves.push(FileMove {
                    file_id: *file_id,
                    from,
                    path,
                });
            }
        }
        let before = self.link_world(view).reverted(&Moves::new(landed));
        let mut taken: HashMap<String, Uuid> =
            was.iter().map(|(id, path)| (name_key(path), *id)).collect();
        for item in &moves {
            let owner = taken.insert(name_key(&item.path), item.file_id);
            if owner.is_some_and(|id| id != item.file_id) {
                return Err("path_taken");
            }
        }
        // 移动一篇笔记：它独占的附件与录音跟着走（桌面同一条规则）；整个文件夹或一批文件各归各的位置。
        if let [note] = moves.as_slice() {
            if note.from.to_lowercase().ends_with(".md") {
                let (from, to) = (note.from.clone(), note.path.clone());
                let (own, others) = self.attachment_targets(&before, &note.file_id);
                let by_path: HashMap<&str, &Uuid> =
                    was.iter().map(|(id, path)| (path.as_str(), id)).collect();
                for (old, new) in exclusive_attachments(&from, &to, own, &others, |path| {
                    taken.contains_key(&name_key(path))
                }) {
                    if let Some(id) = by_path.get(old.as_str()) {
                        moves.push(FileMove {
                            file_id: **id,
                            from: old,
                            path: new,
                        });
                    }
                }
            }
        }
        // 转写边车按媒体路径寻址：媒体换了路径，边车要跟着换，否则「文件都在、转写却空了」。
        let sidecars: Vec<FileMove> = moves
            .iter()
            .filter_map(|item| {
                let from = luna_fields::sidecar_path_for(&item.from);
                let (id, _) = view.by_path_any(&from)?;
                if moves.iter().any(|other| other.file_id == *id) {
                    return None;
                }
                Some(FileMove {
                    file_id: *id,
                    from,
                    path: luna_fields::sidecar_path_for(&item.path),
                })
            })
            .collect();
        moves.extend(sidecars);
        Ok(Plan { before, was, moves })
    }

    /// 移动之前的库：看得见的笔记与别名、全部看得见的文件。
    pub(crate) fn link_world(&self, view: &VaultView) -> LinkWorld {
        let notes = view
            .notes()
            .map(|(_, head)| (head.entry.path.clone(), title_of(&head.entry.path)))
            .collect();
        LinkWorld::new(notes, self.aliases(), view.visible_paths())
    }

    /// 这篇引用到的文件，与其余各篇引用到的文件（正文链接与 `media[]`）。
    fn attachment_targets(
        &self,
        world: &LinkWorld,
        note: &Uuid,
    ) -> (HashSet<String>, HashSet<String>) {
        let targets = |own: bool| {
            let sources: Vec<(&str, &str)> = self
                .texts()
                .filter(|(id, ..)| (*id == note) == own)
                .map(|(_, _, path, text)| (path, text))
                .collect();
            let mut out = resolved_targets(world, sources.iter().copied());
            out.extend(
                sources
                    .iter()
                    .flat_map(|(_, text)| luna_fields::media_paths(text)),
            );
            out
        };
        (targets(true), targets(false))
    }
}

impl Plan {
    fn moves_map(&self) -> Moves {
        Moves::new(
            self.moves
                .iter()
                .map(|item| (item.from.clone(), item.path.clone())),
        )
    }

    /// 一批正文（文件、此刻的正文）各改成什么；不用改的不在结果里。
    fn rewrite_all<'t>(
        &self,
        texts: impl Iterator<Item = (&'t Uuid, &'t str)>,
    ) -> Vec<(Uuid, String)> {
        let moves = self.moves_map();
        let after = self.before.moved(&moves);
        let relinker = Relinker::new(&self.before, &after, &moves);
        texts
            .filter_map(|(id, text)| {
                if !luna_fields::relink_allowed(text) {
                    return None;
                }
                let linked = self
                    .was
                    .get(id)
                    .and_then(|old| relinker.rewrite(old, text))
                    .map(|(next, _)| luna_fields::refresh_synth_body(text, next));
                let base = linked.as_deref().unwrap_or(text);
                luna_fields::remap_paths(base, |path| moves.forward(path).map(str::to_owned))
                    .or(linked)
                    .map(|next| (*id, next))
            })
            .collect()
    }

    /// 改名都提交之后（索引已对照过清单）：哪些笔记要改写、各改成什么。
    #[must_use]
    pub fn rewrites(&self, index: &Index) -> Vec<NoteRewrite> {
        let meta: HashMap<&Uuid, (i64, &str)> = index
            .texts()
            .map(|(id, rev, path, _)| (id, (rev, path)))
            .collect();
        self.rewrite_all(index.texts().map(|(id, _, _, text)| (id, text)))
            .into_iter()
            .filter_map(|(id, text)| {
                let (rev, path) = meta.get(&id)?;
                Some(NoteRewrite {
                    file_id: id,
                    rev: *rev,
                    path: (*path).to_owned(),
                    text,
                })
            })
            .collect()
    }
}

/// 一次移动（Worker 留着它直到改写全部提交，没成的可以接着做）。
#[wasm_bindgen]
pub struct Relocation(Plan);

#[wasm_bindgen]
impl Relocation {
    /// 要提交的改名：`[{ file_id, from, path }]` JSON，用户点名的在前、跟着走的在后。
    #[must_use]
    pub fn moves(&self) -> String {
        json!(self.0.moves).to_string()
    }

    /// 这个文件没搬成：指向它的链接不改。
    ///
    /// # Errors
    /// `invalid_id`。
    pub fn drop_move(&mut self, file_id: &str) -> Result<(), JsError> {
        let id = parse_uuid(file_id)?;
        self.0.moves.retain(|item| item.file_id != id);
        Ok(())
    }

    /// 要改写的笔记：`[{ file_id, rev, path, text }]` JSON。
    #[must_use]
    pub fn rewrites(&self, index: &TextIndex) -> String {
        json!(self.0.rewrites(index.index())).to_string()
    }

    /// 一篇最新的正文（别处刚改过）照这次移动该改成什么；不用改为 `undefined`。
    ///
    /// # Errors
    /// `invalid_id`。
    pub fn rewrite(&self, file_id: &str, text: &str) -> Result<Option<String>, JsError> {
        let id = parse_uuid(file_id)?;
        Ok(self
            .0
            .rewrite_all(std::iter::once((&id, text)))
            .pop()
            .map(|(_, next)| next))
    }
}

#[derive(Deserialize)]
struct WantedMove {
    file_id: Uuid,
    path: String,
    #[serde(default)]
    from: Option<String>,
}

#[wasm_bindgen]
impl TextIndex {
    /// 开始一次移动（`moves` 是 `[{ file_id, path, from? }]` JSON，`from` 见 [`Index::plan_relocation`]）。索引要先对照过此刻的清单。
    ///
    /// # Errors
    /// `invalid_id` / `not_found` / `invalid_name_*` / `path_taken`。
    pub fn begin_relocation(
        &self,
        session: &VaultSession,
        moves: &str,
    ) -> Result<Relocation, JsError> {
        let wanted: Vec<_> = serde_json::from_str::<Vec<WantedMove>>(moves)
            .map_err(|_| code("invalid_id"))?
            .into_iter()
            .map(|item| (item.file_id, item.path, item.from))
            .collect();
        self.index()
            .plan_relocation(&session.view, &wanted)
            .map(Relocation)
            .map_err(code)
    }
}

#[wasm_bindgen]
impl VaultSession {
    /// 把文件夹搬到（或改名为）`to` 时子树里每个文件的新路径：`[{ file_id, path }]` JSON。
    ///
    /// # Errors
    /// `not_found` / `invalid_move` / `invalid_name_*` / `path_taken`。
    pub fn folder_moves(&self, from: &str, to: &str) -> Result<String, JsError> {
        let moves = self.view.folder_moves(from, to).map_err(code)?;
        let rows: Vec<serde_json::Value> = moves
            .into_iter()
            .map(|(id, path)| json!({ "file_id": id.to_string(), "path": path }))
            .collect();
        Ok(json!(rows).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Change;
    use luna_sync_core::manifest::EntryPlain;

    struct Lib {
        view: VaultView,
        index: Index,
        ids: HashMap<String, Uuid>,
    }

    fn library(files: &[(&str, &str)]) -> Lib {
        let mut view = VaultView::default();
        let ids: HashMap<String, Uuid> = files
            .iter()
            .map(|(path, _)| ((*path).to_owned(), Uuid::now_v7()))
            .collect();
        let changes = files
            .iter()
            .map(|(path, text)| Change::Put {
                file_id: ids[*path],
                rev: 1,
                entry: EntryPlain {
                    v: 1,
                    path: (*path).to_owned(),
                    size: text.len() as u64,
                    mtime_ms: None,
                    content_hash: (*path).to_owned(),
                    chunks: Vec::new(),
                },
                size_padded: 4096,
            })
            .collect();
        view.reset("e".into(), 1, changes);
        let mut index = Index::default();
        for (path, text) in files.iter().filter(|(path, _)| path.ends_with(".md")) {
            index.add(&view, ids[*path], (*text).to_owned());
        }
        Lib { view, index, ids }
    }

    impl Lib {
        fn plan(&self, moves: &[(&str, &str)]) -> Result<Plan, &'static str> {
            let wanted: Vec<_> = moves
                .iter()
                .map(|(from, to)| (self.ids[*from], (*to).to_owned(), None))
                .collect();
            self.index.plan_relocation(&self.view, &wanted)
        }

        fn rewritten(&self, plan: &Plan) -> HashMap<String, String> {
            plan.rewrites(&self.index)
                .into_iter()
                .map(|note| (note.path, note.text))
                .collect()
        }
    }

    fn pairs(plan: &Plan) -> Vec<(&str, &str)> {
        plan.moves
            .iter()
            .map(|m| (m.from.as_str(), m.path.as_str()))
            .collect()
    }

    #[test]
    fn renaming_a_note_rewrites_every_note_that_points_at_it() {
        let lib = library(&[
            ("项目/甲.md", "自己"),
            ("乙.md", "[[甲|别名]] [甲](项目/甲.md#节) [[丙]]"),
            ("丙.md", "没有提到"),
        ]);
        let plan = lib.plan(&[("项目/甲.md", "项目/甲二.md")]).unwrap();
        let out = lib.rewritten(&plan);
        assert_eq!(out.len(), 1);
        assert_eq!(out["乙.md"], "[[甲二|别名]] [甲](项目/甲二.md#节) [[丙]]");
    }

    #[test]
    fn a_rename_that_landed_without_an_answer_still_rewrites_the_links() {
        // 回执丢了，清单里它已经在新路径上：重试带着原来的路径。
        let lib = library(&[("项目/甲二.md", "[乙](../乙.md)"), ("乙.md", "[[甲]]")]);
        let id = lib.ids["项目/甲二.md"];
        let plan = lib
            .index
            .plan_relocation(
                &lib.view,
                &[(id, "项目/甲二.md".into(), Some("甲.md".into()))],
            )
            .unwrap();
        assert_eq!(pairs(&plan), [("甲.md", "项目/甲二.md")]);
        assert_eq!(lib.rewritten(&plan)["乙.md"], "[[甲二]]");
    }

    #[test]
    fn a_clicked_link_finds_the_note_by_its_alias() {
        let lib = library(&[("丁.md", "---\naliases: [周会]\n---\n"), ("丙.md", "")]);
        let find = |target| lib.index.resolve_wikilink(&lib.view, "丙.md", target);
        assert_eq!(find("周会#议题").as_deref(), Some("丁.md"));
        assert_eq!(find("没有"), None);
    }

    #[test]
    fn links_of_lists_both_directions_by_the_same_resolution() {
        let lib = library(&[
            ("项目/甲.md", "[[乙]] ![](图.png) [[甲]] [[没有]]"),
            ("乙.md", "[甲](项目/甲.md#节)"),
            ("丙.md", "[[周会]] 甲"),
            ("丁.md", "---\naliases: [周会]\n---\n[[甲]]"),
            ("项目/图.png", ""),
        ]);
        let links = lib.index.links_of(&lib.view, &lib.ids["项目/甲.md"]);
        let names = |files: &[crate::view::FileSummary]| {
            files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()
        };
        assert_eq!(names(&links.backlinks), ["丁.md", "乙.md"]);
        assert_eq!(names(&links.outgoing), ["乙.md"]);
        let aliased = lib.index.links_of(&lib.view, &lib.ids["丁.md"]);
        assert_eq!(names(&aliased.backlinks), ["丙.md"]);
    }

    #[test]
    fn a_moved_note_takes_its_own_attachments_and_transcript_along() {
        let media = "录音/a.wav";
        let sidecar = luna_fields::sidecar_path_for(media);
        let note = format!(
            "---\nluna:\n  media:\n  - path: {media}\n    segments: {sidecar}\n---\n![[图.png]] ![](共用.png)\n"
        );
        let lib = library(&[
            ("录音/会.md", &note),
            (media, ""),
            (&sidecar, "{}"),
            ("录音/图.png", ""),
            ("录音/共用.png", ""),
            ("别篇.md", "![](录音/共用.png)"),
        ]);
        let plan = lib.plan(&[("录音/会.md", "归档/会.md")]).unwrap();
        let moved_sidecar = luna_fields::sidecar_path_for("归档/a.wav");
        assert_eq!(
            pairs(&plan),
            [
                ("录音/会.md", "归档/会.md"),
                (media, "归档/a.wav"),
                ("录音/图.png", "归档/图.png"),
                (sidecar.as_str(), moved_sidecar.as_str()),
            ]
        );
        let out = lib.rewritten(&plan);
        assert_eq!(out.len(), 1);
        assert_eq!(
            out["录音/会.md"],
            format!("---\nluna:\n  media:\n  - path: 归档/a.wav\n    segments: {moved_sidecar}\n---\n![[图.png]] ![](../录音/共用.png)\n")
        );
    }

    #[test]
    fn links_to_a_file_that_failed_to_move_stay_put() {
        let lib = library(&[
            ("夹/a.md", ""),
            ("夹/b.md", ""),
            ("ref.md", "[a](夹/a.md) [b](夹/b.md)"),
        ]);
        let mut plan = lib
            .plan(&[("夹/a.md", "新/a.md"), ("夹/b.md", "新/b.md")])
            .unwrap();
        plan.moves.retain(|m| m.from != "夹/b.md");
        assert_eq!(lib.rewritten(&plan)["ref.md"], "[a](新/a.md) [b](夹/b.md)");
    }

    #[test]
    fn folders_move_whole_and_refuse_bad_targets() {
        let lib = library(&[
            ("夹/a.md", ""),
            ("夹/子/b.png", ""),
            ("夹子/c.md", ""),
            ("别处/d.md", ""),
        ]);
        let mut moves: Vec<String> = lib
            .view
            .folder_moves("夹", "归档/夹")
            .unwrap()
            .into_iter()
            .map(|(_, path)| path)
            .collect();
        moves.sort();
        assert_eq!(moves, ["归档/夹/a.md", "归档/夹/子/b.png"]);
        assert_eq!(lib.view.folder_moves("夹", "夹/里面"), Err("invalid_move"));
        assert_eq!(lib.view.folder_moves("夹", "别处"), Err("path_taken"));
        assert_eq!(lib.view.folder_moves("没有", "x"), Err("not_found"));
        assert_eq!(
            lib.view.folder_moves("夹", ".隐藏"),
            Err("invalid_name_hidden")
        );
    }

    #[test]
    fn a_taken_target_is_refused_but_changing_case_is_not() {
        let lib = library(&[("a.md", ""), ("b.md", "")]);
        assert_eq!(lib.plan(&[("a.md", "B.md")]).err(), Some("path_taken"));
        assert_eq!(
            lib.plan(&[("a.md", "c.md"), ("b.md", "C.md")]).err(),
            Some("path_taken")
        );
        assert_eq!(
            pairs(&lib.plan(&[("a.md", "A.md")]).unwrap()),
            [("a.md", "A.md")]
        );
    }
}
