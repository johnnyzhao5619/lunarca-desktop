//! PowerPoint（.pptx）→ 每张一节 Markdown（ADR-164 ⑪）。
//!
//! 形状按文件里的次序读（那就是 PowerPoint 的朗读顺序），标题占位符提到最前作这一节的标题；页脚、
//! 日期、编号与自动字段不算内容。图表、SmartArt、音视频等带不进来的，按第几张记成 [`DocWarning`]。

use std::collections::HashMap;

use quick_xml::events::BytesStart;

use crate::ooxml::{
    attr, escape_attr, escape_text, for_each_node, image_tag, render, resolve_part, to_markdown,
    Block, ImageSink, Node, Package, Para, Rel,
};
use crate::{push_warning, ConvertHost, Converted, DocImportError, DocWarning};

/// 列表的编号键（[`Block::Para`] 的 `list`）：演示文稿没有编号表，直接写明有序还是无序。
const ORDERED: &str = "ol";
const BULLETED: &str = "ul";

pub(crate) fn convert(
    bytes: &[u8],
    host: &mut dyn ConvertHost,
) -> Result<Converted, DocImportError> {
    const MAIN: &str = "ppt/presentation.xml";
    let mut package = Package::open(bytes)?;
    let main = package
        .text(MAIN)?
        .ok_or_else(|| DocImportError::Corrupt(MAIN.into()))?;
    let rels = package.rels(MAIN)?;
    let mut images = ImageSink::default();
    let mut warnings = Vec::new();
    let (mut hidden, mut dropped) = (Vec::new(), Vec::new());
    let mut sections = Vec::new();
    let mut has_content = false;
    for (index, rel_id) in slide_ids(&main)?.iter().enumerate() {
        let number = index + 1;
        let part = rels
            .get(rel_id)
            .map(|rel| resolve_part("ppt", &rel.target))
            .ok_or_else(|| DocImportError::Corrupt(format!("slide {number}")))?;
        let slide = read_page(&mut package, &part, &mut images, host, &mut warnings)?;
        let mut html = slide.html;
        let target = |kind: &str| slide.rels.values().find(|rel| rel.kind.ends_with(kind));
        if let Some(rel) = target("/notesSlide") {
            let part = resolve_part(parent(&part), &rel.target);
            let notes = read_page(&mut package, &part, &mut images, host, &mut warnings)?.html;
            if !notes.is_empty() {
                html.push_str(&format!(
                    "<blockquote><p><strong>{}</strong></p>{notes}</blockquote>",
                    escape_text(&host.notes_label())
                ));
            }
        }
        if target("/comments").is_some() {
            push_warning(&mut warnings, DocWarning::CommentsDropped);
        }
        if slide.hidden {
            hidden.push(number);
        }
        if slide.dropped {
            dropped.push(number);
        }
        let body = to_markdown(&html, &mut warnings);
        has_content |= !slide.title.is_empty() || !body.is_empty();
        let label = escape_text(&host.slide_label(number));
        let heading = if slide.title.is_empty() {
            format!("<h2>{label}</h2>")
        } else {
            format!("<h2>{label} · {}</h2>", slide.title)
        };
        sections.push(to_markdown(&heading, &mut warnings));
        if !body.is_empty() {
            sections.push(body);
        }
    }
    if !has_content {
        return Err(DocImportError::Empty);
    }
    if !hidden.is_empty() {
        warnings.push(DocWarning::HiddenSlides { slides: hidden });
    }
    if !dropped.is_empty() {
        warnings.push(DocWarning::SlideObjectsDropped { slides: dropped });
    }
    Ok(Converted {
        title: None,
        markdown: sections.join("\n\n"),
        warnings,
        images: images.images,
    })
}

