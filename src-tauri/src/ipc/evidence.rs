//! 一段对话里已经给过模型的检索材料（ADR-026 ⑤、PRD-16 D3）。
//!
//! 追问只补新的，前几轮的留在原来那条用户消息前面不动：模型记得刚才依据的是什么，本机引擎也能
//! 沿用已经算过的前缀。只活在内存里，不落盘、不写进归档笔记；编号整段对话连续，绝不改指别的材料。

use super::knowledge::{
    cited_indices, normalize_citation_brackets, numbered_passage, source_of, RetrievalSourceDto,
};
use luna_vault::Passage;

/// 开头和结尾标出材料的边界，用户自己的话从后一个标记之后开始。
const OPEN: &str = "<excerpts>";
const CLOSE: &str = "</excerpts>";

/// 给摘录加上边界标记。
pub(crate) fn excerpts(text: &str) -> String {
    format!("{OPEN}\n{}\n{CLOSE}", text.trim_end())
}

#[derive(Clone, Debug)]
struct Given {
    /// 跟着哪条用户消息（会话 `messages` 下标）。
    at: usize,
    index: u32,
    passage: Passage,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Evidence {
    given: Vec<Given>,
    last_index: u32,
    /// 这一轮开头撤掉的材料：跟着哪条消息、出自哪一篇。
    withdrawn: Vec<(usize, String)>,
}

impl Evidence {
    /// 载入历史对话：旧回答里的 `[n]` 指的是当时的材料，新编号接在它们后面。
    pub fn after(last_index: u32) -> Self {
        Self {
            last_index,
            ..Self::default()
        }
    }

    /// 从头来过，已用的编号不再用。
    pub fn clear(&mut self) {
        self.given.clear();
        self.withdrawn.clear();
    }

    /// 重答第 `at` 条消息：撤掉那一轮的材料。
    pub fn rewind(&mut self, at: usize) {
        self.given.retain(|g| g.at < at);
    }

    /// 材料出自哪些笔记，含主题页里带上的原句的来源。
    pub fn notes(&self) -> impl Iterator<Item = &String> {
        self.given
            .iter()
            .flat_map(|g| std::iter::once(&g.passage.path).chain(&g.passage.quoted))
    }

    /// 只留出自这个空间的（ADR-199 ②）：打开「只照资料答」之前 `@` 过别处，那些不再作数。
    pub fn keep_within(&mut self, space: &str) {
        self.given
            .retain(|g| luna_vault::scope_covers(space, &g.passage.path));
    }

    /// 编号对应的那段摘录：路径、小节、正文。
    pub fn passage_text(&self, index: u32) -> Option<String> {
        let passage = &self.given.iter().find(|g| g.index == index)?.passage;
        Some(format!(
            "{}\n{}\n{}",
            passage.path,
            passage.section.join("\n"),
            passage.text
        ))
    }

    /// 撤掉不再作数的：笔记删了、改过或进了排除路径、对话存档（只在用户点了「纳入」的那一轮算数）、
    /// 记忆已关掉时的「人与项目」。
    ///
    /// shortcut: 主题页带上的原句，来源后来改了也不撤，换话题时才走；真有人撞上再给每条原句记指纹。
    pub fn refresh(&mut self, vault: &luna_vault::Vault, include_chat: bool, memory: bool) {
        let excluded = vault.exclusions();
        self.withdrawn.clear();
        self.given.retain(|g| {
            let valid = vault.read(&g.passage.path).is_ok_and(|doc| {
                !excluded.covers(&g.passage.path)
                    && g.passage.anchor.is_current(&doc.content)
                    && (include_chat || doc.meta.note_type != luna_vault::NoteType::Chat)
                    && (memory || !luna_vault::memory::is_memory_page(&doc.meta))
            });
            if !valid {
                self.withdrawn.push((g.at, g.passage.path.clone()));
            }
            valid
        });
    }

