//! D5 候选提炼的输入与校验（ADR-185 ②⑩ W3，TDD-06 §3.10.5）。
//!
//! 模型只出 `[{section, quote}]`、不写整句：`quote` 须**逐字**落在某一个用户轮里（AI 的话与材料外
//! 的话一律丢，同 ADR-185 ③ 写入时的出处校验），条目就是它所在的那一整句用户原话（模型截短的
//! 一律补回整句），所以条目不会多出或少掉用户没说的意思。节只能是偏好 / 关于我 / 人与项目，与
//! 已有生效条目同节同句的丢。被丢的留下原因，评测与日志只数原因、不记正文。

use crate::memory::{pair_fingerprint, MemorySection};

/// 一轮材料：存档对话的一问一答，或一篇速记（整篇算用户的话）。
#[derive(Debug, Clone, Copy)]
pub struct Turn<'a> {
    pub from_user: bool,
    pub text: &'a str,
}

/// 通过校验、可以进整理建议的一条候选：`text` 是用户原话里的一整句。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub section: MemorySection,
    pub text: String,
}

/// 候选被丢的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejected {
    /// 节不是偏好 / 关于我 / 人与项目。
    Section,
    /// 原话是空的。
    Empty,
    /// 原话不是逐字出自某一个用户轮（AI 的话、改写过的、编造的）。
    NotUserWords,
    /// 已有生效条目同节同句。
    Existing,
    /// 同一次输出里重复。
    Repeated,
}

impl Rejected {
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Section => "section",
            Self::Empty => "empty",
            Self::NotUserWords => "not-user-words",
            Self::Existing => "existing",
            Self::Repeated => "repeated",
        }
    }
}

/// 被丢的一条：节按模型原样保留（它可能根本不是合法的节）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub section: String,
    pub quote: String,
    pub reason: Rejected,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extracted {
    pub kept: Vec<Candidate>,
    pub rejected: Vec<Rejection>,
}

