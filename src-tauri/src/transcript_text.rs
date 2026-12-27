//! 转写文字的唯一收口：普通话统一成简体，再过个人词典。录音、实时字幕、语音速记、语音输入、导入与
//! 二次转写的文字都从这里过。
//!
//! 起因：Whisper 识别普通话时写简体还是繁体没有准（小模型尤其常写繁体）。不设开关，按两件事判断：
//! - **读的人**：系统语言列表里排最前的中文是繁体（或台湾、香港、澳门）就一律不转；
//! - **说的话**：只转普通话。识别语言不是中文的不转；语言是中文或不知道时看文字本身——假名、谚文
//!   或粤语用字占到一定比例就不转（Whisper 小模型把粤语也报成 `zh`）。

use crate::platform;
use luna_core::glossary::{apply_glossary, apply_glossary_to_segments, GlossaryEntry};
use luna_core::{langs_equal, Lang, Segment, WordTiming};
use luna_export::to_simplified;
use std::cmp::Reverse;

/// 平均每这么多个字里有一个假名、谚文或粤语用字，就不当普通话：粤语口语大约每十个字一个以上，
/// 普通话里偶尔认错的一两个字远到不了。
const CHARS_PER_FOREIGN_MARK: usize = 25;

/// 一条转写会话（一条音轨、或一段离线音频）的文字收口。前文算数：一场粤语里没有粤语用字的那一句，
/// 靠前面的句子认出来。
pub struct TranscriptText {
    reads_simplified: bool,
    chars: usize,
    foreign_marks: usize,
}

impl TranscriptText {
    /// 按这台电脑的语言偏好判断要不要简体。
    #[must_use]
    pub fn for_this_user() -> Self {
        Self::new(!reads_traditional(&platform::preferred_languages()))
    }

    fn new(reads_simplified: bool) -> Self {
        Self {
            reads_simplified,
            chars: 0,
            foreign_marks: 0,
        }
    }

    /// 已定稿的段。`lang` = 识别语言（用户指定的，或识别器检测到的）；不知道为 `None`。
    #[must_use]
    pub fn segments(
        &mut self,
        mut segments: Vec<Segment>,
        lang: Option<&str>,
        glossary: &[GlossaryEntry],
    ) -> Vec<Segment> {
        for segment in &segments {
            let (chars, marks) = tally(&segment.text);
            self.chars += chars;
            self.foreign_marks += marks;
        }
        if self.simplifies("", lang) {
            for segment in &mut segments {
                segment.text = simplify_keeping(&segment.text, glossary);
                if let Some(words) = &mut segment.words {
                    simplify_words(words, glossary);
                }
            }
        }
        apply_glossary_to_segments(segments, glossary)
    }

    /// 还没定稿的尾巴，或已经连成一段的全文：只看、不计入前文。
    #[must_use]
    pub fn text(&self, text: &str, lang: Option<&str>, glossary: &[GlossaryEntry]) -> String {
        if self.simplifies(text, lang) {
            apply_glossary(&simplify_keeping(text, glossary), glossary)
        } else {
            apply_glossary(text, glossary)
        }
    }

    fn simplifies(&self, text: &str, lang: Option<&str>) -> bool {
        let (chars, marks) = tally(text);
        self.reads_simplified
            && lang.is_none_or(|lang| langs_equal(&Lang::from(lang), &Lang::from("zh")))
            && (self.foreign_marks + marks) * CHARS_PER_FOREIGN_MARK < self.chars + chars
    }
}

/// 用户读繁体吗：看语言列表里排最前的中文；一门中文都没有，就看首选语言的地区（`en-TW`）。
fn reads_traditional(languages: &[String]) -> bool {
    let has = |tag: &str, wanted: &[&str]| {
        tag.split(['-', '_'])
            .any(|part| wanted.iter().any(|w| part.eq_ignore_ascii_case(w)))
    };
    languages
        .iter()
        .find(|tag| has(tag, &["zh", "yue"]))
        .or(languages.first())
        .is_some_and(|tag| !has(tag, &["Hans"]) && has(tag, &["Hant", "TW", "HK", "MO"]))
}

