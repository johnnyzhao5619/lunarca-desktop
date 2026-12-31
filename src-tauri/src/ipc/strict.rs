//! 「只照资料答」的空间（ADR-199、PRD-16-079）：给模型的规矩与终局处理。
//!
//! 有没有依据沿用 [`classify_grounded_answer`]；这里只留有依据的段，一段不剩就换成「没有写」。

use super::knowledge::{
    cited_indices, classify_grounded_answer, AnswerMetaDto, AnswerSegmentDto, AnswerSegmentKind,
    GroundingOutcome, RetrievalSourceDto,
};
use super::*;

/// 模型用它说「摘录里没有写」：单独一行 = 整个问题；`那件事：<<none>>` = 其中一件。
const NONE_MARKER: &str = "<<none>>";

/// 「只照资料答」的回答多出来的几件事（只在这次运行里有，不进归档）。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub(crate) struct StrictAnswerDto {
    /// 问题里资料没写的部分；正文末尾已写成一句话，这里给「问到了，记下来」用。
    pub missing: Vec<String>,
    /// 问题没有答全；模型只说缺、没写缺哪件时，`missing` 是空的。
    pub incomplete: bool,
    /// 去掉过没有出处的段。
    pub trimmed: bool,
    /// 在所引的资料里找不到的数字、日期、星期。
    pub unsure: Vec<String>,
}

/// 整段对话不变的规矩，排在历史之前。
pub(crate) fn instructions(zh: bool) -> String {
    render("strict", zh)
}

/// 紧跟在摘录后面再说一遍：本机小模型隔着几千字会忘掉系统提示。
pub(crate) fn reminder(zh: bool) -> String {
    render("strict_cite", zh)
}

fn render(name: &str, zh: bool) -> String {
    luna_core::prompt::registry().render_for_locale(
        luna_core::PromptScope::Knowledge,
        name,
        zh.then_some("zh-CN"),
        &[("none_marker", NONE_MARKER)],
    )
}

/// 给用户看的几句话。
pub(crate) struct StrictCopy {
    /// 资料里没有。
    pub not_found: String,
    /// 模型答了，却没有一段标得出出处。
    pub uncited: String,
    /// 资料没写的部分，接在这句话后面。
    pub missing: String,
    /// 有一部分没写，但模型没说是哪一件。
    pub partial: String,
}

impl StrictCopy {
    /// `complete` = 这次查全了（[`RetrievalInfoDto::complete`]）；没查全只说没找到，不说没写。
    pub(crate) fn new(i18n: BackendCopy<'_>, space: &str, complete: bool) -> Self {
        let text = |key: &str| {
            i18n.and_then(|i18n| i18n.translate_args(key, &[("space", space.to_owned())]))
                .unwrap_or_default()
        };
        let absent =
            |silent: &str, cut_short: &str| text(if complete { silent } else { cut_short });
        Self {
            not_found: absent("strict-not-found", "strict-cut-not-found"),
            uncited: text("strict-uncited"),
            missing: absent("strict-missing", "strict-cut-missing"),
            partial: absent("strict-partial", "strict-cut-partial"),
        }
    }
}