fn parent(part: &str) -> &str {
    part.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// 放映顺序里每张幻灯片的关系 id（文件名里的编号不是顺序）。
fn slide_ids(xml: &str) -> Result<Vec<String>, DocImportError> {
    let mut ids = Vec::new();
    for_each_node(xml, |node| {
        if let Node::Open(e, _) = node {
            if e.name().as_ref() == b"p:sldId" {
                // 它有两个 id：`id` 是编号，带前缀的 `r:id` 才是关系。
                let rel = e
                    .attributes()
                    .flatten()
                    .find(|a| a.key.prefix().is_some() && a.key.local_name().as_ref() == b"id");
                ids.extend(rel.map(|a| String::from_utf8_lossy(&a.value).into_owned()));
            }
        }
    })?;
    Ok(ids)
}

/// 一张幻灯片或它的备注页。
struct Page {
    /// 标题占位符里的文字（已转义，一行）；没有为空。
    title: String,
    html: String,
    rels: HashMap<String, Rel>,
    hidden: bool,
    /// 有带不进来的对象。
    dropped: bool,
}

fn read_page(
    package: &mut Package<'_>,
    part: &str,
    images: &mut ImageSink,
    host: &mut dyn ConvertHost,
    warnings: &mut Vec<DocWarning>,
) -> Result<Page, DocImportError> {
    let xml = package
        .text(part)?
        .ok_or_else(|| DocImportError::Corrupt(part.to_owned()))?;
    let rels = package.rels(part)?;
    let mut walker = Walker::new(&rels);
    walker.run(&xml)?;
    let Walker {
        blocks,
        image_rels,
        title,
        hidden,
        dropped,
        merged,
        ..
    } = walker;
    if merged {
        push_warning(warnings, DocWarning::TableFlattened);
    }
    let html = render(&blocks, |_| None, |list, _| list == ORDERED);
    let html = images.place(
        package,
        html,
        &image_rels,
        &rels,
        parent(part),
        &mut |index, ext| host.image_link(index, ext),
        warnings,
    )?;
    Ok(Page {
        title: title.trim().to_owned(),
        html,
        rels,
        hidden,
        dropped,
    })
}

/// 一段自己写明的要点符号。
#[derive(Clone, Copy, Default, PartialEq)]
enum Bullet {
    #[default]
    Inherited,
    None,
    Symbol,
    Number,
}

#[derive(Default)]
struct Run {
    bold: bool,
    italic: bool,
    link: Option<String>,
    html: String,
}

struct Walker<'r> {
    rels: &'r HashMap<String, Rel>,
    blocks: Vec<Block>,
    image_rels: Vec<String>,
    title: String,
    hidden: bool,
    /// 在读备注页：它的正文占位符默认不带要点符号。
    notes: bool,
    dropped: bool,
    merged: bool,
    depth: usize,
    /// 正在跳过的子树起点深度。
    skip_from: Option<usize>,
    /// 当前形状的占位符类型；普通文本框为 `None`。
    kind: Option<String>,
    alt: String,
    /// 当前形状里的段落，形状读完才知道要不要按列表排。
    paras: Vec<(String, u8, Bullet)>,
    para: Option<Para>,
    bullet: Bullet,
    run: Option<Run>,
    in_text: bool,
    /// 在图片或形状的填充里（段落符号、表格底纹里的图不算内容）。
    in_fill: bool,
    rows: Vec<Vec<String>>,
    cell: Option<String>,
    /// 被左边或上面的格子合并掉的格：里面可能留着看不见的旧字。
    covered: bool,
}

impl<'r> Walker<'r> {
    fn new(rels: &'r HashMap<String, Rel>) -> Self {
        Self {
            rels,
            blocks: Vec::new(),
            image_rels: Vec::new(),
            title: String::new(),
            hidden: false,
            notes: false,
            dropped: false,
            merged: false,
            depth: 0,
            skip_from: None,
            kind: None,
            alt: String::new(),
            paras: Vec::new(),
            para: None,
            bullet: Bullet::Inherited,
            run: None,
            in_text: false,
            in_fill: false,
            rows: Vec::new(),
            cell: None,
            covered: false,
        }
    }

