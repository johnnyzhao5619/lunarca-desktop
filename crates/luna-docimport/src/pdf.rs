//! PDF → 逐页文字，每页前一行页标（ADR-164 ⑧ ⑬）。
//!
//! 取字用 `pdf-extract`；文字按 PDF 里的换行原样保留，不猜段落。页标的文字由调用方按界面语言
//! 给出（[`crate::ConvertHost::page_marker`]）。没有文字层的页由调用方识别好，把结果交进来。

use std::collections::BTreeMap;

use crate::{ConvertHost, Converted, DocImportError, DocWarning};

/// 一页的可见字符少于这么多 → 几乎没有文字，要识别；全篇平均少于这么多又没法识别 → 判为扫描件。
const SCANNED_CHARS_PER_PAGE: usize = 20;
/// 全篇平均少于这么多 → 内容多半是图片：能识别就把字少的页都认一遍，不能就只提示（真机 2026-10-19：浏览器打印的网页每页只有
/// 页眉页脚那 40 个字，正文是一整张图）。
const SPARSE_CHARS_PER_PAGE: usize = 100;

/// 读出来的 PDF 文字层。先看哪几页要识别（[`Self::to_recognize`]），再连同识别结果一起转换
/// （[`Self::convert`]）——分两步，是为了只解析一次。
pub struct PdfPages {
    /// 逐页文字；`pdf-extract` 碰到读不了的页就停，所以可能比 `total` 短。
    pages: Vec<String>,
    total: usize,
}

impl PdfPages {
    /// 逐页取字。
    ///
    /// # Errors
    /// 文件损坏或有打开密码时返回 [`DocImportError`]。
    pub fn read(bytes: &[u8]) -> Result<Self, DocImportError> {
        let mut doc = pdf_extract::Document::load_mem(bytes)
            .map_err(|e| DocImportError::Corrupt(e.to_string()))?;
        if doc.is_encrypted() && doc.decrypt("").is_err() {
            // 只有「打开密码」解不开；只设了权限密码的 PDF 用空密码即可读。
            return Err(DocImportError::Encrypted);
        }
        let total = doc.get_pages().len();
        let pages = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem_by_pages(bytes))
            .map_err(|_| DocImportError::Corrupt("pdf-extract panicked".into()))?
            .map_err(|e| DocImportError::Corrupt(e.to_string()))?;
        Ok(Self {
            pages: pages.iter().map(|page| normalize(page)).collect(),
            total,
        })
    }

    /// 几乎没有文字、要先识别的页（从 1 起）。全篇字都很少时放宽：浏览器打印的网页每页还剩
    /// 页眉页脚那几十个字，正文是一整张图。
    #[must_use]
    pub fn to_recognize(&self) -> Vec<usize> {
        let count = |page: usize| self.pages.get(page - 1).map_or(0, |text| visible(text));
        let limit =
            if (1..=self.total).map(count).sum::<usize>() < SPARSE_CHARS_PER_PAGE * self.total {
                SPARSE_CHARS_PER_PAGE
            } else {
                SCANNED_CHARS_PER_PAGE
            };
        (1..=self.total)
            .filter(|page| count(*page) < limit)
            .collect()
    }

    /// 转成 Markdown。`recognized` = 识别过的页 → 认出的文字（没认出就是空串）；没识别过就传空表。
    ///
    /// # Errors
    /// 没识别过而全篇几乎没有文字（[`DocImportError::NoTextLayer`]），或识别过仍一个字都没有
    /// （[`DocImportError::NothingRecognized`]）。
    pub fn convert(
        &self,
        recognized: &BTreeMap<usize, String>,
        host: &mut dyn ConvertHost,
    ) -> Result<Converted, DocImportError> {
        let mut sections = Vec::with_capacity(self.total);
        let (mut from_image, mut empty) = (Vec::new(), Vec::new());
        let mut unreadable = None;
        let mut total_visible = 0;
        for page in 1..=self.total {
            let own = self.pages.get(page - 1).map(|text| text.trim());
            let text = match (recognized.get(&page), own) {
                // 页上原有的字是准的：认出的多出一倍以上，才说明正文在图里。
                (Some(found), own) if visible(found) > 2 * own.map_or(0, visible) => {
                    from_image.push(page);
                    found.trim()
                }
                (None, None) => {
                    unreadable = Some(DocWarning::PagesUnreadable {
                        from: page,
                        total: self.total,
                    });
                    break;
                }
                (_, own) => own.unwrap_or_default(),
            };
            total_visible += visible(text);
            let marker = host.page_marker(page);
            sections.push(if text.is_empty() {
                empty.push(page);
                marker
            } else {
                format!("{marker}\n\n{}", guard_line_starts(text))
            });
        }

        let mut warnings = Vec::new();
        if recognized.is_empty() {
            if self.total == 0 || total_visible < SCANNED_CHARS_PER_PAGE * self.total {
                return Err(DocImportError::NoTextLayer);
            }
            if total_visible < SPARSE_CHARS_PER_PAGE * self.total {
                warnings.push(DocWarning::MostlyImages);
            }
        } else if total_visible == 0 {
            return Err(DocImportError::NothingRecognized);
        }
        if !from_image.is_empty() {
            warnings.push(DocWarning::RecognizedText { pages: from_image });
        }
        if !empty.is_empty() {
            warnings.push(DocWarning::PagesWithoutText { pages: empty });
        }
        warnings.extend(unreadable);
        Ok(Converted {
            markdown: sections.join("\n\n"),
            warnings,
            ..Converted::default()
        })
    }
}

