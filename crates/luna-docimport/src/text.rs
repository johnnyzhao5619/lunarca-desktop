//! 文本解码（ADR-164 ⑤）：BOM → 无 BOM 的 UTF-16 → 严格 UTF-8 → chardetng 猜测。

use encoding_rs::{Encoding, EUC_KR, GBK, UTF_16BE, UTF_16LE};

/// 只看开头这么多字节判断无 BOM 的 UTF-16（够判断，又不必扫完整个文件）。
const UTF16_PROBE_BYTES: usize = 4096;

/// 把文本文件的字节解成字符串；第二个值为真表示有字节解不出、被替换成了 �。
///
/// `reads_chinese`：用户用中文界面。极短的文件认不准是哪种语言时据此偏向中文。
#[must_use]
pub fn decode_text(bytes: &[u8], reads_chinese: bool) -> (String, bool) {
    if let Some((encoding, bom_len)) = Encoding::for_bom(bytes) {
        let (text, lossy) = encoding.decode_without_bom_handling(&bytes[bom_len..]);
        return (text.into_owned(), lossy);
    }
    // 无 BOM 的 UTF-16 先于 UTF-8：拉丁字符的 UTF-16 字节恰好也是合法 UTF-8（夹着零字节），
    // 而真正的 UTF-8 文本里几乎不会有零字节。
    if let Some(encoding) = utf16_without_bom(bytes) {
        let (text, lossy) = encoding.decode_without_bom_handling(bytes);
        return (text.into_owned(), lossy);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        return (text.to_owned(), false);
    }
    let encoding = {
        let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
        detector.feed(bytes, true);
        detector.guess(None, chardetng::Utf8Detection::Allow)
    };
    let encoding = if reads_chinese && is_plain_simplified_chinese(bytes, encoding) {
        GBK
    } else {
        encoding
    };
    let (text, lossy) = encoding.decode_without_bom_handling(bytes);
    (text.into_owned(), lossy)
}

/// 二三十字节的中文，统计猜测分不清，会认成日文、韩文或单字节编码。汉字全是 GB2312 一级常用字、
/// 别无他物时就按中文算：日文的假名、繁体的常用字、西文的单个重音字母都落在这个范围之外。
/// 韩文音节也在范围内，猜成韩文且整篇都是音节的不改判。全是汉字的极短日文（EUC-JP）按字节分不开，
/// 所以只对中文界面的用户这样做。
fn is_plain_simplified_chinese(bytes: &[u8], guessed: &'static Encoding) -> bool {
    let mut hanzi = 0;
    let mut all_hangul = true;
    let mut rest = bytes;
    while let Some((&lead, tail)) = rest.split_first() {
        if lead.is_ascii() {
            rest = tail;
            continue;
        }
        match (lead, tail.first()) {
            (0xB0..=0xD7, Some(0xA1..=0xFE)) => {
                hanzi += 1;
                all_hangul &= lead <= 0xC8;
            }
            // 全角标点与全角字母数字。
            (0xA1 | 0xA3, Some(0xA1..=0xFE)) => {}
            _ => return false,
        }
        rest = &tail[1..];
    }
    hanzi >= 2 && !(guessed == EUC_KR && all_hangul)
}

/// 按给定字符集（如 HTTP 响应头里的 `charset=`）解码；没给或认不出时走 [`decode_text`] 的猜测。
#[must_use]
pub fn decode_with_charset(charset: Option<&str>, bytes: &[u8]) -> String {
    match charset.and_then(|label| Encoding::for_label(label.trim().trim_matches('"').as_bytes())) {
        Some(encoding) => encoding.decode(bytes).0.into_owned(),
        None => decode_text(bytes, false).0,
    }
}