    /// 收下第 `at` 条消息检索到的材料，返回本轮命中的编号（最相关的在前，含以前给过的）。
    ///
    /// 问题里没有实词（「为什么？」）时，检索不过是把上一问再找一遍，不补新的：多出来的段落是几个虚词
    /// 拉近的，又紧挨着问题，小模型会照它答。刚被改过的那篇放回它原来那一轮。
    pub fn take(
        &mut self,
        question: &str,
        at: usize,
        found: &[Passage],
        budget: usize,
        cap: usize,
    ) -> Vec<u32> {
        let named = |p: &Passage| luna_vault::names_note(question, &p.title);
        if !luna_vault::has_content_words(question) && !found.iter().any(named) {
            self.restore(found);
            if !self.given.is_empty() {
                return found.iter().filter_map(|p| self.holding(p)).collect();
            }
        }
        // 问的是好几处时要拿得全才能比，按首问的量给。
        let room = if luna_vault::asks_across(question) {
            budget
        } else {
            budget / 3
        };
        self.admit(at, found, room, cap)
    }

    /// 刚被改过而撤掉的那几篇，换上现在的内容放回原来那一轮。
    fn restore(&mut self, found: &[Passage]) {
        for passage in found {
            let Some(at) = self
                .withdrawn
                .iter()
                .find(|(_, path)| *path == passage.path)
                .map(|(at, _)| *at)
            else {
                continue;
            };
            if self.holding(passage).is_none() {
                self.last_index += 1;
                let slot = self.given.partition_point(|g| g.at <= at);
                self.given.insert(
                    slot,
                    Given {
                        at,
                        index: self.last_index,
                        passage: passage.clone(),
                    },
                );
            }
        }
    }

    /// 同一段已经给过就不再给。本轮命中的笔记一篇都没出现过 = 换了话题，旧材料撤掉；材料总量
    /// 到了 `cap` 也撤掉旧的重新来。其余情况只追加，每轮最多 `room`（一般是预算的三分之一），本机的
    /// 追问才能很快开口。
    fn admit(&mut self, at: usize, found: &[Passage], room: usize, cap: usize) -> Vec<u32> {
        if !found.is_empty()
            && !found
                .iter()
                .any(|p| self.given.iter().any(|g| g.passage.path == p.path))
        {
            self.clear();
        }
        let size = |p: &Passage| p.text.chars().count();
        let carried: usize = self.given.iter().map(|g| size(&g.passage)).sum();
        let room = if self.given.is_empty() {
            usize::MAX
        } else {
            room
        };
        let mut added = Vec::new();
        let mut used = 0;
        for passage in found.iter().filter(|p| self.holding(p).is_none()) {
            if used == 0 || used + size(passage) <= room {
                used += size(passage);
                added.push(passage);
            }
        }
        if carried > 0 && carried + used > cap {
            self.clear();
            added = found.iter().collect();
        }
        for passage in added {
            self.last_index += 1;
            self.given.push(Given {
                at,
                index: self.last_index,
                passage: passage.clone(),
            });
        }
        found.iter().filter_map(|p| self.holding(p)).collect()
    }

    /// 这一段已经在哪个编号下给过。
    fn holding(&self, passage: &Passage) -> Option<u32> {
        self.given
            .iter()
            .find(|g| {
                g.passage.path == passage.path
                    && g.passage.page == passage.page
                    && g.passage.text.contains(&passage.text)
            })
            .map(|g| g.index)
    }

    /// 各轮的材料，拼在各自那条用户消息前面（`TransientContext::materials`）。标编号的要求紧跟在摘录
    /// 后面再说一遍：本机小模型隔着几千字摘录，会忘掉系统提示里的那一遍。
    pub fn materials(&self, zh: bool) -> Vec<(usize, String)> {
        let cite = luna_core::prompt::registry().render_for_locale(
            luna_core::PromptScope::Knowledge,
            "cite",
            zh.then_some("zh-CN"),
            &[],
        );
        self.materials_with(&cite, zh)
    }