/// `(字数, 其中的假名、谚文与粤语用字)`；空白、标点与西文不算。
fn tally(text: &str) -> (usize, usize) {
    let (mut chars, mut marks) = (0usize, 0usize);
    for c in text.chars() {
        match c {
            '\u{3040}'..='\u{30ff}' | '\u{ac00}'..='\u{d7af}' => marks += 1,
            '嘅' | '喺' | '咗' | '哋' | '冇' | '嗰' | '啲' | '嚟' | '佢' | '嘢' | '咁' | '唔'
            | '係' => marks += 1,
            '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' => {}
            _ => continue,
        }
        chars += 1;
    }
    // 「係」单用是粤语的「是」，在这几个词里是普通话。
    let mandarin = ["關係", "係數", "干係"]
        .iter()
        .map(|word| text.matches(word).count())
        .sum::<usize>();
    (chars, marks.saturating_sub(mandarin))
}

/// 转成简体，词典里写过的词（原始词与正确形式）原样留着：正确形式怎么写由用户定，原始词留着
/// 随后的词典替换才对得上。先转再替换，用简体写的原始词也就能对上繁体的识别结果。
fn simplify_keeping(text: &str, glossary: &[GlossaryEntry]) -> String {
    let kept: Vec<&str> = glossary
        .iter()
        .flat_map(|entry| [entry.term.trim(), entry.canonical.trim()])
        .filter(|word| text.contains(word) && to_simplified(word) != **word)
        .collect();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((at, word)) = kept
        .iter()
        .filter_map(|word| rest.find(word).map(|at| (at, *word)))
        .min_by_key(|(at, word)| (*at, Reverse(word.len())))
    {
        out.push_str(&to_simplified(&rest[..at]));
        out.push_str(word);
        rest = &rest[at + word.len()..];
    }
    out.push_str(&to_simplified(rest));
    out
}