/// 处理一份写完的回答，返回终局结构与给用户看的正文。`passage` = 编号对应的那段摘录（路径、小节、正文）。
pub(crate) fn settle(
    answer: &str,
    question: &str,
    sources: &[RetrievalSourceDto],
    passage: impl Fn(u32) -> Option<String>,
    copy: &StrictCopy,
) -> (AnswerMetaDto, String) {
    let nothing = |text: &str| {
        let meta = AnswerMetaDto {
            segments: Vec::new(),
            sources: Vec::new(),
            grounding_outcome: GroundingOutcome::NotFound,
            strict: Some(StrictAnswerDto::default()),
        };
        (meta, text.to_owned())
    };
    let answer = super::graph::strip_think_blocks(answer);
    let Some((said, missing, incomplete)) = split_markers(&answer, question) else {
        return nothing(&copy.not_found);
    };
    if said.trim().is_empty() {
        return nothing(&copy.not_found);
    }
    let mut meta = classify_grounded_answer(&said, sources);
    let before = meta.segments.len();
    meta.segments
        .retain(|segment| segment.kind == AnswerSegmentKind::KnowledgeEvidence);
    let trimmed = meta.segments.len() < before;
    let unsure = unsure_in(&meta.segments, question, passage);
    let Some(last) = meta.segments.last_mut() else {
        return nothing(&copy.uncited);
    };
    if !missing.is_empty() {
        last.markdown
            .push_str(&format!("\n\n{}{}", copy.missing, missing.join("；")));
    } else if incomplete {
        last.markdown.push_str(&format!("\n\n{}", copy.partial));
    }
    let text = meta
        .segments
        .iter()
        .map(|segment| segment.markdown.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    meta.grounding_outcome = GroundingOutcome::GroundedOnly;
    meta.strict = Some(StrictAnswerDto {
        missing,
        incomplete,
        trimmed,
        unsure,
    });
    (meta, text)
}

/// 摘出标记：正文、资料没写的部分、答全了没有。整个问题都没写时是 `None`。
///
/// 小模型常在答完后多抄一个标记，不说缺哪件：也不能当成答全了。
fn split_markers(answer: &str, question: &str) -> Option<(String, Vec<String>, bool)> {
    let mut said = String::new();
    let mut missing: Vec<String> = Vec::new();
    let mut incomplete = false;
    for line in answer.lines() {
        let Some(before) = before_marker(line) else {
            // 有时不写标记，用话说。「摘录」只有给模型的规矩里才这么叫，笔记自己写的「没有」不算。
            let mut sentences = line.split(['。', '？', '；']);
            if sentences.any(|said| says_all_absent(said, question)) {
                return None;
            }
            let lower = line.to_lowercase();
            incomplete |= lower.contains("摘录") && lower.contains(['未', '没'])
                || lower.contains("excerpt") && lower.contains(" not ");
            // 有时先把问题抄一遍再答。
            if line.trim().is_empty() || words(line) != words(question) {
                said.push_str(line);
                said.push('\n');
            }
            continue;
        };
        incomplete = true;
        if before.is_empty() {
            if said.trim().is_empty() {
                return None;
            }
        } else if !cited_indices(before).is_empty() {
            said.push_str(before);
            said.push('\n');
        } else {
            let part = before.split(['：', ':']).next().unwrap_or(before);
            let part = part.trim_matches(|c: char| c.is_whitespace() || c == '*');
            // 说到最后整个问题都没写：前面的话是不相干的。
            if words(part) == words(question) {
                return None;
            }
            if !part.is_empty() && !missing.iter().any(|known| known == part) {
                missing.push(part.to_owned());
            }
        }
    }
    Some((said, missing, incomplete))
}

/// 这句话是不是说整个问题摘录里都没提：每个分句里要问的那几个字（「星期几」「多少钱」）都重复到了。
///
/// shortcut: 只认中文问法，英文的照旧只算没答全；英文评测里出现这种答法时再加。
fn says_all_absent(said: &str, question: &str) -> bool {
    const ASKING: &str = "几谁哪多什怎何吗没否";
    if !(said.contains("摘录") && said.contains(['未', '没'])) {
        return false;
    }
    let said = words(said);
    let repeated = |clause: &str| {
        let clause: Vec<char> = words(clause).chars().collect();
        clause.windows(3).any(|asked| {
            asked.iter().any(|c| ASKING.contains(*c)) && said.contains(&String::from_iter(asked))
        })
    };
    question
        .split(['，', ',', '？', '?', '；', ';', '。'])
        .filter(|clause| !words(clause).is_empty())
        .all(repeated)
}

/// 标记前面的字；这一行没有标记时是 `None`。小模型会少抄一层尖括号、加粗：认词，不认括号齐不齐。
fn before_marker(line: &str) -> Option<&str> {
    // 只折叠 ASCII 大小写，字节位置不变。
    let lower = line.to_ascii_lowercase();
    let (at, _) = lower
        .match_indices("none")
        .find(|(at, _)| lower[..*at].trim_end().ends_with('<'))?;
    let mark = |c: char| c.is_whitespace() || matches!(c, '<' | '*' | '-' | '`' | '_' | '•');
    Some(line[..at].trim_matches(mark))
}

fn words(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).collect()
}

/// 每一段里的数字，在它自己引的摘录和用户的问题里找。
#[cfg(feature = "voice-clone")]
fn unsure_in(
    segments: &[AnswerSegmentDto],
    question: &str,
    passage: impl Fn(u32) -> Option<String>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for paragraph in segments.iter().flat_map(|s| s.markdown.split("\n\n")) {
        let relied: String = cited_indices(paragraph)
            .into_iter()
            .filter_map(&passage)
            .collect::<Vec<_>>()
            .join("\n");
        let said: String = paragraph
            .lines()
            .map(|line| format!("{}\n", without_list_number(line)))
            .collect();
        let said = luna_core::strip_dead_citations(&said);
        let evidence = format!("{question}\n{relied}");
        for figure in crate::voice_clone::figures::unsupported(&said, &evidence) {
            if !out.contains(&figure) {
                out.push(figure);
            }
        }
    }
    out
}

