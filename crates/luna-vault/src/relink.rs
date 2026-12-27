//! 改名重构在磁盘上的这一半（TDD-06 §3 改名重构）：哪些笔记可能受牵动、从哪里读、写前要过的闸。
//! 「一条链接改不改、改成什么」只在 [`luna_sync_core::relink`]，网页版用的是同一份。

use luna_sync_core::relink::{LinkWorld, Moves, Relinker};

/// 一篇笔记的改写计划：移动之前算好、动磁盘之前就知道要写什么（TDD-06 §3 改名重构 ⑤）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedRewrite {
    /// 移动前的路径（从这里读到 `before`）。
    pub old_rel: String,
    /// 移动后的路径（`after` 写到这里）。
    pub new_rel: String,
    pub before: String,
    pub after: String,
    /// 改了几处链接。
    pub links: usize,
}

impl crate::Vault {
    /// 这批移动可能牵动到的笔记（新路径）：被移动的笔记本身，加上链接末段名字等于某个被移动
    /// 文件的旧名、新名（别人挪进来可能抢走裸名）或其别名的笔记。改名不再逐篇读全库
    /// （TDD-06 §3 改名重构 ①）；索引查不出来时退回全库，宁慢不漏。
    fn relink_candidates(&self, moves: &Moves) -> crate::Result<Vec<String>> {
        let mut names = std::collections::HashSet::new();
        let mut moved_notes = std::collections::BTreeSet::new();
        for (old, new) in moves.pairs() {
            names.insert(crate::index::link_name_key(old));
            names.insert(crate::index::link_name_key(new));
            if old.to_lowercase().ends_with(".md") {
                moved_notes.insert(old.clone());
            }
        }
        let old_notes: Vec<String> = moved_notes.iter().cloned().collect();
        let sources = self.index().aliases_of(&old_notes).and_then(|aliases| {
            names.extend(aliases.iter().map(|alias| alias.trim().to_lowercase()));
            self.index().sources_linking_to_names(&names)
        });
        let Ok(sources) = sources else {
            return self.walk_markdown();
        };
        let mut out = moved_notes;
        out.extend(
            sources
                .into_iter()
                .filter(|src| self.root().join(src).is_file()),
        );
        Ok(out.into_iter().collect())
    }

    /// 移动之前的库（必须在动磁盘之前取：之后索引与文件都已是新的）。
    pub(crate) fn link_world(&self) -> crate::Result<LinkWorld> {
        let (notes, aliases) = self.link_rows()?;
        Ok(LinkWorld::new(notes, aliases, self.walk_files()?))
    }

    /// 这批移动会改写哪些笔记、各改成什么（**只读**，在动磁盘之前调用）。读的是移动前的
    /// 位置；系统维护的知识页按 [`crate::Vault::relink_allowed`] 跳过。
    pub(crate) fn plan_relink(
        &self,
        before: &LinkWorld,
        moves: &Moves,
    ) -> crate::Result<Vec<PlannedRewrite>> {
        self.plan_relink_reading(before, moves, false)
    }

    /// 同上，但移动**已经发生**（库外改名，PRD-06-030 ⑤）：被移动的笔记从新位置读。
    pub(crate) fn plan_relink_after_move(
        &self,
        before: &LinkWorld,
        moves: &Moves,
    ) -> crate::Result<Vec<PlannedRewrite>> {
        self.plan_relink_reading(before, moves, true)
    }

    fn plan_relink_reading(
        &self,
        before: &LinkWorld,
        moves: &Moves,
        already_moved: bool,
    ) -> crate::Result<Vec<PlannedRewrite>> {
        let after = before.moved(moves);
        let relinker = Relinker::new(before, &after, moves);
        let mut plan = Vec::new();
        for old_rel in self.relink_candidates(moves)? {
            let new_rel = moves
                .forward(&old_rel)
                .map_or(old_rel.clone(), str::to_owned);
            let read_at = if already_moved { &new_rel } else { &old_rel };
            let Ok(content) = std::fs::read_to_string(self.root().join(read_at)) else {
                continue;
            };
            if !Self::relink_allowed(&content) {
                continue;
            }
            if let Some((updated, links)) = relinker.rewrite(&old_rel, &content) {
                let after = luna_sync_core::luna_fields::refresh_synth_body(&content, updated);
                plan.push(PlannedRewrite {
                    old_rel,
                    new_rel,
                    before: content,
                    after,
                    links,
                });
            }
        }
        Ok(plan)
    }
}