/// 词级文字跟着转（按说话人切开一段时用它重拼正文）。连起来转、再按原来的字数分回去：
/// 「乾」「隆」分开转会变成「干隆」。
fn simplify_words(words: &mut [WordTiming], glossary: &[GlossaryEntry]) {
    let joined: String = words.iter().map(|word| word.text.as_str()).collect();
    let simplified = simplify_keeping(&joined, glossary);
    let mut chars = simplified.chars();
    for word in words {
        let count = word.text.chars().count();
        word.text = chars.by_ref().take(count).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use luna_core::SegmentId;
    use std::time::Duration;

    fn segment(text: &str) -> Segment {
        Segment {
            id: SegmentId::new(),
            start: Duration::ZERO,
            end: Duration::from_secs(1),
            text: text.into(),
            translation: None,
            speaker: None,
            confidence: None,
            words: None,
        }
    }

    fn entry(term: &str, canonical: &str) -> GlossaryEntry {
        GlossaryEntry {
            term: term.into(),
            canonical: canonical.into(),
        }
    }

    /// 一句话走完两个入口（定稿段与连成一段的全文），两边必须一致。
    fn settle(text: &str, lang: Option<&str>, glossary: &[GlossaryEntry]) -> String {
        let whole = TranscriptText::new(true).text(text, lang, glossary);
        let segments = TranscriptText::new(true).segments(vec![segment(text)], lang, glossary);
        assert_eq!(segments[0].text, whole);
        whole
    }

    #[test]
    fn mandarin_becomes_simplified_whether_or_not_the_language_is_known() {
        for lang in [Some("zh"), Some("zh-Hans"), None] {
            assert_eq!(
                settle("我們討論這個項目的關係，看著後面的頭髮", lang, &[]),
                "我们讨论这个项目的关系，看着后面的头发"
            );
        }
        assert_eq!(
            settle("用 Lunarca 錄音 OK", None, &[]),
            "用 Lunarca 录音 OK"
        );
    }

    #[test]
    fn japanese_and_korean_are_left_alone() {
        // 识别器说是日语：一个假名都没有的句子也不动。
        assert_eq!(settle("東京都千代田區", Some("ja"), &[]), "東京都千代田區");
        // 不知道语言（云端离线转写）：看文字。
        for text in ["会議の記録を確認します", "會議 기록을 확인합니다"] {
            assert_eq!(settle(text, None, &[]), text);
        }
    }

    #[test]
    fn cantonese_is_left_alone_even_when_reported_as_chinese() {
        for text in [
            "我哋今日去邊度食飯",
            "佢話聽日會落雨",
            "我係香港人",
            "我喺學校等你",
        ] {
            assert_eq!(settle(text, Some("zh"), &[]), text);
        }
        assert_eq!(settle("我係香港人", Some("yue"), &[]), "我係香港人");
        // 前面认出是粤语，后面没有粤语用字的一句也不动。
        let mut cantonese = TranscriptText::new(true);
        let _ = cantonese.segments(vec![segment("我哋喺度等佢嚟")], Some("zh"), &[]);
        let later = cantonese.segments(vec![segment("聽日開會")], Some("zh"), &[]);
        assert_eq!(later[0].text, "聽日開會");
        assert_eq!(cantonese.text("聽日", Some("zh"), &[]), "聽日");
    }

    #[test]
    fn one_misheard_character_does_not_turn_a_mandarin_session_off() {
        let mut mandarin = TranscriptText::new(true);
        let _ = mandarin.segments(
            vec![segment(&"我們先把這個項目的時間表定下來".repeat(4))],
            Some("zh"),
            &[],
        );
        let next = mandarin.segments(vec![segment("佢們說沒有問題")], Some("zh"), &[]);
        assert_eq!(next[0].text, "佢们说没有问题");
    }

    #[test]
    fn dictionary_spellings_survive() {
        // 用户要的写法是繁体：周围的字照转，词条不动。
        let names = [entry("周杰倫", "周杰倫"), entry("臺積店", "台積電")];
        assert_eq!(
            settle("周杰倫參觀了臺積店的廠房", Some("zh"), &names),
            "周杰倫参观了台積電的厂房"
        );
        // 词条用简体写：识别成繁体也对得上。
        assert_eq!(
            settle("打開盧娜卡", Some("zh"), &[entry("卢娜卡", "Lunarca")]),
            "打开Lunarca"
        );
        // 正确形式里又含原始词：只替换一次。
        assert_eq!(
            settle("歡迎用 luna", Some("zh"), &[entry("luna", "luna ai")]),
            "欢迎用 luna ai"
        );
    }

    #[test]
    fn readers_of_traditional_keep_it_and_still_get_their_dictionary() {
        let mut text = TranscriptText::new(false);
        let glossary = [entry("鲁纳卡", "Lunarca")];
        let settled = text.segments(vec![segment("我們用鲁纳卡錄音")], Some("zh"), &glossary);
        assert_eq!(settled[0].text, "我們用Lunarca錄音");
        assert_eq!(text.text("後面", Some("zh"), &glossary), "後面");
    }

    #[test]
    fn the_first_chinese_in_the_system_list_decides() {
        let reads = |tags: &[&str]| {
            reads_traditional(&tags.iter().map(ToString::to_string).collect::<Vec<_>>())
        };
        for traditional in [
            &["zh-Hant-TW"][..],
            &["zh-HK", "en-US"],
            &["en-US", "zh-Hant-TW"],
            &["en-US", "yue-Hant-HK", "zh-Hans-CN"],
            &["en-TW"],
        ] {
            assert!(reads(traditional), "{traditional:?}");
        }
        for simplified in [
            &["zh-Hans-CN"][..],
            &["zh-Hans-HK"],
            &["zh-CN", "zh-Hant-TW"],
            &["en-US", "ja-JP"],
            &[],
        ] {
            assert!(!reads(simplified), "{simplified:?}");
        }
    }

    #[test]
    fn word_timings_follow_the_sentence() {
        let word = |text: &str, at: u64| WordTiming {
            text: text.into(),
            start: Duration::from_millis(at),
            end: Duration::from_millis(at + 100),
        };
        let mut spoken = segment("乾隆的後代");
        spoken.words = Some(vec![
            word("乾", 0),
            word("隆", 100),
            word("的", 200),
            word("後代", 300),
        ]);
        let settled = TranscriptText::new(true).segments(vec![spoken], Some("zh"), &[]);
        let words = settled[0].words.as_ref().unwrap();
        assert_eq!(settled[0].text, "乾隆的后代");
        assert_eq!(
            words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>(),
            ["乾", "隆", "的", "后代"]
        );
        assert_eq!(words[3].start, Duration::from_millis(300));
    }
}