    /// 同上，每轮摘录后面跟的那句话由调用方给。
    pub fn materials_with(&self, cite: &str, zh: bool) -> Vec<(usize, String)> {
        self.given
            .chunk_by(|a, b| a.at == b.at)
            .map(|turn| {
                let text: String = turn
                    .iter()
                    .map(|g| numbered_passage(g.index, &g.passage, zh))
                    .collect();
                (turn[0].at, format!("{}\n{cite}", excerpts(&text)))
            })
            .collect()
    }

    /// 同一份 PDF 的每一页各有编号，小模型会把「第二条」标成 `[2]`。标了编号的那句话明显是同一篇里另一页的，
    /// 就改成那一页的编号；不同笔记之间不动。`sources` = 这次发出去的材料。
    pub fn settle_pages(&self, answer: &str, sources: &[RetrievalSourceDto]) -> String {
        let pages: Vec<(u32, &str, String)> = self
            .given
            .iter()
            .filter(|g| g.passage.page.is_some() && sources.iter().any(|s| s.index == g.index))
            .map(|g| {
                (
                    g.index,
                    g.passage.path.as_str(),
                    g.passage.text.to_lowercase(),
                )
            })
            .collect();
        if pages.is_empty() {
            return answer.to_owned();
        }
        let answer = normalize_citation_brackets(answer);
        let mut out = String::with_capacity(answer.len());
        let (mut at, mut said_from) = (0, 0);
        while let Some(open) = answer[at..].find('[').map(|n| at + n) {
            let len = markers_len(&answer[open..]);
            if len == 0 || answer[..open].matches('`').count() % 2 == 1 {
                // `[[…` 两个括号一起略过：`[[2]]` 是链接，不是编号。
                let next = open + 1 + usize::from(answer[open + 1..].starts_with('['));
                out.push_str(&answer[at..next]);
                at = next;
                continue;
            }
            out.push_str(&answer[at..open]);
            at = open + len;
            let said = answer[said_from..open].trim_end();
            let said = said.rsplit('\n').next().unwrap_or_default();
            said_from = at;
            let markers = &answer[open..at];
            for part in markers.split_inclusive(|c: char| !c.is_ascii_digit()) {
                let digits = part.trim_end_matches(|c: char| !c.is_ascii_digit());
                let better = digits
                    .parse()
                    .ok()
                    .and_then(|cited| better_page(&pages, cited, said))
                    .filter(|page| !cited_indices(markers).contains(page));
                match better {
                    Some(page) => out.push_str(&page.to_string()),
                    None => out.push_str(digits),
                }
                out.push_str(&part[digits.len()..]);
            }
        }
        out.push_str(&answer[at..]);
        out
    }

