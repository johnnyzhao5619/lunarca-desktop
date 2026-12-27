//! 中文字形转换（PRD-11-013，ADR-162 ⑪）：确定性词典转换（OpenCC 词典），不经模型。
//!
//! 每种变体的转换器装载一次后常驻（词典随 crate 内嵌，装载是纯 CPU 的一次性开销）。

use crate::{ExportError, Exportable, HanVariant};
use ferrous_opencc::{config::BuiltinConfig, OpenCC};
use std::sync::OnceLock;

fn converter(variant: HanVariant) -> Result<Option<&'static OpenCC>, ExportError> {
    static SIMPLIFIED: OnceLock<Result<OpenCC, String>> = OnceLock::new();
    static TAIWAN: OnceLock<Result<OpenCC, String>> = OnceLock::new();
    static HONG_KONG: OnceLock<Result<OpenCC, String>> = OnceLock::new();
    let (cell, config) = match variant {
        HanVariant::Keep => return Ok(None),
        HanVariant::Simplified => (&SIMPLIFIED, BuiltinConfig::T2s),
        // 台湾：只换成台湾标准字形，不换词。`s2twp` 的词组表按 IT 语境把「脚本」换成「指令碼」
        // （真机 2026-10-17：视频脚本成了「影片指令碼」）——换词是改写，会改变原意（PRD-19-019）。
        HanVariant::TraditionalTaiwan => (&TAIWAN, BuiltinConfig::S2tw),
        HanVariant::TraditionalHongKong => (&HONG_KONG, BuiltinConfig::S2hk),
    };
    cell.get_or_init(|| OpenCC::from_config(config).map_err(|e| e.to_string()))
        .as_ref()
        .map(Some)
        .map_err(|e| ExportError::HanConversion(e.clone()))
}

/// 转成简体（词典装载失败时原样返回），逐字对应、字数不变。Whisper 识别普通话时常出繁体（真机
/// 2026-10-17）：转写文稿与提词器跟读都用它统一字形。
#[must_use]
pub fn to_simplified(text: &str) -> String {
    match converter(HanVariant::Simplified) {
        Ok(Some(cc)) => settle_zhe(&cc.convert(text)),
        _ => text.to_owned(),
    }
}

/// 「著」在这些词里该写哪个字，从上往下第一个对上的算数：先看后面跟着什么，再看前面是什么。
/// 都对不上就是「着」。
const ZHE_RULES: &[(&str, char)] = &[
    ("著名单", '着'),
    ("著名字", '着'),
    ("著作业", '着'),
    ("著称赞", '着'),
    ("著称呼", '着'),
    ("著名", '著'),
    ("著作", '著'),
    ("著称", '著'),
    ("著述", '著'),
    ("著者", '著'),
    ("著书立", '著'),
    ("他著有", '著'),
    ("她著有", '著'),
    ("曾著有", '著'),
    ("讨论著", '着'),
    ("议论著", '着'),
    ("谈论著", '着'),
    ("争论著", '着'),
    ("评论著", '着'),
    ("辩论著", '着'),
    ("配合著", '着'),
    ("结合著", '着'),
    ("混合著", '着'),
    ("融合著", '着'),
    ("迎合著", '着'),
    ("翻译著", '着'),
    ("凸显著", '着'),
    ("突显著", '着'),
    ("彰显著", '着'),
    ("名著", '著'),
    ("原著", '著'),
    ("巨著", '著'),
    ("专著", '著'),
    ("论著", '著'),
    ("遗著", '著'),
    ("译著", '著'),
    ("编著", '著'),
    ("合著", '著'),
    ("所著", '著'),
    ("显著", '著'),
    ("昭著", '著'),
    ("卓著", '著'),
    ("土著", '著'),
];

/// 台湾写法的「著」归到「着」：OpenCC 的 `t2s` 不管这个字，而 Whisper 的繁体正是「看著」这种写法。
fn settle_zhe(text: &str) -> String {
    let covers = |word: &str, at: usize| {
        word.find('著')
            .and_then(|offset| at.checked_sub(offset))
            .and_then(|start| text.get(start..))
            .is_some_and(|rest| rest.starts_with(word))
    };
    text.char_indices()
        .map(|(at, c)| match c {
            '著' => ZHE_RULES
                .iter()
                .find(|(word, _)| covers(word, at))
                .map_or('着', |(_, settled)| *settled),
            _ => c,
        })
        .collect()
}

/// 按变体转换整份导出内容；`Keep` 返回 `None`（调用方用原件，免一次克隆）。
pub(crate) fn convert_content(
    content: &Exportable,
    variant: HanVariant,
) -> Result<Option<Exportable>, ExportError> {
    let Some(cc) = converter(variant)? else {
        return Ok(None);
    };
    Ok(Some(match content {
        Exportable::Text(text) => Exportable::Text(cc.convert(text)),
        Exportable::Segments(segments) => Exportable::Segments(
            segments
                .iter()
                .map(|segment| {
                    let mut segment = segment.clone();
                    segment.text = cc.convert(&segment.text);
                    segment.translation = segment.translation.as_deref().map(|t| cc.convert(t));
                    segment
                })
                .collect(),
        ),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_to_many_characters_follow_the_word_they_are_in() {
        for (traditional, simplified) in [
            ("皇后在後面", "皇后在后面"),
            ("頭髮發現", "头发发现"),
            ("乾隆皇帝喝乾杯", "乾隆皇帝喝干杯"),
            ("麵條和面子", "面条和面子"),
            ("瞭解一下瞭望塔", "了解一下瞭望塔"),
            ("復習複雜的覆蓋", "复习复杂的覆盖"),
            ("他們討論著看著名單", "他们讨论着看着名单"),
            ("睡著了還跟著走", "睡着了还跟着走"),
            ("著名的原著和著作", "著名的原著和著作"),
            ("顯著提高", "显著提高"),
            (
                "討論著名的作品，結合著作來講",
                "讨论著名的作品，结合著作来讲",
            ),
            ("配合著音樂，笑著稱讚他", "配合着音乐，笑着称赞他"),
            ("他著有三本書，看著有趣", "他著有三本书，看着有趣"),
        ] {
            assert_eq!(to_simplified(traditional), simplified);
        }
    }

    #[test]
    fn simplified_text_stays_as_it_is() {
        let text = "乾隆年间的土著，著名的论著，什么都显著，看着皇后的后面，瞭望塔，慰藉";
        assert_eq!(to_simplified(text), text);
    }
}