/// 给模型的材料：先列已有条目（只为不重复），再逐轮标出谁说的。
#[must_use]
pub fn payload(turns: &[Turn<'_>], existing: &[(MemorySection, &str)]) -> String {
    let mut out = String::from("[EXISTING]\n");
    for (section, text) in existing {
        out.push_str(&format!("- ({}) {}\n", section.key(), text.trim()));
    }
    out.push_str("\n[CONVERSATION]\n");
    for turn in turns {
        let who = if turn.from_user { "USER" } else { "ASSISTANT" };
        out.push_str(&format!("{who}: {}\n", turn.text.trim()));
    }
    out
}

/// 解析并逐条校验模型输出。不是 JSON 数组（协议失败）返回 `None`；`[]` 是合法的「没有可记的」。
#[must_use]
pub fn parse(
    raw: &str,
    turns: &[Turn<'_>],
    existing: &[(MemorySection, &str)],
) -> Option<Extracted> {
    #[derive(serde::Deserialize)]
    struct Raw {
        #[serde(default)]
        section: String,
        #[serde(default)]
        quote: String,
    }
    // 外壳容错、内容不容错：只剥思考块与数组外的废话（围栏、前后说明）。
    let body = raw
        .rfind("</think>")
        .map_or(raw, |at| &raw[at + "</think>".len()..]);
    let json = &body[body.find('[')?..=body.rfind(']')?];
    let items: Vec<Raw> = serde_json::from_str(json).ok()?;

    let known: Vec<String> = existing
        .iter()
        .map(|(section, text)| pair_fingerprint(*section, text))
        .collect();
    let mut seen: Vec<String> = Vec::new();
    let mut out = Extracted::default();
    for item in items {
        let quote = item.quote.trim().to_owned();
        let section = MemorySection::from_key(item.section.trim())
            .filter(|section| *section != MemorySection::History);
        let sentence = || {
            turns
                .iter()
                .filter(|turn| turn.from_user)
                .find_map(|turn| whole_sentence(turn.text, &quote))
        };
        let verdict = match section {
            None => Err(Rejected::Section),
            Some(_) if quote.is_empty() => Err(Rejected::Empty),
            Some(section) => match sentence() {
                None => Err(Rejected::NotUserWords),
                Some(text) => {
                    let print = pair_fingerprint(section, &text);
                    if known.contains(&print) {
                        Err(Rejected::Existing)
                    } else if seen.contains(&print) {
                        Err(Rejected::Repeated)
                    } else {
                        seen.push(print);
                        Ok(Candidate { section, text })
                    }
                }
            },
        };
        match verdict {
            Ok(candidate) => out.kept.push(candidate),
            Err(reason) => out.rejected.push(Rejection {
                section: item.section,
                quote,
                reason,
            }),
        }
    }
    Some(out)
}

/// `quote` 在 `line` 里第一次出现处所在的整句（含句末标点）；不在这一行里返回 `None`。
fn whole_sentence(line: &str, quote: &str) -> Option<String> {
    let start = line.find(quote)?;
    let end = start + quote.len();
    // 句末：中文句号问号叹号分号、换行；英文的 . ! ? ; 后面要跟空白或到行尾（不切 3.5 这种）。
    let ends_at = |at: usize, c: char| {
        matches!(c, '。' | '！' | '？' | '；' | '\n')
            || (matches!(c, '.' | '!' | '?' | ';')
                && line[at + c.len_utf8()..]
                    .chars()
                    .next()
                    .is_none_or(char::is_whitespace))
    };
    let from = line[..start]
        .char_indices()
        .rfind(|&(at, c)| ends_at(at, c))
        .map_or(0, |(at, c)| at + c.len_utf8());
    let closed = quote
        .chars()
        .next_back()
        .is_some_and(|c| ends_at(end - c.len_utf8(), c));
    let to = if closed {
        end
    } else {
        line[end..]
            .char_indices()
            .find(|&(at, c)| ends_at(end + at, c))
            .map_or(line.len(), |(at, c)| end + at + c.len_utf8())
    };
    Some(line[from..to].trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TURNS: [Turn<'static>; 2] = [
        Turn {
            from_user: true,
            text: "以后回复我都用中文，先给结论。顺便帮我看下这段。",
        },
        Turn {
            from_user: false,
            text: "好的，你住在上海对吧？我会先给结论。",
        },
    ];

    fn reasons(out: &Extracted) -> Vec<Rejected> {
        out.rejected.iter().map(|r| r.reason).collect()
    }

    #[test]
    fn keeps_only_verbatim_user_words_in_a_live_section() {
        let raw = r#"<think>想一想</think>好的：
```json
[
 {"section":"preference","text":"模型写的整句不用","quote":"以后回复我都用中文"},
 {"section":"about","quote":"你住在上海对吧"},
 {"section":"about","quote":"我住在上海"},
 {"section":"history","quote":"顺便帮我看下这段"},
 {"section":"preference","quote":"  "}
]
```"#;
        let out = parse(raw, &TURNS, &[]).unwrap();
        assert_eq!(
            out.kept,
            vec![Candidate {
                section: MemorySection::Preference,
                text: "以后回复我都用中文，先给结论。".into(),
            }],
            "条目是原话所在的整句，模型截短的补回、写的整句不用"
        );
        // AI 那一轮的话、材料里没有的话都不算用户原话；历史不是可写的节。
        assert_eq!(
            reasons(&out),
            vec![
                Rejected::NotUserWords,
                Rejected::NotUserWords,
                Rejected::Section,
                Rejected::Empty
            ]
        );
    }

    #[test]
    fn a_fragment_widens_to_its_whole_sentence() {
        let line =
            "复盘：上线出了问题。以后上线前必须灰度一周！I prefer short answers. Qwen3.5 is fine";
        assert_eq!(
            whole_sentence(line, "必须灰度").as_deref(),
            Some("以后上线前必须灰度一周！")
        );
        assert_eq!(
            whole_sentence(line, "以后上线前必须灰度一周！").as_deref(),
            Some("以后上线前必须灰度一周！"),
            "原话自带句末标点就到此为止"
        );
        assert_eq!(
            whole_sentence(line, "short").as_deref(),
            Some("I prefer short answers.")
        );
        assert_eq!(
            whole_sentence(line, "Qwen3").as_deref(),
            Some("Qwen3.5 is fine"),
            "数字里的点不是句末"
        );
        assert_eq!(
            whole_sentence(line, "复盘").as_deref(),
            Some("复盘：上线出了问题。")
        );
        assert_eq!(whole_sentence(line, "不在这里"), None);
    }

    #[test]
    fn drops_what_is_already_remembered_or_repeated() {
        let raw = r#"[
 {"section":"preference","quote":"以后回复我都用中文"},
 {"section":"preference","quote":"顺便帮我看下这段"},
 {"section":"preference","quote":"帮我看下这段。"},
 {"section":"about","quote":"先给结论"}
]"#;
        let existing = [(
            MemorySection::Preference,
            " 以后回复我都用中文，先给结论。 ",
        )];
        let out = parse(raw, &TURNS, &existing).unwrap();
        assert_eq!(out.kept.len(), 2, "同句换一节不算已有");
        assert_eq!(out.kept[1].section, MemorySection::About);
        assert_eq!(
            reasons(&out),
            vec![Rejected::Existing, Rejected::Repeated],
            "补成整句后相同的算重复"
        );
    }

    #[test]
    fn an_empty_array_is_an_answer_and_prose_is_not() {
        assert_eq!(parse("[]", &TURNS, &[]), Some(Extracted::default()));
        assert_eq!(parse("没有可以记的。", &TURNS, &[]), None);
        assert_eq!(parse("[{\"section\": 1}]", &TURNS, &[]), None);
    }

    #[test]
    fn the_payload_marks_who_said_what_after_the_existing_items() {
        let text = payload(&TURNS, &[(MemorySection::About, "在做北极星项目")]);
        assert_eq!(
            text,
            "[EXISTING]\n- (about) 在做北极星项目\n\n[CONVERSATION]\n\
             USER: 以后回复我都用中文，先给结论。顺便帮我看下这段。\n\
             ASSISTANT: 好的，你住在上海对吧？我会先给结论。\n"
        );
    }
}