    /// 这次发出去的全部材料：本轮命中的在前，其余按编号；`history_start` 之前的那几轮没有发出。
    pub fn sources(&self, hits: &[u32], history_start: usize) -> Vec<RetrievalSourceDto> {
        let mut sent: Vec<&Given> = self
            .given
            .iter()
            .filter(|g| g.at >= history_start)
            .collect();
        sent.sort_by_key(|g| {
            hits.iter()
                .position(|index| *index == g.index)
                .unwrap_or(usize::MAX)
        });
        sent.iter()
            .map(|g| source_of(g.index, &g.passage))
            .collect()
    }
}

/// `text` 开头连着的几个编号（`[2][3]`、`[2, 3]`）有多长；开头不是编号就是 0。
fn markers_len(text: &str) -> usize {
    let mut len = 0;
    while let Some(inner) = text[len..].trim_start().strip_prefix('[') {
        let Some((numbers, after)) = inner.split_once(']') else {
            break;
        };
        if cited_indices(&format!("[{numbers}]")).is_empty() {
            break;
        }
        len = text.len() - after.len();
    }
    len
}

/// `said` 用的词，在同一篇的另一页上比在标的那一页上多得多时，那一页的编号。`pages` = 编号、笔记、小写正文。
fn better_page(pages: &[(u32, &str, String)], cited: u32, said: &str) -> Option<u32> {
    let (_, note, own) = pages.iter().find(|(index, ..)| *index == cited)?;
    let terms = luna_vault::question_terms(&said.to_lowercase()).score;
    // 只在一页上有的词才分得出是哪一页。
    let only_in = |here: &str, there: &str| {
        let only = |term: &&String| here.contains(*term) && !there.contains(*term);
        terms.iter().filter(only).count()
    };
    pages
        .iter()
        .filter(|(index, path, _)| *index != cited && path == note)
        .map(|(index, _, text)| (only_in(text, own), only_in(own, text), *index))
        .filter(|(gained, lost, _)| *gained >= 3 && *gained >= 3 * lost)
        .max_by_key(|(gained, ..)| *gained)
        .map(|(.., index)| index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use luna_vault::{NoteStage, NoteType, Vault};

    fn passage(path: &str, text: &str) -> Passage {
        Passage {
            text: text.to_owned(),
            ..Passage::ranked(path, path, NoteType::Note, NoteStage::Knowledge, 1.0)
        }
    }

    #[test]
    fn only_what_belongs_to_the_space_is_kept_and_can_be_checked() {
        let mut evidence = Evidence::default();
        let mine = Passage {
            section: vec!["预算".to_owned()],
            ..passage("工作/立项.md", "总预算 48 万。")
        };
        evidence.admit(1, &[passage("个人/账.md", "存了 9 万。"), mine], 300, 9_000);
        evidence.keep_within("工作");
        assert_eq!(evidence.notes().collect::<Vec<_>>(), ["工作/立项.md"]);
        assert_eq!(evidence.passage_text(1), None);
        let text = evidence.passage_text(2).unwrap();
        assert!(["工作/立项.md", "预算", "48 万"]
            .iter()
            .all(|part| text.contains(part)));
    }

    #[test]
    fn follow_ups_only_add_what_was_not_given_before() {
        let mut evidence = Evidence::default();
        let plan = passage("立项.md", "总预算 48 万，设计 8 万。");
        assert_eq!(
            evidence.admit(1, std::slice::from_ref(&plan), 300, 9_000),
            [1]
        );
        let before = evidence.materials(true);

        // 追问又命中同一段，外加一段新的：旧的沿用旧编号，前一轮的材料一个字不变。
        let quote = passage("报价.md", "设计报价 8 万。");
        let hits = evidence.admit(3, &[quote, plan.clone()], 300, 9_000);
        assert_eq!(hits, [2, 1]);
        let after = evidence.materials(true);
        assert_eq!(after[0], before[0]);
        assert_eq!(after[1].0, 3);
        assert!(after[1].1.contains("[2] 报价\n") && !after[1].1.contains("总预算"));
        let order: Vec<u32> = evidence.sources(&hits, 0).iter().map(|s| s.index).collect();
        assert_eq!(order, [2, 1]);
        // 被挤出上下文的那几轮不算「这次发出去的」。
        assert_eq!(evidence.sources(&hits, 3).len(), 1);

        // 什么新的都没找到：旧材料照样在。
        assert_eq!(evidence.admit(5, &[], 300, 9_000), [0u32; 0]);
        assert_eq!(evidence.materials(true).len(), 2);
    }

    /// 扫描件的页眉、签字页常常一字不差：各算各的，页码才不会指错。
    #[test]
    fn the_same_words_on_two_pages_are_two_sources() {
        let on = |page| Passage {
            page: Some(page),
            ..passage("合同.md", "甲方签字：")
        };
        let mut evidence = Evidence::default();
        assert_eq!(evidence.admit(1, &[on(2), on(9)], 300, 9_000), [1, 2]);
        assert_eq!(evidence.admit(3, &[on(9)], 300, 9_000), [2]);
        let pages: Vec<_> = evidence.sources(&[], 0).iter().map(|s| s.page).collect();
        assert_eq!(pages, [Some(2), Some(9)]);
    }

    /// 合同里写着「第二条」，小模型就标 `[2]`，其实那一页的编号是 3。
    #[test]
    fn a_clause_number_taken_for_an_excerpt_number_is_put_right() {
        let on = |page, text| Passage {
            page: Some(page),
            ..passage("合同.md", text)
        };
        let pages = [
            on(1, "采购合同，甲方青石科技，乙方恒远仪器。"),
            on(2, "第一条 采购内容\n激光测距仪 12 台，单价 8600 元。"),
            on(
                3,
                "第二条 付款\n签字后付三成定金，剩下一成作为质保金，一年后支付。",
            ),
            on(
                4,
                "第三条 交货\n收到定金后 25 天内送到仓库，运费由乙方承担。",
            ),
            Passage {
                page: Some(9),
                ..passage("旧合同.md", "第二条 付款\n签字后付清。")
            },
        ];
        let mut evidence = Evidence::default();
        evidence.admit(1, &pages, 900, 9_000);
        let sources = evidence.sources(&[], 0);
        let settled = |answer: &str| evidence.settle_pages(answer, &sources);

        assert_eq!(
            settled("根据第二条，剩下的一成作为质保金，一年后支付 [2]。运费由乙方承担【3】。"),
            "根据第二条，剩下的一成作为质保金，一年后支付 [3]。运费由乙方承担[4]。"
        );
        // 编号单独占一行的，说的是上一行。
        assert_eq!(
            settled("- 质保金一年后支付\n- 运费由乙方承担\n[2]"),
            "- 质保金一年后支付\n- 运费由乙方承担\n[4]"
        );
        for right in [
            "单价 8600 元，一共 12 台 [2]。",
            // 两页都标了，不能并成一页。
            "单价 8600 元，剩下一成作为质保金，一年后支付 [2][3]",
            "单价 8600 元，剩下一成作为质保金，一年后支付 [2, 3]",
            // 看不出更像哪一页。
            "按合同办 [1]。",
            // 说到了两页的事，标的那一页也用得上。
            "激光测距仪 12 台，单价 8600 元，剩下一成一年后支付 [2]",
            // 标的是另一篇，这句话更像出自哪一篇都不动。
            "第二条，剩下一成作为质保金，一年后支付 [5]。",
            "`质保金一年后支付 [2]`",
            "见 [[合同]] 与 [质保金一年后支付](合同.md)",
        ] {
            assert_eq!(settled(right), right);
        }
        // 没有发出去的那几页，不能改指过去。
        let sent = &sources[..2];
        let answer = "剩下一成作为质保金，一年后支付 [2]";
        assert_eq!(evidence.settle_pages(answer, sent), answer);
    }

    #[test]
    fn a_question_without_a_subject_stays_with_the_notes_it_refers_to() {
        let found = [
            passage("周会.md", "上线推迟。"),
            passage("总记录.md", "试运行日志"),
            passage("总记录.md", "滞纳金"),
        ];
        let mut evidence = Evidence::default();
        evidence.take("滞纳金怎么定的？", 1, &found[2..], 900, 9_000);
        assert_eq!(evidence.take("为什么？", 3, &found, 900, 9_000), [1]);
        assert_eq!(evidence.materials(true).len(), 1);
        // 标编号的要求紧跟在摘录后面再说一遍：只在最前面说，小模型隔着几千字就不标了。
        let text = &evidence.materials(true)[0].1;
        assert!(text.split_once(CLOSE).unwrap().1.contains("摘录编号"));
        // 自己说了要找什么的，照常。
        evidence.take("上线为什么推迟？", 3, &found, 900, 9_000);
        assert_eq!(evidence.materials(true).len(), 2);
        // 「年会呢？」点了一篇的名，就是要找它。
        let party = [found[2].clone(), passage("年会.md", "在礼堂办。")];
        assert_eq!(evidence.take("年会呢？", 5, &party, 900, 9_000).len(), 2);
        // 还没给过材料时没有「刚才那几段」，找到什么都算。
        evidence.clear();
        assert_eq!(evidence.take("为什么？", 5, &found, 900, 9_000).len(), 3);

        // 问的是好几处时要拿得全才能比，不受追问每轮三分之一的限制。
        let budgets = ["甲.md", "乙.md", "丙.md"].map(|path| passage(path, &"字".repeat(290)));
        for (question, given) in [("总预算是多少？", 2), ("哪个项目的总预算最高？", 3)]
        {
            let mut evidence = Evidence::default();
            evidence.take("青苔的总预算是多少？", 1, &budgets[..1], 900, 9_000);
            assert_eq!(
                evidence.take(question, 3, &budgets, 900, 9_000).len(),
                given
            );
        }
    }

    #[test]
    fn a_new_topic_or_a_full_context_starts_over_without_reusing_numbers() {
        let mut evidence = Evidence::after(4);
        let long = "字".repeat(400);
        evidence.admit(1, &[passage("甲.md", &long)], 300, 1_000);
        assert_eq!(
            evidence.admit(3, &[passage("乙.md", "换了话题。")], 300, 1_000),
            [6]
        );
        assert_eq!(evidence.materials(true).len(), 1);

        // 追加一轮只给预算的三分之一，但至少给一段。
        let more = [
            passage("乙.md", &format!("一{long}")),
            passage("乙.md", &format!("二{long}")),
        ];
        assert_eq!(evidence.admit(5, &more, 300, 1_000), [7]);
        // 再加就超过总量：撤掉旧的，这一轮按整份给。
        let again = [
            passage("乙.md", &format!("三{long}")),
            passage("乙.md", &format!("四{long}")),
            passage("乙.md", &format!("五{long}")),
        ];
        assert_eq!(evidence.admit(7, &again, 300, 700), [8, 9, 10]);
        assert_eq!(evidence.materials(true)[0].0, 7);
    }

    #[test]
    fn answering_again_replaces_only_that_turn() {
        let mut evidence = Evidence::default();
        evidence.admit(1, &[passage("甲.md", "一")], 300, 9_000);
        evidence.admit(3, &[passage("甲.md", "二")], 300, 9_000);
        evidence.rewind(3);
        assert_eq!(
            evidence.admit(3, &[passage("甲.md", "三")], 300, 9_000),
            [3]
        );
        let materials = evidence.materials(true);
        assert_eq!(materials.len(), 2);
        assert!(!materials[1].1.contains('二'));
    }

    #[test]
    fn changed_or_deleted_notes_are_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let vault = Vault::open(dir.path()).unwrap();
        for name in ["甲", "乙", "丙"] {
            vault
                .write(&format!("Notes/{name}.md"), "发布计划在三月。")
                .unwrap();
        }
        let found = vault
            .retrieve("发布计划", &luna_vault::RetrieveOptions::default())
            .unwrap();
        let mut evidence = Evidence::default();
        evidence.admit(1, &found.passages, 3_000, 90_000);
        assert_eq!(evidence.notes().count(), 3);
        evidence.refresh(&vault, false, true);
        assert_eq!(evidence.notes().count(), 3, "没动过的都留着");
        vault.write("Notes/甲.md", "发布计划改到五月。").unwrap();
        std::fs::remove_file(vault.root().join("Notes/乙.md")).unwrap();
        evidence.refresh(&vault, false, true);
        assert_eq!(evidence.notes().collect::<Vec<_>>(), ["Notes/丙.md"]);
        // 没有实词的追问也拿得到改后的那一篇，放回原来那一轮，不贴在新问题前面。
        let again = [
            passage("Notes/甲.md", "发布计划改到五月。"),
            passage("Notes/丁.md", "别的事。"),
        ];
        assert_eq!(evidence.take("为什么？", 3, &again, 9_000, 90_000), [4]);
        let materials = evidence.materials(true);
        assert_eq!(materials.len(), 1);
        assert_eq!(materials[0].0, 1);
        assert!(materials[0].1.contains("改到五月") && !materials[0].1.contains("别的事"));
        std::fs::remove_file(vault.root().join("Notes/甲.md")).unwrap();
        vault.set_excluded("Notes", true).unwrap();
        evidence.refresh(&vault, false, true);
        assert_eq!(evidence.notes().count(), 0, "排除之后不再给模型看");
    }
}