/// 无 BOM 的 UTF-16：拉丁与常用标点在 UTF-16 里每两个字节就有一个零字节，落在偶数位是大端、
/// 奇数位是小端。chardetng 刻意不管 UTF-16，这一层只能自己判断。
fn utf16_without_bom(bytes: &[u8]) -> Option<&'static Encoding> {
    let probe = &bytes[..bytes.len().min(UTF16_PROBE_BYTES)];
    let pairs = probe.len() / 2;
    if pairs < 2 {
        return None;
    }
    let even = probe.iter().step_by(2).filter(|b| **b == 0).count();
    let odd = probe.iter().skip(1).step_by(2).filter(|b| **b == 0).count();
    // 三成以上的字符带零字节、另一侧几乎没有：真正的 8 位编码文本里不会出现这种分布。
    let threshold = pairs * 3 / 10;
    if odd > threshold && even * 10 < odd {
        Some(UTF_16LE)
    } else if even > threshold && odd * 10 < even {
        Some(UTF_16BE)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_with_and_without_bom() {
        assert_eq!(
            decode_text("中文 abc".as_bytes(), true),
            ("中文 abc".to_owned(), false)
        );
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend_from_slice("访谈".as_bytes());
        assert_eq!(decode_text(&bom, true), ("访谈".to_owned(), false));
    }

    #[test]
    fn utf16_with_bom_and_without() {
        // encoding_rs 不往 UTF-16 编码，字节手工拼。
        let text = "Hello, 世界 — interview notes";
        let le: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let mut le_bom = vec![0xFF, 0xFE];
        le_bom.extend_from_slice(&le);
        assert_eq!(decode_text(&le_bom, true).0, text);
        assert_eq!(decode_text(&le, true).0, text);
        assert_eq!(decode_text(&be, true).0, text);
    }

    #[test]
    fn gb18030_and_big5_are_guessed() {
        let simplified = "今天我们聊一聊怎么把视频脚本写得更顺口，开头先抛一个问题。";
        let (gbk, _, _) = encoding_rs::GB18030.encode(simplified);
        assert_eq!(decode_text(&gbk, true), (simplified.to_owned(), false));
        let traditional = "今天我們聊一聊怎麼把影片腳本寫得更順口，開頭先拋一個問題。";
        let (big5, _, _) = encoding_rs::BIG5.encode(traditional);
        assert_eq!(decode_text(&big5, true), (traditional.to_owned(), false));
    }

    /// 二三十字节的中文表格，统计猜测会认成日文、韩文或单字节编码。
    #[test]
    fn a_very_short_chinese_table_is_not_mistaken_for_another_language() {
        for text in [
            "品名,单价\n恒温柜,8400\n",
            "产品,数量\n",
            "姓名,电话\n张三,138\n",
            "日期,金额\n三月,45\n",
            "课程,老师\n数学,陈\n",
            "已签合同",
        ] {
            let (gbk, _, _) = encoding_rs::GBK.encode(text);
            assert_eq!(decode_text(&gbk, true), (text.to_owned(), false), "{text}");
        }
    }

    /// 全是汉字的极短日文按字节分不开：不用中文界面的人，认法和以前一样。
    #[test]
    fn only_people_reading_chinese_get_the_chinese_preference() {
        let (bytes, _, _) = encoding_rs::EUC_JP.encode("氏名,電話,部署\n");
        assert_eq!(decode_text(&bytes, false).0, "氏名,電話,部署\n");
        assert_ne!(decode_text(&bytes, true).0, "氏名,電話,部署\n");
    }

    /// 上一条放宽之后，别的语言的短文件照旧认得对。
    #[test]
    fn short_files_in_other_languages_keep_their_encoding() {
        for (encoding, text) in [
            (encoding_rs::EUC_JP, "氏名,電話\n田中さん,03\n"),
            (encoding_rs::SHIFT_JIS, "氏名,電話\n田中さん,03\n"),
            (encoding_rs::EUC_KR, "이름,전화\n김철수,02\n"),
            (encoding_rs::EUC_KR, "회의는 오후 세 시입니다."),
            (encoding_rs::BIG5, "姓名,電話\n陳先生,02\n"),
            (encoding_rs::WINDOWS_1252, "Prénom;Téléphone\nÉlodie;03\n"),
            (encoding_rs::WINDOWS_1251, "Имя,Телефон\nИван,03\n"),
        ] {
            let (bytes, _, _) = encoding.encode(text);
            for reads_chinese in [true, false] {
                let decoded = decode_text(&bytes, reads_chinese).0;
                assert_eq!(decoded, text, "{}", encoding.name());
            }
        }
    }
}