    fn run(&mut self, xml: &str) -> Result<(), DocImportError> {
        for_each_node(xml, |node| match node {
            Node::Open(e, empty) => {
                if !empty {
                    self.depth += 1;
                }
                if self.skip_from.is_none() {
                    self.open(&e, empty);
                }
            }
            Node::Close(name, empty) => {
                if self.skip_from.is_none() {
                    self.close(&name);
                }
                if !empty {
                    if self.skip_from == Some(self.depth) {
                        self.skip_from = None;
                    }
                    self.depth = self.depth.saturating_sub(1);
                }
            }
            Node::Text(text) => {
                if let (None, true, Some(run)) = (self.skip_from, self.in_text, &mut self.run) {
                    run.html.push_str(&escape_text(&text));
                }
            }
        })
    }

    fn is_title(&self) -> bool {
        matches!(self.kind.as_deref(), Some("title" | "ctrTitle"))
    }

    fn open(&mut self, e: &BytesStart<'_>, empty: bool) {
        match e.name().as_ref() {
            b"p:sld" => self.hidden = !flag(e, b"show", true),
            b"p:notes" => self.notes = true,
            // 备用画面是给不认得新功能的旧版看的；自动字段是编号与日期。
            b"mc:Fallback" | b"a:fld" => {
                if !empty {
                    self.skip_from = Some(self.depth);
                }
            }
            b"p:cNvPr" => self.alt = attr(e, b"descr").unwrap_or_default(),
            b"p:ph" => self.kind = Some(attr(e, b"type").unwrap_or_else(|| "obj".into())),
            b"p:spPr" | b"p:blipFill" => self.in_fill = !empty,
            b"a:blip" if self.in_fill => {
                // 只链接、不随文件保存的图片没有 `embed`，占位换不出图，按没带进来算。
                self.image_rels.push(attr(e, b"embed").unwrap_or_default());
                let tag = image_tag(self.image_rels.len() - 1, &escape_attr(self.alt.trim()));
                self.push_block(tag, None);
            }
            b"a:videoFile" | b"a:audioFile" | b"a:quickTimeFile" | b"a:wavAudioFile"
            | b"p:contentPart" | b"a14:m" => self.dropped = true,
            b"a:graphicData" => {
                self.dropped |= !attr(e, b"uri").is_some_and(|uri| uri.ends_with("/table"));
            }
            b"a:tbl" => self.rows.clear(),
            b"a:tr" => self.rows.push(Vec::new()),
            b"a:tc" => {
                self.cell = Some(String::new());
                self.covered = flag(e, b"hMerge", false) || flag(e, b"vMerge", false);
                self.merged |= [b"gridSpan".as_slice(), b"rowSpan"]
                    .iter()
                    .any(|span| attr(e, span).is_some_and(|n| n != "1"));
            }
            b"a:p" => {
                self.para = Some(Para::default());
                self.bullet = Bullet::Inherited;
            }
            b"a:pPr" => {
                if let Some(para) = &mut self.para {
                    para.level = attr(e, b"lvl").and_then(|v| v.parse().ok()).unwrap_or(0);
                }
            }
            b"a:buNone" => self.bullet = Bullet::None,
            b"a:buChar" | b"a:buBlip" => self.bullet = Bullet::Symbol,
            b"a:buAutoNum" => self.bullet = Bullet::Number,
            b"a:r" => self.run = Some(Run::default()),
            b"a:rPr" => {
                if let Some(run) = &mut self.run {
                    run.bold = flag(e, b"b", false);
                    run.italic = flag(e, b"i", false);
                }
            }
            b"a:hlinkClick" => {
                if let Some(run) = &mut self.run {
                    run.link = attr(e, b"id")
                        .and_then(|id| self.rels.get(&id))
                        .filter(|rel| rel.external)
                        .map(|rel| rel.target.clone());
                }
            }
            b"a:t" => self.in_text = !empty,
            b"a:br" => {
                if let Some(para) = &mut self.para {
                    para.push_run(false, false, "<br>".into());
                }
            }
            _ => {}
        }
    }