/// 数字核对在不公开的语音克隆模块里（ADR-199 ⑥）：公开源码自己编译的版本没有这一步。
#[cfg(not(feature = "voice-clone"))]
fn unsure_in(
    _segments: &[AnswerSegmentDto],
    _question: &str,
    _passage: impl Fn(u32) -> Option<String>,
) -> Vec<String> {
    Vec::new()
}

/// 列表的「1.」「2、」是序号，不是在说数。
#[cfg(feature = "voice-clone")]
fn without_list_number(line: &str) -> &str {
    let body = line.trim_start();
    let rest = body.trim_start_matches(|c: char| c.is_ascii_digit());
    match rest.strip_prefix(['.', '、', ')', '）']) {
        Some(after)
            if rest.len() < body.len() && !after.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            after
        }
        _ => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy() -> StrictCopy {
        StrictCopy {
            not_found: "没有写".into(),
            uncited: "没给出出处".into(),
            missing: "资料里没有写：".into(),
            partial: "有一部分没写".into(),
        }
    }

    /// 没按意思查成、或候选太多没看完：只能说没找到，不能说资料里没写。
    #[test]
    fn a_lookup_cut_short_never_says_the_material_is_silent() {
        for (language, silent) in [("zh-CN", "没有写"), ("en-US", "ot in the material")] {
            let i18n = crate::i18n::BackendI18n::new(language);
            let full = StrictCopy::new(Some(&i18n), "工作", true);
            let cut = StrictCopy::new(Some(&i18n), "工作", false);
            assert!(full.missing.contains(silent) && cut.not_found.contains("工作"));
            for said in [cut.not_found, cut.missing, cut.partial] {
                assert!(!said.is_empty() && !said.contains(silent), "{said}");
                assert!(!said.contains("does not say"), "{said}");
            }
        }
    }

    fn sources(count: u32) -> Vec<RetrievalSourceDto> {
        (1..=count)
            .map(|n| crate::ipc::knowledge::tests::source(n, "手册", "工作/手册.md"))
            .collect()
    }

    fn passage(index: u32) -> Option<String> {
        [
            "工作/手册.md\n\n首批 48 万，3 月 5 日交货。",
            "工作/手册.md\n\n保修两年。",
        ]
        .get(index as usize - 1)
        .map(|text| (*text).to_owned())
    }

    fn ask(answer: &str) -> (AnswerMetaDto, String) {
        settle(answer, "首批多少钱？", &sources(2), passage, &copy())
    }

    #[test]
    fn only_what_carries_a_source_is_kept() {
        let (meta, text) = ask("首批 48 万。[1]\n\n一般来说还要留一成备用金。\n\n保修两年。[2]");
        assert_eq!(text, "首批 48 万。[1]\n\n保修两年。[2]");
        assert_eq!(meta.grounding_outcome, GroundingOutcome::GroundedOnly);
        assert_eq!(meta.sources.len(), 2);
        assert!(meta.strict.unwrap().trimmed);

        let (meta, _) = ask("首批 48 万。[1]");
        assert_eq!(meta.strict, Some(StrictAnswerDto::default()));
    }

    #[test]
    fn no_basis_is_said_plainly_and_never_filled_in() {
        for said in [
            "<<none>>",
            "<none>",
            "**<<None>>**",
            "<<none>>\n一般是 30 万左右。[1]",
            "",
        ] {
            let (meta, text) = ask(said);
            assert_eq!(text, "没有写", "{said}");
            assert_eq!(meta.grounding_outcome, GroundingOutcome::NotFound);
            assert!(meta.sources.is_empty() && meta.segments.is_empty());
        }
        // 答了却没标出处：不能说成资料里没有。
        let (meta, text) = ask("首批一般是 30 万左右。");
        assert_eq!(text, "没给出出处");
        assert_eq!(meta.grounding_outcome, GroundingOutcome::NotFound);
    }

    #[test]
    fn the_part_the_material_leaves_out_is_listed() {
        let both = "首批多少钱，尾款什么时候付？";
        let ask = |answer: &str| settle(answer, both, &sources(2), passage, &copy());
        for said in [
            "首批 48 万。[1]\n尾款什么时候付：<<none>>",
            "首批 48 万。[1]\n\n- **尾款什么时候付**：摘录中未提及。<<None>>",
            "尾款什么时候付：<none>\n首批 48 万。[1]",
        ] {
            let (meta, text) = ask(said);
            assert_eq!(
                text, "首批 48 万。[1]\n\n资料里没有写：尾款什么时候付",
                "{said}"
            );
            let strict = meta.strict.unwrap();
            assert!(strict.incomplete);
            assert_eq!(strict.missing, ["尾款什么时候付"]);
            assert_eq!(meta.segments.len(), 1);
        }
        // 没说缺哪件，也不能当成答全了。
        for said in ["首批 48 万。[1]\n<<none>>", "首批 48 万。[1] <<none>>"] {
            let (meta, text) = ask(said);
            assert_eq!(text, "首批 48 万。[1]\n\n有一部分没写", "{said}");
            let strict = meta.strict.unwrap();
            assert!(strict.incomplete && strict.missing.is_empty());
        }
        // 不写标记、用话说没提到，也一样。
        for said in [
            "首批 48 万。[1]\n\n关于尾款，摘录中未提及。[2]",
            "首批 48 万。[1]\n\nThe excerpts do not mention the final payment. [2]",
        ] {
            assert!(ask(said).0.strict.unwrap().incomplete, "{said}");
        }
        // 笔记自己写的「没有」是答案。
        assert!(!ask("合同里没有写违约金。[1]").0.strict.unwrap().incomplete);
        // 一件都没答上来，或最后说整个问题都没写，就是没有。
        for said in [
            "首批多少钱：<<none>>\n尾款什么时候付：<<none>>",
            "首批多少钱，尾款什么时候付？\n<<none>>",
            "保修两年。[2]\n首批多少钱，尾款什么时候付：<<none>>",
        ] {
            assert_eq!(ask(said).1, "没有写", "{said}");
        }
    }

    /// 不写标记，把要问的那几个字重复一遍再说没提到：整个问题都没写，前面的话不相干。
    #[test]
    fn repeating_what_was_asked_to_say_it_is_absent_is_no_answer() {
        let ask = |question: &str, answer: &str| {
            settle(answer, question, &sources(2), passage, &copy()).1
        };
        for said in [
            "每周二晚上 7 点可以发布（指英语课时间，非发布）[1]。\n\n关于发布（Release）的具体日期或星期几，摘录中未提及 [2]。",
            "发布要两个人审批 [1]。关于“每周星期几可以发布”的具体信息，摘录中没有提到 [2]。",
        ] {
            assert_eq!(ask("每周星期几可以发布？", said), "没有写", "{said}");
        }
        // 只是顺带说别的没提到，或两问里只有一问没提到：答上来的留着。
        for (question, said) in [
            (
                "首批多少钱？",
                "首批 48 万。[1]\n\n首批的付款方式，摘录中未提及。[1]",
            ),
            (
                "首批多少钱？",
                "首批多少钱？48 万 [1]。付款方式摘录中未提及 [1]。",
            ),
            (
                "首批多少钱，尾款什么时候付？",
                "首批 48 万。[1]\n\n尾款什么时候付，摘录中未提及。[1]",
            ),
            (
                "首批多少钱，有没有折扣？",
                "首批 48 万。[1]\n\n有没有折扣，摘录中未提及。[1]",
            ),
        ] {
            assert!(ask(question, said).contains("48 万"), "{question} {said}");
        }
    }

    /// 与会议分身同一份核对：写法不同算对得上，出处里没有的才标。
    #[cfg(feature = "voice-clone")]
    #[test]
    fn figures_are_checked_against_the_excerpt_each_paragraph_cites() {
        let unsure = |said: &str| ask(said).0.strict.unwrap().unsure;
        assert!(unsure("首批四十八万，March 5 交货。[1]").is_empty());
        assert_eq!(unsure("首批 84 万。[1]"), ["84 万"]);
        assert_eq!(unsure("首批 48 万。[2]"), ["48 万"], "引错了那一段");
        assert!(unsure("1. 首批 48 万。[1]\n2. 保修两年。[2]").is_empty());
    }

    /// 判的标记就是模型被告知的那个。
    #[test]
    fn the_rules_name_the_markers_that_are_checked() {
        for zh in [true, false] {
            assert!(instructions(zh).contains(NONE_MARKER));
            assert!(reminder(zh).contains(NONE_MARKER));
        }
    }
}