/// 看得见的字符数（空白不算）。
fn visible(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

/// 部分字体把汉字映射成康熙部首（「一」→「⼀」）、把 fi 写成连字：只把这几段逐字做 NFKC。
/// 整篇 NFKC 会把全角标点（「，」「：」）改成半角，不能用。
fn normalize(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\u{2E80}'..='\u{2EFF}' | '\u{2F00}'..='\u{2FDF}' | '\u{FB00}'..='\u{FB06}')
        {
            out.extend(std::iter::once(ch).nfkc());
        } else {
            out.push(ch);
        }
    }
    out
}

/// 行首的 `#` `>` `|` 在 Markdown 里会变成标题、引用、表格：PDF 里的文字原样，转义它们。
fn guard_line_starts(text: &str) -> String {
    text.lines()
        .map(|line| {
            let indent = line.len() - line.trim_start().len();
            let (lead, rest) = line.split_at(indent);
            match rest.chars().next() {
                Some('#' | '>' | '|') => format!("{lead}\\{rest}"),
                _ => line.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kangxi_radicals_and_ligatures_are_normalized_but_fullwidth_punctuation_stays() {
        assert_eq!(normalize("这是⼀段，说明：ﬁrst"), "这是一段，说明：first");
    }

    #[test]
    fn markdown_line_starts_are_guarded() {
        assert_eq!(
            guard_line_starts("# 不是标题\n  > 不是引用\n| 不是表格\n正文 # 不动"),
            "\\# 不是标题\n  \\> 不是引用\n\\| 不是表格\n正文 # 不动"
        );
    }

    #[test]
    fn garbage_is_corrupt() {
        assert!(matches!(
            PdfPages::read(b"%PDF-1.4 nope"),
            Err(DocImportError::Corrupt(_))
        ));
    }

    /// 每页一段文字的 PDF；空串 = 那一页什么字都没有（扫描页）。
    fn pdf(pages: &[&str]) -> PdfPages {
        use pdf_extract::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.5");
        let tree = doc.new_object_id();
        let font = doc.add_object(
            dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
        );
        let kids: Vec<Object> = pages
            .iter()
            .map(|text| {
                let ops = format!("BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
                let content = doc.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
                let page = dictionary! {
                    "Type" => "Page",
                    "Parent" => tree,
                    "Contents" => content,
                    "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
                    "MediaBox" => vec![0.into(), 0.into(), 595.into(), 842.into()],
                };
                doc.add_object(page).into()
            })
            .collect();
        doc.objects.insert(
            tree,
            dictionary! { "Type" => "Pages", "Count" => pages.len() as i64, "Kids" => kids }.into(),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        PdfPages::read(&bytes).unwrap()
    }

    fn found(pages: &[(usize, &str)]) -> BTreeMap<usize, String> {
        pages
            .iter()
            .map(|(page, text)| (*page, (*text).to_owned()))
            .collect()
    }

    fn convert(pdf: &PdfPages, recognized: &[(usize, &str)]) -> Result<Converted, DocImportError> {
        pdf.convert(&found(recognized), &mut |_: usize, _: &str| String::new())
    }

    /// 约 250 个可见字符，像一页正常的正文。
    const LONG: &str =
        "This page has a real text layer that is long enough to be trusted, so nobody \
                        needs to look at the picture behind it at all. It goes on for a while, the \
                        way an ordinary page of an ordinary document does, with sentence after \
                        sentence about shelves, counting sheets and who signs what at the end.";

    /// 正文正常的 PDF 只认几乎没字的页；标题页这种短的不动。
    #[test]
    fn only_nearly_empty_pages_need_recognition_in_a_text_pdf() {
        let pages = pdf(&[LONG, LONG, LONG, "Chapter 2: Warehouse rules", "", "7"]);
        assert_eq!(pages.to_recognize(), [5, 6]);
    }

    /// 整篇字都很少（浏览器打印的网页只剩页眉页脚）：每个字少的页都要认。
    #[test]
    fn sparse_pdfs_send_every_short_page() {
        let header = "example.com/post 12/23/26, 9:41 PM Page 1 of 3";
        assert_eq!(pdf(&[header, LONG, header, ""]).to_recognize(), [1, 3, 4]);
    }

    #[test]
    fn recognized_pages_keep_their_page_markers_and_are_named() {
        let converted =
            convert(&pdf(&[LONG, "", ""]), &[(2, "# 第三章\n每月盘点"), (3, "")]).unwrap();
        assert_eq!(
            converted.markdown,
            format!(
                "[1](#page=1)\n\n{LONG}\n\n[2](#page=2)\n\n\\# 第三章\n每月盘点\n\n[3](#page=3)"
            )
        );
        assert_eq!(
            converted.warnings,
            [
                DocWarning::RecognizedText { pages: vec![2] },
                DocWarning::PagesWithoutText { pages: vec![3] }
            ]
        );
    }

    /// 页上原有的字是准的：识别没多认出多少时留原文字。
    #[test]
    fn the_text_layer_wins_unless_recognition_found_much_more() {
        let pages = pdf(&["Scanned by X", "Scanned by Y"]);
        let much_more = "a whole page of recognized words that the text layer never had";
        let converted = convert(&pages, &[(1, "Scanned bv X l0"), (2, much_more)]).unwrap();
        assert_eq!(
            converted.markdown,
            format!("[1](#page=1)\n\nScanned by X\n\n[2](#page=2)\n\n{much_more}")
        );
        assert_eq!(
            converted.warnings,
            [DocWarning::RecognizedText { pages: vec![2] }]
        );
    }

    /// 认过了还是一个字都没有，与「这里认不了」是两回事。
    #[test]
    fn nothing_recognized_is_not_the_same_as_cannot_recognize() {
        let pages = pdf(&["", ""]);
        assert_eq!(
            convert(&pages, &[(1, ""), (2, " \n")]),
            Err(DocImportError::NothingRecognized)
        );
        assert_eq!(convert(&pages, &[]), Err(DocImportError::NoTextLayer));
    }

    /// 不能识别的地方照旧：字少的提示多半是图片，个别空页点名。
    #[test]
    fn without_recognition_sparse_and_empty_pages_are_only_reported() {
        let converted = convert(
            &pdf(&[
                "example.com/post 12/23/26, 9:41 PM Page 1 of 2 - printed",
                "",
            ]),
            &[],
        )
        .unwrap();
        assert_eq!(
            converted.warnings,
            [
                DocWarning::MostlyImages,
                DocWarning::PagesWithoutText { pages: vec![2] }
            ]
        );
    }

    /// `pdf-extract` 半路停下时，后面的页也交给识别；没有识别就如实说读不出来。
    #[test]
    fn pages_the_extractor_gave_up_on_can_still_be_recognized() {
        let pages = PdfPages {
            pages: vec![LONG.repeat(2)],
            total: 3,
        };
        assert_eq!(pages.to_recognize(), [2, 3]);
        let converted = convert(&pages, &[(2, "后面的字"), (3, "还有")]).unwrap();
        assert!(converted.markdown.ends_with("[3](#page=3)\n\n还有"));
        assert_eq!(
            converted.warnings,
            [DocWarning::RecognizedText { pages: vec![2, 3] }]
        );
        assert_eq!(
            convert(&pages, &[]).unwrap().warnings,
            [DocWarning::PagesUnreadable { from: 2, total: 3 }]
        );
    }
}