    fn close(&mut self, name: &[u8]) {
        match name {
            b"p:spPr" | b"p:blipFill" => self.in_fill = false,
            b"a:t" => self.in_text = false,
            b"a:r" => self.finish_run(),
            b"a:p" => self.finish_para(),
            b"a:tc" => {
                if let (Some(cell), Some(row)) = (self.cell.take(), self.rows.last_mut()) {
                    row.push(cell);
                }
            }
            b"a:tbl" => self
                .blocks
                .push(Block::Table(std::mem::take(&mut self.rows))),
            b"p:sp" => {
                self.finish_shape();
                self.kind = None;
            }
            _ => {}
        }
    }

    fn finish_run(&mut self) {
        let plain = self.is_title();
        let (Some(run), Some(para)) = (self.run.take(), &mut self.para) else {
            return;
        };
        if plain {
            para.push_run(false, false, run.html);
            return;
        }
        if let Some(link) = &run.link {
            para.push_raw(format!("<a href=\"{}\">", escape_attr(link)));
        }
        para.push_run(run.bold, run.italic, run.html);
        if run.link.is_some() {
            para.push_raw("</a>".into());
        }
    }

    fn finish_para(&mut self) {
        let Some(para) = self.para.take() else {
            return;
        };
        let html = para.inline_html();
        if html.is_empty() {
            return;
        }
        match &mut self.cell {
            Some(_) if self.covered => {}
            Some(cell) => {
                if !cell.is_empty() {
                    cell.push_str("<br>");
                }
                cell.push_str(&html);
            }
            None => self.paras.push((html, para.level, self.bullet)),
        }
    }

    fn finish_shape(&mut self) {
        let paras = std::mem::take(&mut self.paras);
        if self.is_title() {
            for (html, ..) in paras {
                if !self.title.is_empty() {
                    self.title.push(' ');
                }
                self.title.push_str(&html.replace("<br>", " "));
            }
            return;
        }
        if matches!(self.kind.as_deref(), Some("dt" | "ftr" | "hdr" | "sldNum")) {
            return;
        }
        // shortcut: 不沿版式与母版解析要点符号，正文占位符里两段以上或有缩进的就按要点；遇到
        // 版式把正文的符号关掉、却没写在段落上的演示文稿时再补。
        let body = !self.notes && matches!(self.kind.as_deref(), Some("body" | "obj"));
        let several = paras.len() > 1;
        for (html, level, bullet) in paras {
            let list = match bullet {
                Bullet::Number => Some(ORDERED),
                Bullet::Symbol => Some(BULLETED),
                Bullet::Inherited if body && (several || level > 0) => Some(BULLETED),
                Bullet::Inherited | Bullet::None => None,
            };
            self.push_block(html, list.map(|list| (list.to_owned(), level)));
        }
    }

    fn push_block(&mut self, html: String, list: Option<(String, u8)>) {
        self.blocks.push(Block::Para {
            style: None,
            list,
            html,
        });
    }
}

/// `b="1"` 这类开关属性；没写为 `default`。
fn flag(e: &BytesStart<'_>, name: &[u8], default: bool) -> bool {
    attr(e, name).map_or(default, |v| v != "0" && v != "false")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ooxml::zip_of;
    use crate::DocWarning;

    const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
                      xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
                      xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" \
                      xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"";
    const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    /// 按界面语言写字的宿主：图片链接是 `a/<序号>.<扩展名>`。
    struct Host;
    impl ConvertHost for Host {
        fn image_link(&mut self, index: usize, ext: &str) -> String {
            format!("a/{index}.{ext}")
        }
        fn page_marker(&mut self, _: usize) -> String {
            unreachable!("PPT 没有页标")
        }
        fn slide_label(&mut self, slide: usize) -> String {
            format!("第 {slide} 张")
        }
        fn notes_label(&mut self) -> String {
            "备注".into()
        }
    }

    /// 一份演示文稿：`slides` 按放映顺序给出（文件名故意倒着编号），`parts` 是别的零件。
    #[derive(Default)]
    struct Deck {
        slides: Vec<(String, String)>,
        parts: Vec<(String, Vec<u8>)>,
    }

    impl Deck {
        /// 加一张：`attrs` 写在 `<p:sld>` 上，`shapes` 是形状树的内容，`rels` 是它的关系。
        fn slide(mut self, attrs: &str, shapes: &str, rels: &str) -> Self {
            self.slides.push((
                format!(
                    "<p:sld {NS} {attrs}><p:cSld><p:spTree>{shapes}</p:spTree></p:cSld></p:sld>"
                ),
                format!("<Relationships>{rels}</Relationships>"),
            ));
            self
        }

        fn part(mut self, name: &str, bytes: &[u8]) -> Self {
            self.parts.push((name.into(), bytes.into()));
            self
        }

        fn bytes(self) -> Vec<u8> {
            let count = self.slides.len();
            let (mut ids, mut rels) = (String::new(), String::new());
            let mut parts = self.parts;
            for (index, (slide, slide_rels)) in self.slides.into_iter().enumerate() {
                let file = count - index;
                ids.push_str(&format!(
                    "<p:sldId id=\"{}\" r:id=\"rId{file}\"/>",
                    256 + index
                ));
                rels.push_str(&format!(
                    "<Relationship Id=\"rId{file}\" Type=\"{REL}/slide\" Target=\"slides/slide{file}.xml\"/>"
                ));
                parts.push((format!("ppt/slides/slide{file}.xml"), slide.into_bytes()));
                parts.push((
                    format!("ppt/slides/_rels/slide{file}.xml.rels"),
                    slide_rels.into_bytes(),
                ));
            }
            parts.push((
                "ppt/presentation.xml".into(),
                format!(
                    "<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id=\"1\" r:id=\"rId99\"/></p:sldMasterIdLst>\
                     <p:sldIdLst>{ids}</p:sldIdLst></p:presentation>"
                )
                .into_bytes(),
            ));
            parts.push((
                "ppt/_rels/presentation.xml.rels".into(),
                format!("<Relationships>{rels}</Relationships>").into_bytes(),
            ));
            let parts: Vec<(&str, &[u8])> = parts
                .iter()
                .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
                .collect();
            zip_of(&parts)
        }

        fn convert(self) -> Converted {
            convert(&self.bytes(), &mut Host).unwrap()
        }
    }

    /// 一个带文字的形状；`ph` 是占位符类型（`""` = 普通文本框）。
    fn shape(ph: &str, paras: &str) -> String {
        let ph = match ph {
            "" => String::new(),
            "obj" => "<p:ph idx=\"1\"/>".into(),
            kind => format!("<p:ph type=\"{kind}\"/>"),
        };
        format!(
            "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"x\"/><p:nvPr>{ph}</p:nvPr></p:nvSpPr><p:spPr/>\
             <p:txBody><a:bodyPr/>{paras}</p:txBody></p:sp>"
        )
    }

    /// 一段文字；`ppr` 是 `<a:pPr …>` 整个元素（可空）。
    fn para(ppr: &str, text: &str) -> String {
        format!("<a:p>{ppr}<a:r><a:rPr lang=\"zh-CN\"/><a:t>{text}</a:t></a:r><a:endParaRPr b=\"1\"/></a:p>")
    }

    fn picture(rel: &str, alt: &str) -> String {
        format!(
            "<p:pic><p:nvPicPr><p:cNvPr id=\"4\" name=\"图片 3\" descr=\"{alt}\"/></p:nvPicPr>\
             <p:blipFill><a:blip r:embed=\"{rel}\"/></p:blipFill><p:spPr/></p:pic>"
        )
    }

    fn rel(id: &str, kind: &str, target: &str) -> String {
        format!("<Relationship Id=\"{id}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/>")
    }

    #[test]
    fn slides_follow_show_order_and_each_gets_a_numbered_section() {
        let converted = Deck::default()
            // 标题在文件里排在正文后面，也提到最前；加粗与换行不进标题。
            .slide(
                "",
                &(shape("obj", &para("", "只有一段就是段落"))
                    + &shape(
                        "ctrTitle",
                        "<a:p><a:r><a:rPr b=\"1\"/><a:t>1. 开场</a:t></a:r><a:br/><a:r><a:t>与背景</a:t></a:r></a:p>",
                    )),
                "",
            )
            .slide("", &shape("", &para("", "没有标题的一张")), "")
            .slide("", &shape("title", &para("", "收尾")), "")
            .convert();
        assert_eq!(
            converted.markdown,
            "## 第 1 张 · 1. 开场 与背景\n\n只有一段就是段落\n\n\
             ## 第 2 张\n\n没有标题的一张\n\n## 第 3 张 · 收尾"
        );
        assert!(converted.warnings.is_empty(), "{:?}", converted.warnings);
    }

    #[test]
    fn body_text_becomes_nested_lists_and_text_boxes_stay_paragraphs() {
        let body = [
            para("", "第一点"),
            para("<a:pPr lvl=\"1\"/>", "细节"),
            para("", "第二点"),
            para("<a:pPr><a:buNone/></a:pPr>", "不带符号的一句"),
            para(
                "<a:pPr><a:buFont/><a:buAutoNum type=\"arabicPeriod\"/></a:pPr>",
                "步骤一",
            ),
        ]
        .concat();
        let text_box = [
            para("", "第一行"),
            para("", "第二行"),
            para(
                "<a:pPr><a:buBlip><a:blip r:embed=\"rId9\"/></a:buBlip></a:pPr>",
                "图片符号",
            ),
        ]
        .concat();
        let converted = Deck::default()
            .slide("", &(shape("body", &body) + &shape("", &text_box)), "")
            .convert();
        assert_eq!(
            converted.markdown,
            "## 第 1 张\n\n- 第一点\n\n    - 细节\n- 第二点\n\n不带符号的一句\n\n1. 步骤一\n\n\
             第一行\n\n第二行\n\n- 图片符号"
        );
        assert!(converted.images.is_empty() && converted.warnings.is_empty());
    }

    #[test]
    fn a_list_that_starts_indented_keeps_its_text() {
        let body = para("<a:pPr lvl=\"2\"/>", "直接从第三级开始") + &para("", "回到第一级");
        let md = Deck::default()
            .slide("", &shape("body", &body), "")
            .convert()
            .markdown;
        // 前面缩进四格以上会被当成代码块。
        let lines: Vec<&str> = md
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(lines, ["## 第 1 张", "- 直接从第三级开始", "- 回到第一级"]);
    }

    #[test]
    fn emphasis_and_web_links_survive_but_slide_jumps_do_not() {
        let text = "<a:p><a:r><a:rPr b=\"1\"/><a:t>重点</a:t></a:r><a:r><a:t>见 </a:t></a:r>\
                    <a:r><a:rPr><a:hlinkClick r:id=\"rId7\"/></a:rPr><a:t>官网</a:t></a:r>\
                    <a:r><a:rPr><a:hlinkClick r:id=\"rId8\" action=\"ppaction://hlinksldjump\"/></a:rPr><a:t>第三张</a:t></a:r></a:p>";
        let rels = format!(
            "<Relationship Id=\"rId7\" Type=\"{REL}/hyperlink\" Target=\"https://example.com/a?b=1&amp;c=2\" TargetMode=\"External\"/>{}",
            rel("rId8", "slide", "slide3.xml")
        );
        let md = Deck::default()
            .slide("", &shape("", text), &rels)
            .convert()
            .markdown;
        assert!(
            md.contains("**重点**见 [官网](https://example.com/a?b=1&c=2)第三张"),
            "{md}"
        );
    }

    #[test]
    fn footers_dates_and_numbers_are_not_content() {
        let field =
            "<a:p><a:fld type=\"slidenum\"><a:rPr/><a:t>7</a:t></a:fld><a:r><a:t>正文</a:t></a:r></a:p>";
        let shapes = [
            shape("dt", &para("", "2026/12/23")),
            shape("ftr", &para("", "公司机密")),
            shape("sldNum", field),
            shape("", field),
        ]
        .concat();
        assert_eq!(
            Deck::default().slide("", &shapes, "").convert().markdown,
            "## 第 1 张\n\n正文"
        );
    }

    #[test]
    fn tables_keep_the_grid_and_say_when_cells_were_merged() {
        let cell = |attrs: &str, text: &str| {
            format!(
                "<a:tc {attrs}><a:txBody>{}</a:txBody><a:tcPr/></a:tc>",
                para("", text)
            )
        };
        let table = format!(
            "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"5\" name=\"表\"/></p:nvGraphicFramePr>\
             <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl>\
             <a:tr>{}{}</a:tr><a:tr>{}{}</a:tr></a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
            cell("", "环节"),
            cell("", "时长 | 分"),
            cell("gridSpan=\"2\"", "合并的"),
            cell("hMerge=\"1\"", "看不见的旧字"),
        );
        let converted = Deck::default().slide("", &table, "").convert();
        assert_eq!(
            converted.markdown,
            "## 第 1 张\n\n| 环节 | 时长 \\| 分 |\n| --- | --- |\n| 合并的 |  |"
        );
        assert_eq!(converted.warnings, vec![DocWarning::TableFlattened]);
    }

    #[test]
    fn a_table_after_the_title_keeps_its_own_formatting() {
        let table = "<p:graphicFrame><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl>\
                     <a:tr><a:tc><a:txBody><a:p><a:r><a:rPr b=\"1\"/><a:t>合计</a:t></a:r></a:p></a:txBody></a:tc></a:tr>\
                     </a:tbl></a:graphicData></a:graphic></p:graphicFrame>";
        let shapes = shape("title", &para("", "预算")) + table;
        let md = Deck::default().slide("", &shapes, "").convert().markdown;
        assert_eq!(md, "## 第 1 张 · 预算\n\n| **合计** |\n| --- |");
    }

    #[test]
    fn pictures_land_once_even_when_reused_on_other_slides() {
        // 两张幻灯片里同一个关系号指向不同的图；第一张的图在第二张又用了一次。
        let filled =
            "<p:sp><p:nvSpPr><p:cNvPr id=\"9\" name=\"头像\" descr=\"头像\"/><p:nvPr/></p:nvSpPr>\
                      <p:spPr><a:blipFill><a:blip r:embed=\"rId3\"/></a:blipFill></p:spPr></p:sp>";
        let converted = Deck::default()
            .slide(
                "",
                &(picture("rId2", "架构图")
                    + "<p:grpSp><p:grpSpPr/>"
                    + &picture("rId4", "")
                    + "</p:grpSp>"),
                &(rel("rId2", "image", "../media/image1.png")
                    + &rel("rId4", "image", "../media/image9.emf")),
            )
            .slide(
                "",
                &(picture("rId2", "照片") + filled),
                &(rel("rId2", "image", "../media/image2.JPG")
                    + &rel("rId3", "image", "../media/image1.png")),
            )
            .part("ppt/media/image1.png", b"PNG")
            .part("ppt/media/image2.JPG", b"JPG")
            .part("ppt/media/image9.emf", b"EMF")
            .convert();
        assert_eq!(
            converted.markdown,
            "## 第 1 张\n\n![架构图](a/0.png)\n\n## 第 2 张\n\n![照片](a/1.jpg)\n\n![头像](a/0.png)"
        );
        let bytes: Vec<&[u8]> = converted.images.iter().map(|i| &i.bytes[..]).collect();
        assert_eq!(bytes, [b"PNG", b"JPG"]);
        assert_eq!(converted.warnings, vec![DocWarning::ImagesOmitted]);
    }

    #[test]
    fn speaker_notes_follow_the_slide_in_a_quote() {
        let notes = format!(
            "<p:notes {NS}><p:cSld><p:spTree>{}{}{}</p:spTree></p:cSld></p:notes>",
            shape("sldImg", ""),
            shape("body", &(para("", "先问好") + &para("", "再讲 # 数字"))),
            shape("sldNum", &para("", "1")),
        );
        let converted = Deck::default()
            .slide(
                "",
                &shape("title", &para("", "开场")),
                &rel("rId2", "notesSlide", "../notesSlides/notesSlide1.xml"),
            )
            .slide("", &shape("title", &para("", "正题")), "")
            .part("ppt/notesSlides/notesSlide1.xml", notes.as_bytes())
            .convert();
        assert_eq!(
            converted.markdown,
            "## 第 1 张 · 开场\n\n> **备注**\n> \n> 先问好\n> \n> 再讲 # 数字\n\n## 第 2 张 · 正题"
        );
    }

    #[test]
    fn what_could_not_come_along_is_named_with_its_slide() {
        let chart = "<mc:AlternateContent><mc:Choice Requires=\"c14\"><p:graphicFrame><a:graphic>\
                     <a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"/></a:graphic></p:graphicFrame></mc:Choice>\
                     <mc:Fallback><p:sp><p:txBody><a:p><a:r><a:t>此图表不可用</a:t></a:r></a:p></p:txBody></p:sp></mc:Fallback></mc:AlternateContent>";
        let video = "<p:pic><p:nvPicPr><p:cNvPr id=\"4\" name=\"v\" descr=\"演示\"/><p:nvPr><a:videoFile r:link=\"rId2\"/></p:nvPr></p:nvPicPr>\
                     <p:blipFill><a:blip r:embed=\"rId3\"/></p:blipFill><p:spPr/></p:pic>";
        let title = |t: &str| shape("title", &para("", t));
        let converted = Deck::default()
            .slide("", &(title("图表") + chart), "")
            .slide(
                "show=\"0\"",
                &title("备用"),
                &rel("rId5", "comments", "../comments/comment1.xml"),
            )
            .slide(
                "",
                &(title("视频") + video),
                &rel("rId3", "image", "../media/image1.png"),
            )
            .part("ppt/media/image1.png", b"PNG")
            .convert();
        assert_eq!(
            converted.markdown,
            "## 第 1 张 · 图表\n\n## 第 2 张 · 备用\n\n## 第 3 张 · 视频\n\n![演示](a/0.png)"
        );
        assert_eq!(
            converted.warnings,
            vec![
                DocWarning::CommentsDropped,
                DocWarning::HiddenSlides { slides: vec![2] },
                DocWarning::SlideObjectsDropped { slides: vec![1, 3] },
            ]
        );
    }

    #[test]
    fn a_deck_with_nothing_to_read_is_empty_not_a_page_of_headings() {
        let bytes = Deck::default()
            .slide("", &shape("title", "<a:p><a:br/></a:p>"), "")
            .slide("", "", "")
            .bytes();
        assert_eq!(convert(&bytes, &mut Host), Err(DocImportError::Empty));
    }

    #[test]
    fn damaged_and_password_protected_files_say_which() {
        assert!(matches!(
            convert(b"not a zip", &mut Host),
            Err(DocImportError::Corrupt(_))
        ));
        assert!(matches!(
            convert(&zip_of(&[("word/document.xml", b"<w/>")]), &mut Host),
            Err(DocImportError::Corrupt(_))
        ));
        // 加了打开密码的 Office 文件是 OLE 容器，里面有一条叫 EncryptedPackage 的流。
        let mut locked = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1".to_vec();
        locked.extend([0; 512]);
        assert!(matches!(
            convert(&locked, &mut Host),
            Err(DocImportError::Corrupt(_))
        ));
        locked.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(convert(&locked, &mut Host), Err(DocImportError::Encrypted));
    }
}
